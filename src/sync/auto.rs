//! 看板執行時，在背景自動送出這台電腦的用量，並讀取其他電腦的用量。
//!
//! 使用獨立執行緒，而不是 tokio 的 blocking 執行緒：雲端硬碟沒有回應時，讀寫可能卡住
//! 很久，而 tokio 會等所有 blocking 工作結束才讓程序離開，看板就無法關閉或更新。

use super::cloud::{
    config::{self, Config},
    engine::{Force, PublishError, PullReport, Status},
    s3::Stop,
    secrets,
    session::{describe, with_turn, Cause, Session},
};
use super::device::{self, LocalDevice};
use super::folder::{self, PullStatus};
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// 多久檢查一次設定與排程。開啟或關閉自動同步後，不必重新啟動看板。
const TICK: Duration = Duration::from_secs(5);
/// 每次送出都會重寫當月的整份檔案，太頻繁會讓雲端硬碟累積大量舊版本。
pub(crate) const PUBLISH_EVERY: Duration = Duration::from_secs(30 * 60);
/// S3 的下載量通常有限額，其他電腦每次都要下載今天的資料。
pub(crate) const CLOUD_PUBLISH_EVERY: Duration = Duration::from_secs(60 * 60);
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
    /// 失敗的種類，面板用來選擇使用者的語言。
    #[serde(
        default,
        deserialize_with = "known_causes",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub causes: Vec<Cause>,
}

/// 看板可能比面板新，看不懂的種類就只用 `error` 的文字。
fn known_causes<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Cause>, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn summary(causes: &[Cause]) -> Option<String> {
    let texts: Vec<_> = causes.iter().map(Cause::to_string).collect();
    (!texts.is_empty()).then(|| texts.join("；"))
}

