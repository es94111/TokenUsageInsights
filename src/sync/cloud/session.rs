//! 把設定、金鑰、儲存空間與資料庫接在一起。看板的背景同步與面板都走這裡。

use super::check::{check, Report};
use super::config::{self, Config};
use super::engine::{
    Force, Options, PublishError, Published, PullError, PullReport, SeenMap, Space, Status,
};
use super::place::Place;
use super::s3::{S3Store, Stop};
use super::seal::{Keys, SyncKey};
use super::secrets::{self, Problem, Secrets};
use super::Error;
use crate::db;
use crate::sync::device;
use crate::sync::folder::write_atomically;
use chrono::{Datelike, NaiveDate, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};

/// 每個位置上次送出的紀錄。中斷連線後仍然保留，再接回來才認得自己的目錄。
const STATE_FILE: &str = "sync-state.json";
const LOCK_FILE: &str = "sync.lock";
const SEEN_KEY: &str = "cloud_sync_seen";

/// 對其他電腦的紀錄屬於哪一個位置；換了 bucket 或金鑰就重新開始。
#[derive(Default, Deserialize, Serialize)]
struct Saved<T> {
    place: String,
    state: T,
}

type States = BTreeMap<String, Published>;

/// 面板開啟設定時需要的內容。
pub struct Current {
    pub config: Option<Config>,
    /// 已經存在鑰匙圈的金鑰；讀不到時是原因。
    pub secrets: Result<Option<Secrets>, Problem>,
    /// 這台電腦在其他電腦上顯示的名稱。
    pub name: String,
    /// 正在使用共用資料夾同步；儲存 S3 的設定後會改用 S3。
    pub shared_folder: Option<PathBuf>,
}

pub fn current(folder: &Path) -> Result<Current, String> {
    let device = device::load_in(folder)?;
    let config = config::load(folder)?;
    let shared_folder = device.as_ref().filter(|_| config.is_none());
    let shared_folder = shared_folder.and_then(|device| device.auto_sync_folder.clone());
    let secrets = match &config {
        Some(_) => secrets::load(folder),
        None => Ok(None),
    };
    Ok(Current {
        config,
        secrets,
        name: (device.as_ref()).map_or_else(crate::blob_export::computer_name, |device| {
            device.name.clone()
        }),
        shared_folder,
    })
}

/// 暫停或繼續背景同步，金鑰與位置都保留。
pub fn set_paused(folder: &Path, paused: bool) -> Result<(), String> {
    let config = config::load(folder)?.ok_or("還沒有設定 S3 同步")?;
    config::save(folder, &Config { paused, ..config })
}

/// 使用者填寫、還沒儲存的設定。
pub struct Draft {
    pub place: Place,
    pub secrets: Secrets,
    pub titles: bool,
    /// 這台電腦的名稱。
    pub name: String,
}

impl Draft {
    /// 送出一個小檔案，確認每個動作都可以用。不會儲存任何設定。
    pub fn test(&self) -> Report {
        let store = S3Store::new(
            &self.place,
            &self.secrets.access_key_id,
            &self.secrets.secret_access_key,
        );
        let store = match store {
            Ok(mut store) => {
                store.attempts = 1;
                store
            }
            Err(error) => return Report::failed(error),
        };
        check(&store, &self.place.prefix)
    }

    /// 測試通過後才呼叫。先存金鑰，成功了才寫設定，看板不會讀到缺少金鑰的設定。
    pub fn save(self, folder: &Path, report: &Report) -> Result<(), Cause> {
        let key = SyncKey::from_code(&self.secrets.sync_key).map_err(|_| Cause::WrongKey)?;
        // 只改名稱或選項時，不可以順便恢復已經暫停的背景同步。
        let paused = config::load(folder).is_ok_and(|old| old.is_some_and(|old| old.paused));
        let region = match self.place.has_default_region() {
            true => String::new(),
            false => self.place.region.clone(),
        };
        let config = Config {
            endpoint: self.place.endpoint.as_str().trim_end_matches('/').into(),
            region,
            bucket: self.place.bucket.clone(),
            prefix: self.place.prefix.trim_end_matches('/').into(),
            key_id: Keys::new(&key).id(),
            titles: self.titles,
            conditional_writes: report.conditional_writes,
            paused,
        };
        device::rename_in(folder, &self.name)?;
        secrets::save(folder, &self.secrets).map_err(Cause::Keychain)?;
        config::save(folder, &config)?;
        Ok(device::leave_shared_folder(folder)?)
    }
}

