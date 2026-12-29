//! 唯讀連線與可以取消的查詢，供原生桌面程式使用。
//!
//! 桌面程式的報表只透過這裡讀資料庫，不可能改到內容。同一次查詢看到的都是同一個時間點的
//! 資料，即使看板正在寫入。

use rusqlite::OpenFlags;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub use rusqlite::Connection;

/// 每執行這麼多個 SQLite 指令就檢查一次是否取消，約不到 1 毫秒。
const CHECK_EVERY: std::ffi::c_int = 1000;

#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

pub struct Reader {
    conn: Connection,
    path: PathBuf,
    /// 開啟的是哪一個檔案。
    file: Option<same_file::Handle>,
    current: Arc<Mutex<Cancel>>,
}

impl Reader {
    pub fn open(database: &Path) -> Result<Self, String> {
        let describe = |error: rusqlite::Error| format!("無法開啟資料庫: {error}");
        let mut conn = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(describe)?;
        conn.busy_timeout(Duration::from_secs(15))
            .map_err(describe)?;
        let current = Arc::new(Mutex::new(Cancel::default()));
        let running = current.clone();
        let is_cancelled = move || {
            let running = running.lock().unwrap_or_else(PoisonError::into_inner);
            running.is_cancelled()
        };
        conn.progress_handler(CHECK_EVERY, Some(is_cancelled))
            .map_err(describe)?;
        Ok(Self {
            conn,
            path: database.to_path_buf(),
            file: same_file::Handle::from_path(database).ok(),
            current,
        })
    }

    /// 資料庫被刪除重建或換成備份後，舊的連線只會一直讀到已經不在的那一份。
    pub fn is_replaced(&self) -> bool {
        let now = same_file::Handle::from_path(&self.path).ok();
        now.is_some() && now != self.file
    }

    /// 已取消時回傳 `None`，代表沒有人需要這個結果。
    pub fn read<T>(
        &self,
        cancel: &Cancel,
        query: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Option<Result<T, String>> {
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = cancel.clone();
        let result = self
            .conn
            .unchecked_transaction()
            .map_err(|error| format!("無法讀取資料庫: {error}"))
            .and_then(|snapshot| query(&snapshot));
        (!cancel.is_cancelled()).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn database() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("tui-reader-{}.db", uuid::Uuid::now_v7()));
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; CREATE TABLE t (n); INSERT INTO t VALUES (1);",
        )
        .unwrap();
        path
    }

    fn count(conn: &Connection) -> Result<i64, String> {
        conn.query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .map_err(|error| error.to_string())
    }

    #[test]
    fn one_read_sees_one_moment_and_can_never_write() {
        let path = database();
        let reader = Reader::open(&path).unwrap();
        let writer = Connection::open(&path).unwrap();
        let seen = reader.read(&Cancel::default(), |conn| {
            let before = count(conn)?;
            writer.execute("INSERT INTO t VALUES (2)", []).unwrap();
            assert!(conn.execute("DELETE FROM t", []).is_err());
            Ok((before, count(conn)?))
        });
        assert_eq!(seen, Some(Ok((1, 1))));
        assert_eq!(reader.read(&Cancel::default(), count), Some(Ok(2)));
        // Windows 不能刪除還開著的檔案。
        drop((reader, writer));
        std::fs::remove_file(path).unwrap();
        assert!(Reader::open(Path::new("/nonexistent/x.db")).is_err());
    }

    /// Windows 不允許刪除或換掉還開著的檔案，不會發生這種情況。
    #[test]
    #[cfg(unix)]
    fn a_rebuilt_database_is_noticed() {
        let (path, other) = (database(), database());
        let reader = Reader::open(&path).unwrap();
        assert!(!reader.is_replaced());
        std::fs::remove_file(&path).unwrap();
        // 還沒有新的檔案時，先沿用原本的內容。
        assert!(!reader.is_replaced());
        std::fs::rename(&other, &path).unwrap();
        assert!(reader.is_replaced());
        assert!(!Reader::open(&path).unwrap().is_replaced());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancelling_stops_a_running_query_and_leaves_the_reader_usable() {
        let path = database();
        let reader = Reader::open(&path).unwrap();
        let cancel = Cancel::default();
        let other = cancel.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            other.cancel();
        });
        let started = Instant::now();
        let result = reader.read(&cancel, |conn| {
            let endless = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c)
                SELECT COUNT(*) FROM c";
            conn.query_row(endless, [], |row| row.get::<_, i64>(0))
                .map_err(|error| error.to_string())
        });
        assert_eq!(result, None);
        assert!(started.elapsed() < Duration::from_secs(5));
        stopper.join().unwrap();
        assert_eq!(reader.read(&Cancel::default(), count), Some(Ok(1)));
        drop(reader);
        std::fs::remove_file(path).unwrap();
    }
}
