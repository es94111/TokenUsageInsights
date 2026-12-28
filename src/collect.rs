//! 收集這台電腦的用量。看板的背景工作、手動同步與桌面程式都走這裡。

use crate::{db, session_search};
use rusqlite::Connection;
use std::{
    fs::{File, TryLockError},
    io::{Read as _, Write as _},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

/// 同一時間只有一個程式在收集。兩個程式讀同一個記錄檔時，可能把同一筆用量算兩次。
///
/// 放開或程式結束時，作業系統會自動解除，不會留下過期的鎖。
#[must_use]
pub struct Turn {
    _file: File,
}

fn lock_file(conn: &Connection) -> Result<Option<File>, String> {
    // 只在記憶體裡的資料庫，沒有其他程式看得到。
    let Some(database) = conn.path().filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    let path = Path::new(database).with_file_name("collect.lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| format!("無法開啟收集鎖 {}: {error}", path.display()))?;
    Ok(Some(file))
}

/// 等到輪到自己。`stop` 回傳 `true` 時不再等，回傳 `None`。
fn wait_turn(conn: &Connection, stop: &dyn Fn() -> bool) -> Result<Option<Turn>, String> {
    let Some(file) = lock_file(conn)? else {
        let file = File::open(std::env::temp_dir());
        return Ok(file.ok().map(|file| Turn { _file: file }));
    };
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(Turn { _file: file })),
            Err(TryLockError::WouldBlock) if stop() => return Ok(None),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            // 有些網路磁碟不支援鎖。照舊收集，比完全沒有資料好。
            Err(TryLockError::Error(error)) => {
                eprintln!("⚠️ 這個磁碟不支援檔案鎖，無法防止其他程式同時收集: {error}");
                return Ok(Some(Turn { _file: file }));
            }
        }
    }
}

/// 讀取所有工具的新記錄，並更新搜尋索引。
///
/// 索引失敗不影響用量，只會印出原因；下次會再試。
pub fn collect(conn: &mut Connection, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    let Some(_turn) = wait_turn(conn, stop)? else {
        return Ok(());
    };
    db::sync_usage_logs_with_cancel(conn, stop)?;
    if !stop() {
        if let Err(error) = session_search::sync_search_index_with_cancel(conn, stop) {
            eprintln!("⚠️ 搜尋索引更新失敗: {error}");
        }
    }
    Ok(())
}

/// 看板把自己的位址寫在資料庫旁邊。
fn address_file(folder: &Path) -> PathBuf {
    folder.join(".server.url")
}

/// 看板開始提供服務時呼叫。寫不進去時，桌面程式會改用預設的位址。
pub fn announce(address: SocketAddr) {
    let host = if address.ip().is_unspecified() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        address.ip()
    };
    let address = SocketAddr::new(host, address.port());
    let path = address_file(&db::get_insights_dir());
    if let Err(error) = std::fs::write(&path, address.to_string()) {
        eprintln!("⚠️ 無法記錄看板的位址 {}: {error}", path.display());
    }
}

pub fn leave() {
    let _ = std::fs::remove_file(address_file(&db::get_insights_dir()));
}

/// 正在使用這個資料夾的看板。只連這台電腦的位址，不可能連到別台。
fn dashboard(folder: &Path) -> Option<SocketAddr> {
    let pid = std::fs::read_to_string(folder.join(".server.pid")).ok()?;
    let pid = pid.trim().parse::<u32>().ok()?;
    if pid == std::process::id() || !crate::updater::is_process_alive(pid) {
        return None;
    }
    let written = std::fs::read_to_string(address_file(folder)).ok();
    let address = written.and_then(|text| text.trim().parse::<SocketAddr>().ok());
    // v1.14.1 以前的看板不會寫下位址。
    let address = address.unwrap_or(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 3003));
    address.ip().is_loopback().then_some(address)
}

/// 桌面程式的「立即同步」。看板開著時請它做，否則自己收集，兩邊不會同時動手。
pub fn collect_now(database: &Path) -> Result<(), String> {
    let folder = database.parent().unwrap_or(Path::new("."));
    if let Some(address) = dashboard(folder) {
        return ask(address);
    }
    let mut conn = db::open_database(database)?;
    db::init_db(&conn)?;
    collect(&mut conn, &|| false)
}

/// 請看板同步，等到做完。用量很多時可能要好幾分鐘。
fn ask(address: SocketAddr) -> Result<(), String> {
    let describe = |error: std::io::Error| format!("看板沒有回應: {error}");
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(describe)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30 * 60)))
        .map_err(describe)?;
    let request =
        format!("GET /api/all/sync HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).map_err(describe)?;
    let mut answer = Vec::new();
    // 回應只有一小段 JSON。
    let limit = 64 * 1024;
    stream
        .take(limit)
        .read_to_end(&mut answer)
        .map_err(describe)?;
    let answer = String::from_utf8_lossy(&answer);
    let status = answer.split_whitespace().nth(1).unwrap_or_default();
    if status == "200" {
        return Ok(());
    }
    let body = answer.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    let reason = serde_json::from_str::<serde_json::Value>(body).ok();
    let reason = reason.as_ref().and_then(|body| body["message"].as_str());
    Err(reason.map_or_else(|| format!("看板回應 {status}"), str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_program_collects_at_a_time() {
        let root = std::env::temp_dir().join(format!("collect-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        let open = || Connection::open(root.join("usage.db")).unwrap();
        let first = wait_turn(&open(), &|| false).unwrap().unwrap();
        assert!(wait_turn(&open(), &|| true).unwrap().is_none());
        drop(first);
        assert!(wait_turn(&open(), &|| true).unwrap().is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 假的看板，回應一次就結束。
    fn dashboard_that_says(answer: &'static str) -> (SocketAddr, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let length = stream.read(&mut request).unwrap();
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..length]).into_owned()
        });
        (address, asked)
    }

    #[test]
    fn an_open_dashboard_does_the_collecting() {
        let root = std::env::temp_dir().join(format!("collect-ask-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        // 沒有看板，或記下的程式已經不在。
        assert_eq!(dashboard(&root), None);
        std::fs::write(root.join(".server.pid"), "4194304999").unwrap();
        assert_eq!(dashboard(&root), None);
        // 用上層程式代表還開著的看板。
        #[cfg(unix)]
        {
            let parent = std::os::unix::process::parent_id();
            std::fs::write(root.join(".server.pid"), parent.to_string()).unwrap();
            assert_eq!(dashboard(&root), Some("127.0.0.1:3003".parse().unwrap()));
            std::fs::write(address_file(&root), "192.168.1.9:3003").unwrap();
            assert_eq!(dashboard(&root), None, "只能連這台電腦");

            let (address, asked) =
                dashboard_that_says("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}");
            std::fs::write(address_file(&root), address.to_string()).unwrap();
            collect_now(&root.join("usage.db")).unwrap();
            let request = asked.join().unwrap();
            assert!(request.starts_with("GET /api/all/sync HTTP/1.1\r\n"));
            assert!(request.contains(&format!("Host: {address}\r\n")));
            // 看板開著時，不可以自己動資料庫。
            assert!(!root.join("usage.db").exists());
        }
        let (address, asked) = dashboard_that_says(
            "HTTP/1.1 500 Internal Server Error\r\n\r\n{\"message\": \"同步失敗: 磁碟滿了\"}",
        );
        assert_eq!(ask(address), Err("同步失敗: 磁碟滿了".to_string()));
        asked.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