/// 關閉同步並刪除這台電腦上的金鑰。S3 上的檔案與已經讀到的用量都保留。
///
/// 金鑰刪掉了才移除設定。鑰匙圈鎖住時兩邊都留著，解鎖後可以再按一次。
pub fn disconnect(folder: &Path) -> Result<(), Cause> {
    device::leave_shared_folder(folder)?;
    match secrets::delete(folder) {
        // 沒有鑰匙圈的系統，本來就沒有存過金鑰。
        Ok(()) | Err(Problem::Unsupported) => {}
        Err(problem) => return Err(Cause::Keychain(problem)),
    }
    Ok(config::remove(folder)?)
}

/// 同步失敗的原因。背景同步用 `Display` 的說明，面板依種類選擇使用者的語言。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Cause {
    NotSetUp,
    /// 看板或另一個面板正在同步。
    Busy,
    Keychain(Problem),
    /// 鑰匙圈裡沒有金鑰、已經損壞，或和設定不同。
    WrongKey,
    Store(Error),
    /// 送出被擋下，不是連線的問題。
    Refused(PublishError),
    /// 其他電腦的資料有問題。
    Peers(Vec<PullReport>),
    Other(String),
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSetUp => f.write_str("還沒有設定 S3 同步"),
            Self::Busy => f.write_str("看板正在同步，請稍後再試"),
            Self::Keychain(problem) => problem.fmt(f),
            Self::WrongKey => f.write_str("鑰匙圈裡的 S3 金鑰和設定不同，請在面板重新輸入"),
            Self::Store(error) => error.fmt(f),
            Self::Refused(error) => error.fmt(f),
            Self::Peers(reports) => {
                let problems: Vec<_> = reports.iter().filter_map(describe).collect();
                f.write_str(&problems.join("；"))
            }
            Self::Other(error) => f.write_str(error),
        }
    }
}

impl From<String> for Cause {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl From<PublishError> for Cause {
    fn from(error: PublishError) -> Self {
        match error {
            PublishError::Store(error) => Self::Store(error),
            PublishError::Local(error) => Self::Other(error),
            error => Self::Refused(error),
        }
    }
}

impl From<PullError> for Cause {
    fn from(error: PullError) -> Self {
        match error {
            PullError::Store(error) => Self::Store(error),
            PullError::Local(error) => Self::Other(error),
        }
    }
}

/// 失敗的原因，以及使用者確認後可以用哪個選項再試一次。
#[derive(Clone, Debug)]
pub struct Failure {
    pub cause: Cause,
    pub force: Option<Force>,
}

impl<T: Into<Cause>> From<T> for Failure {
    fn from(cause: T) -> Self {
        Self {
            cause: cause.into(),
            force: None,
        }
    }
}

/// 同一時間只有一個程式在同步。放開或程式結束時自動解除。
struct Turn(#[allow(dead_code)] File);

fn take_turn(folder: &Path) -> Result<Option<Turn>, String> {
    let describe = |error: std::io::Error| format!("無法開啟 {LOCK_FILE}: {error}");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join(LOCK_FILE))
        .map_err(describe)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Turn(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        // 不支援鎖的磁碟照舊同步；目錄的條件式寫入仍會擋下互相覆蓋。
        Err(TryLockError::Error(_)) => Ok(Some(Turn(file))),
    }
}

/// 一個已經設定好的儲存空間。
pub(crate) struct Session {
    folder: PathBuf,
    config: Config,
    prefix: String,
    keys: Keys,
    store: S3Store,
}

impl Session {
    pub fn open(folder: &Path, config: Config, stop: &Stop) -> Result<Self, Cause> {
        let secrets = secrets::load(folder)
            .map_err(Cause::Keychain)?
            .ok_or(Cause::WrongKey)?;
        let key = SyncKey::from_code(&secrets.sync_key).map_err(|_| Cause::WrongKey)?;
        let keys = Keys::new(&key);
        if keys.id() != config.key_id {
            return Err(Cause::WrongKey);
        }
        let place = config.place()?;
        let mut store = S3Store::new(&place, &secrets.access_key_id, &secrets.secret_access_key)
            .map_err(Cause::Store)?;
        store.stop = stop.clone();
        Ok(Self {
            folder: folder.into(),
            prefix: place.prefix,
            config,
            keys,
            store,
        })
    }

