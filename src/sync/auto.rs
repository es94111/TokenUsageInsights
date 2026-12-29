//! 看板執行時，在背景自動送出這台電腦的用量，並讀取其他電腦的用量。
//!
//! 使用獨立執行緒，而不是 tokio 的 blocking 執行緒：雲端硬碟沒有回應時，讀寫可能卡住
//! 很久，而 tokio 會等所有 blocking 工作結束才讓程序離開，看板就無法關閉或更新。

use super::device::{self, LocalDevice};
use super::folder::{self, PullStatus};
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{mpsc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// 多久檢查一次設定與排程。開啟或關閉自動同步後，不必重新啟動看板。
const TICK: Duration = Duration::from_secs(5);
/// 每次送出都會重寫當月的整份檔案，太頻繁會讓雲端硬碟累積大量舊版本。
pub(crate) const PUBLISH_EVERY: Duration = Duration::from_secs(30 * 60);
/// 沒有新資料時只讀取各台的目錄，成本很低。
pub(crate) const PULL_EVERY: Duration = Duration::from_secs(5 * 60);
/// 例如登入後雲端硬碟還沒啟動，不必等到下一次送出才重試。
const RETRY_PUBLISH_AFTER: Duration = Duration::from_secs(5 * 60);
/// 檔案下載到一半很常見，連續這麼多次都沒到齊才提醒。
const WAITING_ROUNDS_BEFORE_NOTICE: u32 = 3;
/// 停機時最多等這麼久。檔案以改名完成寫入，資料庫使用交易，中途結束不會留下一半的資料。
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutoSyncStatus {
    /// 最近一次送出與讀取都正常的時間。
    pub last_success: Option<String>,
    pub error: Option<String>,
}

static STATUS: Mutex<AutoSyncStatus> = Mutex::new(AutoSyncStatus {
    last_success: None,
    error: None,
});

fn update_status(change: impl FnOnce(&mut AutoSyncStatus)) -> AutoSyncStatus {
    let mut status = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut status);
    status.clone()
}

/// 桌面程式是另一個程式，要從資料庫讀看板最近一次的結果。
const STATUS_KEY: &str = "auto_sync_status";

fn save_status(conn: &Connection, status: &AutoSyncStatus) {
    let saved = serde_json::to_string(status)
        .map_err(|error| error.to_string())
        .and_then(|text| db::set_system_metadata(conn, STATUS_KEY, &text));
    if let Err(error) = saved {
        eprintln!("⚠️ 無法記錄自動同步的結果: {error}");
    }
}

/// 沒有開啟自動同步時回傳 `None`；開啟了但還沒有結果時，兩個欄位都是空的。
pub fn saved_status(conn: &Connection) -> Option<AutoSyncStatus> {
    match device::load() {
        Ok(device) => device?.auto_sync_folder.map(|_| {
            let saved = db::get_system_metadata(conn, STATUS_KEY).ok().flatten();
            let saved = saved.and_then(|text| serde_json::from_str(&text).ok());
            saved.unwrap_or_default()
        }),
        Err(error) => Some(AutoSyncStatus {
            last_success: None,
            error: Some(error),
        }),
    }
}

/// 沒有開啟自動同步時回傳 `None`。
pub fn status() -> Option<AutoSyncStatus> {
    match device::load() {
        Ok(device) => device?.auto_sync_folder.map(|_| {
            STATUS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }),
        Err(error) => Some(AutoSyncStatus {
            last_success: None,
            error: Some(error),
        }),
    }
}

pub struct AutoSync {
    stop: mpsc::Sender<()>,
    finished: tokio::sync::oneshot::Receiver<()>,
}

pub fn start() -> AutoSync {
    let (stop, stopped) = mpsc::channel();
    let (done, finished) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        run(&stopped);
        let _ = done.send(());
    });
    AutoSync { stop, finished }
}

impl AutoSync {
    pub async fn shutdown(self) {
        drop(self.stop);
        if tokio::time::timeout(SHUTDOWN_GRACE, self.finished)
            .await
            .is_err()
        {
            eprintln!("⚠️ 共用資料夾沒有回應，不再等待自動同步結束。");
        }
    }
}