static STATUS: Mutex<AutoSyncStatus> = Mutex::new(AutoSyncStatus {
    last_success: None,
    error: None,
    causes: Vec::new(),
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

/// 目前設定成怎麼同步。S3 與資料夾只會用其中一種，否則兩邊會輪流覆蓋同一台電腦的資料。
enum Target {
    Folder(LocalDevice, PathBuf),
    Cloud(PathBuf, Config),
}

/// 沒有開啟，或 S3 同步已暫停時回傳 `None`。
fn target(folder: &Path) -> Result<Option<Target>, String> {
    if let Some(config) = config::load(folder)? {
        return Ok((!config.paused).then(|| Target::Cloud(folder.into(), config)));
    }
    let device = device::load_in(folder)?;
    Ok(device.and_then(|device| {
        let shared = device.auto_sync_folder.clone()?;
        Some(Target::Folder(device, shared))
    }))
}

/// 設定檔放在資料庫旁邊。資料庫本身是捷徑時，SQLite 給的是解開後的路徑，設定不在那裡。
fn settings_folder(conn: &Connection) -> PathBuf {
    match conn.path().filter(|path| !path.is_empty()) {
        Some(path) => folder_beside(Path::new(path), &db::database_path()),
        None => db::get_insights_dir(),
    }
}

fn folder_beside(opened: &Path, own: &Path) -> PathBuf {
    let same = matches!((opened.canonicalize(), own.canonicalize()), (Ok(a), Ok(b)) if a == b);
    let path = if same { own } else { opened };
    path.parent().unwrap_or(Path::new(".")).into()
}

/// 沒有開啟自動同步時回傳 `None`；開啟了但還沒有結果時，兩個欄位都是空的。
pub fn saved_status(conn: &Connection) -> Option<AutoSyncStatus> {
    status_of(&settings_folder(conn), || {
        let saved = db::get_system_metadata(conn, STATUS_KEY).ok().flatten();
        let saved = saved.and_then(|text| serde_json::from_str(&text).ok());
        saved.unwrap_or_default()
    })
}

/// 沒有開啟自動同步時回傳 `None`。
pub fn status() -> Option<AutoSyncStatus> {
    status_of(&db::get_insights_dir(), || {
        let status = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
        status.clone()
    })
}

fn status_of(folder: &Path, read: impl FnOnce() -> AutoSyncStatus) -> Option<AutoSyncStatus> {
    match target(folder) {
        Ok(target) => target.map(|_| read()),
        Err(error) => Some(AutoSyncStatus {
            last_success: None,
            error: Some(error),
            causes: Vec::new(),
        }),
    }
}

/// 面板同步完也記下結果。
pub(crate) fn record(conn: &Connection, causes: Vec<Cause>) {
    let saved = db::get_system_metadata(conn, STATUS_KEY).ok().flatten();
    let saved = saved.and_then(|text| serde_json::from_str(&text).ok());
    let mut status: AutoSyncStatus = saved.unwrap_or_default();
    status.finish(causes);
    save_status(conn, &status);
}

impl AutoSyncStatus {
    fn finish(&mut self, causes: Vec<Cause>) {
        if causes.is_empty() {
            let now = chrono::Utc::now();
            self.last_success = Some(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        }
        self.error = summary(&causes);
        self.causes = causes;
    }
}

pub struct AutoSync {
    stop: mpsc::Sender<()>,
    /// 正在等 S3 回應時，要另外通知它停下來。
    quit: Stop,
    finished: tokio::sync::oneshot::Receiver<()>,
}

pub fn start() -> AutoSync {
    let (stop, stopped) = mpsc::channel();
    let (done, finished) = tokio::sync::oneshot::channel();
    let quit = Stop::default();
    let seen = quit.clone();
    std::thread::spawn(move || {
        run(&stopped, &seen);
        let _ = done.send(());
    });
    AutoSync {
        stop,
        quit,
        finished,
    }
}

impl AutoSync {
    pub async fn shutdown(self) {
        self.quit.store(true, std::sync::atomic::Ordering::Relaxed);
        drop(self.stop);
        if tokio::time::timeout(SHUTDOWN_GRACE, self.finished)
            .await
            .is_err()
        {
            eprintln!("⚠️ 同步的位置沒有回應，不再等待自動同步結束。");
        }
    }
}

fn run(stopped: &mpsc::Receiver<()>, quit: &Stop) {
    secrets::never_ask();
    let mut worker: Option<Worker> = None;
    while stopped.recv_timeout(TICK) == Err(mpsc::RecvTimeoutError::Timeout) {
        // 第一次收集完成之前資料還不齊，不可以先送出去。
        if !db::get_sync_runtime_status().initial_sync_completed {
            continue;
        }
        let Ok(target) = target(&db::get_insights_dir()) else {
            continue; // 錯誤由 `status` 回報。
        };
        let Some(target) = target else {
            worker = None;
            continue;
        };
        let now = Instant::now();
        let id = target.id();
        if worker.as_ref().is_none_or(|worker| worker.id != id) {
            update_status(|status| *status = AutoSyncStatus::default());
            worker = Some(Worker::new(id, now, quit.clone()));
        }
        let Some(worker) = worker.as_mut().filter(|worker| worker.is_due(now)) else {
            continue;
        };
        let conn = db::get_db_conn();
        let (conn, causes) = match conn {
            Ok(mut conn) => match worker.run(&mut conn, &target, now) {
                Round::Busy => continue,
                // 因為關閉而中斷的，不算失敗。
                Round::Done(_) if quit.load(std::sync::atomic::Ordering::Relaxed) => return,
                // 中途改了設定，下一次用新的設定重新開始。
                Round::Done(causes) if causes.contains(&PublishError::Changed.into()) => continue,
                Round::Done(causes) => (Some(conn), causes),
            },
            Err(error) => (None, vec![error.into()]),
        };
        let status = update_status(|status| {
            let before = status.error.take();
            status.finish(causes);
            if let Some(error) = status
                .error
                .as_ref()
                .filter(|now| before.as_ref() != Some(now))
            {
                eprintln!("⚠️ 自動同步失敗: {error}");
            }
        });
        if let Some(conn) = &conn {
            save_status(conn, &status);
        }
    }
}

impl Target {
    fn id(&self) -> String {
        match self {
            Self::Folder(_, folder) => folder.display().to_string(),
            // 選項改變時也重新開始，馬上就會送出一次。
            Self::Cloud(_, config) => format!("{config:?}"),
        }
    }

    fn publish_every(&self) -> Duration {
        match self {
            Self::Folder(..) => PUBLISH_EVERY,
            Self::Cloud(..) => CLOUD_PUBLISH_EVERY,
        }
    }
}

/// 一輪的結果。
#[derive(Debug, PartialEq)]
enum Round {
    /// 目前仍未解決的問題。
    Done(Vec<Cause>),
    /// 面板正在同步，下次再試。
    Busy,
}

/// 對某一個同步位置的排程與最近一次的結果。
struct Worker {
    id: String,
    next_publish: Instant,
    next_pull: Instant,
    publish_error: Option<Cause>,
    pull_error: Option<Cause>,
    /// 各台電腦連續幾次還沒到齊。
    waiting: BTreeMap<String, u32>,
    quit: Stop,
}

impl Worker {
    fn new(id: String, now: Instant, quit: Stop) -> Self {
        Self {
            id,
            next_publish: now,
            next_pull: now,
            publish_error: None,
            pull_error: None,
            waiting: BTreeMap::new(),
            quit,
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        now >= self.next_publish || now >= self.next_pull
    }

    /// 執行到期的工作。送出失敗時仍然讀取其他電腦，反之亦然。
    fn run(&mut self, conn: &mut Connection, target: &Target, now: Instant) -> Round {
        match target {
            Target::Folder(device, folder) => {
                self.work(now, PUBLISH_EVERY, |worker, job| match job {
                    Job::Publish => {
                        folder::publish(conn, folder, device, false)?;
                        Ok(())
                    }
                    Job::Pull => worker.pull_folder(conn, folder, &device.id),
                });
            }
            Target::Cloud(folder, config) => {
                let every = target.publish_every();
                let done = with_turn(folder, || {
                    match Session::open(folder, config.clone(), &self.quit) {
                        Ok(session) => self.work(now, every, |worker, job| match job {
                            Job::Publish => (session.publish(conn, Force::default()).map(|_| ()))
                                .map_err(|failure| failure.cause),
                            Job::Pull => worker.pull_cloud(conn, &session),
                        }),
                        Err(error) => self.work(now, every, |_, _| Err(error.clone())),
                    }
                });
                match done {
                    Ok(Some(())) => {}
                    Ok(None) => return Round::Busy,
                    Err(error) => return Round::Done(vec![error.into()]),
                }
            }
        }
        let mut causes: Vec<Cause> = [&self.publish_error, &self.pull_error]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        causes.dedup();
        Round::Done(causes)
    }

    fn work(
        &mut self,
        now: Instant,
        every: Duration,
        mut work: impl FnMut(&mut Self, Job) -> Result<(), Cause>,
    ) {
        if now >= self.next_publish {
            self.publish_error = work(self, Job::Publish).err();
            self.next_publish = now
                + match self.publish_error {
                    None => every,
                    Some(_) => RETRY_PUBLISH_AFTER,
                };
        }
        if now >= self.next_pull {
            self.pull_error = work(self, Job::Pull).err();
            self.next_pull = now + PULL_EVERY;
        }
    }

    /// 還沒到齊的電腦連續幾次之後才算問題。
    fn count_waiting<T>(&mut self, waiting: Vec<(String, T)>, mut problems: Vec<T>) -> Vec<T> {
        let mut counts = BTreeMap::new();
        for (id, problem) in waiting {
            let rounds = self.waiting.get(&id).unwrap_or(&0) + 1;
            if rounds >= WAITING_ROUNDS_BEFORE_NOTICE {
                problems.push(problem);
            }
            counts.insert(id, rounds);
        }
        self.waiting = counts;
        problems
    }

    fn pull_cloud(&mut self, conn: &mut Connection, session: &Session) -> Result<(), Cause> {
        let (mut waiting, mut problems) = (Vec::new(), Vec::<PullReport>::new());
        for report in session.pull(conn)? {
            if report.status == Status::Updated {
                db::bump_sync_data_revision();
            }
            match report.status {
                Status::Waiting(_) => waiting.push((report.tag.clone(), report)),
                _ if describe(&report).is_some() => problems.push(report),
                _ => {}
            }
        }
        let problems = self.count_waiting(waiting, problems);
        match problems.is_empty() {
            true => Ok(()),
            false => Err(Cause::Peers(problems)),
        }
    }

    fn pull_folder(
        &mut self,
        conn: &mut Connection,
        folder: &Path,
        local_id: &str,
    ) -> Result<(), Cause> {
        let (mut waiting, mut problems) = (Vec::new(), Vec::new());
        for report in folder::pull(conn, folder, local_id)? {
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
                    let problem = format!("「{name}」的資料一直沒有到齊（{reason}）");
                    waiting.push((report.device_id, problem));
                }
            }
        }
        let problems = self.count_waiting(waiting, problems);
        match problems.is_empty() {
            true => Ok(()),
            false => Err(problems.join("；").into()),
        }
    }
}

enum Job {
    Publish,
    Pull,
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
            let target = Target::Folder(self.device.clone(), self.root.clone());
            match worker.run(&mut self.conn, &target, self.start + after) {
                Round::Done(causes) => summary(&causes),
                Round::Busy => panic!("沒有其他程式在同步"),
            }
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
        let mut worker = Worker::new("test".into(), setup.start, Stop::default());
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
        let mut worker = Worker::new("test".into(), setup.start, Stop::default());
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
        let mut worker = Worker::new("test".into(), setup.start, Stop::default());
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

    /// 資料庫檔可以是指向別處、別的檔名的捷徑，設定仍然在捷徑旁邊。
    #[cfg(unix)]
    #[test]
    fn settings_are_beside_the_link_not_the_real_file() {
        let root = std::env::temp_dir().join(format!("tui-link-{}", Uuid::now_v7()));
        let (own, away) = (root.join("own/usage.db"), root.join("away/other-name.db"));
        for path in [&own, &away] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        fs::write(&away, "").unwrap();
        std::os::unix::fs::symlink(&away, &own).unwrap();
        let real = away.canonicalize().unwrap();
        assert_eq!(folder_beside(&real, &own), root.join("own"));
        let other = root.join("other/usage.db");
        assert_eq!(folder_beside(&other, &own), root.join("other"));
        fs::remove_dir_all(root).unwrap();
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
            causes: vec![Cause::Peers(vec![PullReport {
                tag: "a".into(),
                name: Some("桌機".into()),
                status: Status::Waiting(super::super::cloud::Wait::Denied),
            }])],
        };
        save_status(&conn, &failed);
        assert_eq!(read(), Some(failed.clone()));
        // 較新的看板寫了這裡不認得的種類，仍然要看得到原因。
        let newer = r#"{"last_success":null,"error":"新的問題","causes":[{"Future":1}]}"#;
        db::set_system_metadata(&conn, STATUS_KEY, newer).unwrap();
        let status = read().unwrap();
        assert_eq!(status.error.as_deref(), Some("新的問題"));
        assert!(status.causes.is_empty());
    }
}