    /// 設定還是開始時的那一份。中斷、暫停或改了位置之後，不可以再送出或讀取。
    fn is_current(&self) -> bool {
        config::load(&self.folder).is_ok_and(|now| now.as_ref() == Some(&self.config))
    }

    fn space(&self) -> Space<'_, S3Store> {
        Space {
            store: &self.store,
            keys: &self.keys,
            prefix: &self.prefix,
            conditional_writes: self.config.conditional_writes,
        }
    }

    fn seen(&self, conn: &Connection) -> Result<SeenMap, String> {
        let saved = db::get_system_metadata(conn, SEEN_KEY)?;
        let saved = saved.and_then(|text| serde_json::from_str::<Saved<SeenMap>>(&text).ok());
        let saved = saved.filter(|saved| saved.place == self.config.id());
        Ok(saved.map(|saved| saved.state).unwrap_or_default())
    }

    fn states(&self) -> States {
        let saved = fs::read(self.folder.join(STATE_FILE)).ok();
        let saved = saved.and_then(|text| serde_json::from_slice(&text).ok());
        saved.unwrap_or_default()
    }

    /// 送出這台電腦的用量，回傳筆數。
    pub fn publish(&self, conn: &Connection, force: Force) -> Result<usize, Failure> {
        let device = device::load_or_create_in(&self.folder)?;
        let place = self.config.id();
        let mut states = self.states();
        let mut state = states.remove(&place).unwrap_or_default();
        let options = Options {
            recent: &recent(Utc::now().date_naive()),
            titles: self.config.titles,
            force,
            now: Utc::now().timestamp().max(0) as u64,
            go_on: &|| self.is_current(),
        };
        let mut save = |state: &Published| {
            states.insert(place.clone(), state.clone());
            let content = serde_json::to_vec(&states).map_err(|error| error.to_string())?;
            write_atomically(&self.folder.join(STATE_FILE), &content)
        };
        let peers = self.seen(conn)?;
        (self.space())
            .publish(conn, &device, &peers, &mut state, &options, &mut save)
            .map_err(|error| Failure {
                force: error.force(force),
                cause: error.into(),
            })
    }

    /// 讀取其他電腦的用量。
    pub fn pull(&self, conn: &mut Connection) -> Result<Vec<PullReport>, Cause> {
        if !self.is_current() {
            return Err(PublishError::Changed.into());
        }
        let device = device::load_or_create_in(&self.folder)?;
        let mut seen = self.seen(conn)?;
        let mut save = |conn: &Connection, seen: &SeenMap| {
            let saved = Saved {
                place: self.config.id(),
                state: seen,
            };
            let text = serde_json::to_string(&saved).map_err(|error| error.to_string())?;
            db::set_system_metadata(conn, SEEN_KEY, &text)
        };
        (self.space())
            .pull(conn, &device.id, &mut seen, &mut save)
            .map_err(Cause::from)
    }
}

/// 這個月份之後每天一份：本月與上個月。
fn recent(today: NaiveDate) -> String {
    let first = today.with_day(1).unwrap_or(today);
    let last_month = first.pred_opt().unwrap_or(first);
    last_month.format("%Y-%m").to_string()
}