fn run(stopped: &mpsc::Receiver<()>) {
    let mut worker: Option<Worker> = None;
    while stopped.recv_timeout(TICK) == Err(mpsc::RecvTimeoutError::Timeout) {
        // 第一次收集完成之前資料還不齊，不可以先送出去。
        if !db::get_sync_runtime_status().initial_sync_completed {
            continue;
        }
        let Ok(device) = device::load() else {
            continue; // 錯誤由 `status` 回報。
        };
        let Some((device, folder)) = device.and_then(|device| {
            let folder = device.auto_sync_folder.clone()?;
            Some((device, folder))
        }) else {
            worker = None;
            continue;
        };
        let now = Instant::now();
        if worker.as_ref().is_none_or(|worker| worker.folder != folder) {
            update_status(|status| *status = AutoSyncStatus::default());
            worker = Some(Worker::new(folder, now));
        }
        let Some(worker) = worker.as_mut().filter(|worker| worker.is_due(now)) else {
            continue;
        };
        let conn = db::get_db_conn();
        let (conn, error) = match conn {
            Ok(mut conn) => {
                let error = worker.run(&mut conn, &device, now);
                (Some(conn), error)
            }
            Err(error) => (None, Some(error)),
        };
        let status = update_status(|status| {
            if let Some(error) = &error {
                if status.error.as_ref() != Some(error) {
                    eprintln!("⚠️ 自動同步失敗: {error}");
                }
            } else {
                let now = chrono::Utc::now();
                status.last_success = Some(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
            }
            status.error = error;
        });
        if let Some(conn) = &conn {
            save_status(conn, &status);
        }
    }
}

/// 對某一個共用資料夾的排程與最近一次的結果。
struct Worker {
    folder: PathBuf,
    next_publish: Instant,
    next_pull: Instant,
    publish_error: Option<String>,
    pull_error: Option<String>,
    /// 各台電腦連續幾次還沒到齊。
    waiting: BTreeMap<String, u32>,
}

impl Worker {
    fn new(folder: PathBuf, now: Instant) -> Self {
        Self {
            folder,
            next_publish: now,
            next_pull: now,
            publish_error: None,
            pull_error: None,
            waiting: BTreeMap::new(),
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        now >= self.next_publish || now >= self.next_pull
    }

    /// 執行到期的工作，回傳目前仍未解決的問題。送出失敗時仍然讀取其他電腦，反之亦然。
    fn run(&mut self, conn: &mut Connection, device: &LocalDevice, now: Instant) -> Option<String> {
        if now >= self.next_publish {
            self.publish_error = folder::publish(conn, &self.folder, device, false).err();
            self.next_publish = now
                + match self.publish_error {
                    None => PUBLISH_EVERY,
                    Some(_) => RETRY_PUBLISH_AFTER,
                };
        }
        if now >= self.next_pull {
            self.pull_error = self.pull(conn, &device.id).err();
            self.next_pull = now + PULL_EVERY;
        }
        let mut problems: Vec<&str> = [&self.publish_error, &self.pull_error]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        problems.dedup();
        (!problems.is_empty()).then(|| problems.join("；"))
    }

    fn pull(&mut self, conn: &mut Connection, local_id: &str) -> Result<(), String> {
        let mut waiting = BTreeMap::new();
        let mut problems = Vec::new();
        for report in folder::pull(conn, &self.folder, local_id)? {
            let name = match report.name.as_str() {
                "?" => &report.device_id,
                name => name,
            };
            match report.status {
                PullStatus::Updated(_) => db::bump_sync_data_revision(),
                PullStatus::Unchanged => {}
                PullStatus::NeedsUpdate => {
                    problems.push(format!("「{name}」使用較新的格式，請先更新這台電腦的程式"));
                }
                PullStatus::Waiting(reason) => {
                    let rounds = self.waiting.get(&report.device_id).unwrap_or(&0) + 1;
                    if rounds >= WAITING_ROUNDS_BEFORE_NOTICE {
                        problems.push(format!("「{name}」的資料一直沒有到齊（{reason}）"));
                    }
                    waiting.insert(report.device_id, rounds);
                }
            }
        }
        self.waiting = waiting;
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("；"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    const LOCAL: &str = "019b5a00-0000-7000-8000-00000000000a";
    const OTHER: &str = "019b5a00-0000-7000-8000-00000000000b";

    struct Setup {
        root: PathBuf,
        conn: Connection,
        device: LocalDevice,
        start: Instant,
    }

    impl Setup {
        fn new() -> Self {
            let conn = Connection::open_in_memory().unwrap();
            db::init_db(&conn).unwrap();
            Self {
                root: std::env::temp_dir().join(format!("tui-auto-{}", Uuid::now_v7())),
                conn,
                device: LocalDevice {
                    id: LOCAL.to_string(),
                    name: "這台".to_string(),
                    auto_sync_folder: None,
                },
                start: Instant::now(),
            }
        }

        fn device_dir(&self, id: &str) -> PathBuf {
            self.root.join("token-usage-insights/v1/devices").join(id)
        }

        fn run(&mut self, worker: &mut Worker, after: Duration) -> Option<String> {
            worker.run(&mut self.conn, &self.device, self.start + after)
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn publishing_and_reading_follow_their_own_schedule() {
        let mut setup = Setup::new();
        fs::create_dir_all(&setup.root).unwrap();
        let mut worker = Worker::new(setup.root.clone(), setup.start);
        let manifest = setup.device_dir(LOCAL).join("manifest.json");

        assert!(worker.is_due(setup.start));
        assert_eq!(setup.run(&mut worker, Duration::ZERO), None);
        assert!(manifest.is_file());
        assert!(!worker.is_due(setup.start + PULL_EVERY - TICK));

        // 讀取的時間到了，但還不到送出的時間。
        fs::remove_file(&manifest).unwrap();
        assert!(worker.is_due(setup.start + PULL_EVERY));
        assert_eq!(setup.run(&mut worker, PULL_EVERY), None);
        assert!(!manifest.exists());
        assert_eq!(setup.run(&mut worker, PUBLISH_EVERY), None);
        assert!(manifest.is_file());
    }

    #[test]
    fn a_missing_folder_is_reported_once_and_recovers_by_itself() {
        let mut setup = Setup::new();
        let mut worker = Worker::new(setup.root.clone(), setup.start);
        let error = setup.run(&mut worker, Duration::ZERO).unwrap();
        assert_eq!(error.matches("找不到共用資料夾").count(), 1, "{error}");

        fs::create_dir_all(&setup.root).unwrap();
        assert_eq!(setup.run(&mut worker, RETRY_PUBLISH_AFTER), None);
        assert!(setup.device_dir(LOCAL).join("manifest.json").is_file());
    }

    #[test]
    fn a_slow_download_is_only_reported_when_it_never_arrives() {
        let mut setup = Setup::new();
        fs::create_dir_all(setup.device_dir(OTHER)).unwrap();
        let mut worker = Worker::new(setup.root.clone(), setup.start);
        for round in 0..WAITING_ROUNDS_BEFORE_NOTICE - 1 {
            assert_eq!(setup.run(&mut worker, PULL_EVERY * round), None, "{round}");
        }
        let error = setup
            .run(&mut worker, PULL_EVERY * (WAITING_ROUNDS_BEFORE_NOTICE - 1))
            .unwrap();
        assert!(error.contains(OTHER), "{error}");

        fs::remove_dir_all(setup.device_dir(OTHER)).unwrap();
        assert_eq!(
            setup.run(&mut worker, PULL_EVERY * WAITING_ROUNDS_BEFORE_NOTICE),
            None
        );
    }

    #[test]
    fn another_program_reads_the_last_result() {
        let conn = Connection::open_in_memory().unwrap();
        db::init_db(&conn).unwrap();
        let read = || -> Option<AutoSyncStatus> {
            let text = db::get_system_metadata(&conn, STATUS_KEY).unwrap()?;
            serde_json::from_str(&text).ok()
        };
        assert_eq!(read(), None);
        let failed = AutoSyncStatus {
            last_success: Some("2026-12-24T15:00:00Z".into()),
            error: Some("找不到共用資料夾".into()),
        };
        save_status(&conn, &failed);
        assert_eq!(read(), Some(failed));
    }
}