/// 讀取的結果裡要讓使用者知道的事。`rounds` 是這台連續幾次還沒到齊。
pub(crate) fn describe(report: &PullReport) -> Option<String> {
    let name = report.name.as_deref().unwrap_or("另一台電腦");
    Some(match &report.status {
        Status::Updated | Status::Unchanged => return None,
        Status::Waiting(reason) => format!("「{name}」的資料一直沒有到齊（{reason}）"),
        Status::NeedsUpdate => {
            format!("「{name}」使用較新的格式，請先更新這台電腦的程式")
        }
        Status::Tampered => format!("「{name}」在 S3 上的資料被改過或損壞，先沿用上次的資料"),
        Status::RolledBack => {
            format!("「{name}」在 S3 上的資料變回舊版本，先沿用上次的資料")
        }
        Status::Forked => format!("有兩個程式用「{name}」的身分送出資料"),
        // 對方關閉同步並清掉檔案很正常，本機的資料也還在。
        Status::Vanished => return None,
    })
}

/// 「立即同步」讀到幾台其他電腦。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Others {
    pub read: usize,
    /// 看得到、這次卻讀不到。看板下次會再試，但要讓人知道。
    pub waiting: usize,
}

/// 面板的「立即同步」：送出並讀取一次。
pub fn sync_now(database: &Path, force: Force) -> Result<Others, Failure> {
    let folder = database.parent().unwrap_or(Path::new("."));
    let config = config::load(folder)?.ok_or(Cause::NotSetUp)?;
    let mut turn = None;
    // 看板正在同步時等它做完；一輪通常只要幾秒。
    for _ in 0..600 {
        turn = take_turn(folder)?;
        if turn.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let Some(_turn) = turn else {
        return Err(Cause::Busy.into());
    };
    let session = Session::open(folder, config, &Stop::default())?;
    let mut conn = db::open_existing(database)?;
    let sent = session.publish(&conn, force);
    // 送出失敗也要讀取其他電腦。
    let read = session.pull(&mut conn);
    let result = match (sent, read) {
        (Err(failure), _) => Err(failure),
        (_, Err(error)) => Err(error.into()),
        (Ok(_), Ok(reports)) => {
            let mut others = Others::default();
            for report in &reports {
                match report.status {
                    Status::Updated | Status::Unchanged => others.read += 1,
                    Status::Waiting(_) => others.waiting += 1,
                    _ => {}
                }
            }
            let is_problem = |report: &PullReport| {
                !matches!(report.status, Status::Waiting(_)) && describe(report).is_some()
            };
            let problems: Vec<_> = reports.into_iter().filter(is_problem).collect();
            match problems.is_empty() {
                true => Ok(others),
                false => Err(Cause::Peers(problems).into()),
            }
        }
    };
    let error = result.as_ref().err();
    let error = error.map(|failure: &Failure| failure.cause.clone());
    crate::sync::auto::record(&conn, error.into_iter().collect());
    result
}

/// 背景同步用。別的程式正在同步時回傳 `None`，下次再試。
pub(crate) fn with_turn<T>(folder: &Path, work: impl FnOnce() -> T) -> Result<Option<T>, String> {
    let Some(_turn) = take_turn(folder)? else {
        return Ok(None);
    };
    Ok(Some(work()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_month_and_the_last_one_are_kept_by_day() {
        let day = |text: &str| recent(text.parse().unwrap());
        assert_eq!(day("2026-12-29"), "2026-11");
        assert_eq!(day("2027-01-01"), "2026-12");
        assert_eq!(day("2026-03-31"), "2026-02");
    }

    #[test]
    fn only_one_program_syncs_at_a_time() {
        let folder = std::env::temp_dir().join(format!("tui-turn-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&folder).unwrap();
        let first = take_turn(&folder).unwrap().unwrap();
        assert_eq!(with_turn(&folder, || 1), Ok(None));
        drop(first);
        assert_eq!(with_turn(&folder, || 1), Ok(Some(1)));
        fs::remove_dir_all(folder).unwrap();
    }
}
