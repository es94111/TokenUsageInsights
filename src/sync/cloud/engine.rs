//! 送出這台電腦的用量，並讀取其他電腦的用量。
//!
//! ```text
//! <前綴>v2/<金鑰代號>/m/<裝置標籤>             每台一份加密的目錄，最後才更新
//! <前綴>v2/<金鑰代號>/o/<裝置標籤>/<隨機名>    加密的資料，寫入後不再修改
//! ```
//!
//! 目錄帶有遞增的序號，儲存商換回舊檔案時會被發現。

use super::seal::{random_name, Keys, OpenError, Type};
use super::{Error, Got, Kind, Store, Tag, When};
use crate::sync::device::{clean_name, LocalDevice};
use crate::sync::store::{self, RemoteDevice, ReplaceError};
use crate::sync::{canonical_device_id, snapshot};
use flate2::{write::GzEncoder, Compression};
use rusqlite::{types::Value, Connection};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;

const FORMAT: u32 = 2;
const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
/// 真實資料最大的一個月壓縮後約 7 MB。
const MAX_PART: u64 = 64 * 1024 * 1024;
/// 一台電腦一次最多下載這麼多，才不會用光記憶體。
const MAX_ROUND: u64 = 512 * 1024 * 1024;
const MAX_PARTS: usize = 5_000;
/// 不再使用的檔案留這麼久才刪，其他電腦可能正在讀。
const GRACE_SECONDS: u64 = 2 * 60 * 60;
/// 合計少掉這麼多筆才停止送出，避免為了幾筆修正誤擋。
const SHRINK_GUARD_MIN_ROWS: usize = 20;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct PartEntry {
    pub object: String,
    /// 解壓縮之後的內容，沒有改變就不必重傳。
    pub sha256: String,
    pub rows: usize,
    /// 加密後的大小。
    pub bytes: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Manifest {
    pub format: u32,
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    pub published_at: String,
    /// 每次送出加一，讀的人不會退回較小的數字。
    pub seq: u64,
    /// 每次送出都不同。兩個程式用同一個裝置 ID 時，靠它分辨是誰寫的。
    pub nonce: String,
    pub parts: BTreeMap<String, PartEntry>,
    /// 這台電腦看過其他電腦最大的序號。
    pub peers: BTreeMap<String, u64>,
}

/// 這台電腦上次送出的紀錄，存在資料庫之外：重建資料庫後仍認得自己的目錄。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct Published {
    pub seq: u64,
    pub nonce: String,
    /// 送出目錄之前就先存起來，因為可能收不到回應。
    pub pending: Option<String>,
    /// 目錄不再使用的檔案，以及何時發現的（Unix 秒）。
    pub retired: BTreeMap<String, u64>,
    /// 已經上傳、目錄還沒提到的資料。中途斷線時，下一次從這裡接著傳。
    #[serde(default)]
    pub uploaded: BTreeMap<String, PartEntry>,
    /// 上次送出時每一份的筆數。S3 上的目錄不見或損壞時，仍然能發現資料變少。
    #[serde(default)]
    pub rows: BTreeMap<String, usize>,
}

/// 對另一台電腦的紀錄，和它的資料一起存在資料庫。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Seen {
    pub id: String,
    pub name: String,
    pub seq: u64,
    pub nonce: String,
    pub etag: String,
    pub parts: BTreeMap<String, String>,
    pub peers: BTreeMap<String, u64>,
}

pub(crate) type SeenMap = BTreeMap<String, Seen>;

/// 使用者看過說明後，同意跳過的檢查。兩種分開問：同意換掉別人寫的目錄，不代表同意資料變少。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Force {
    /// 儲存空間裡的目錄不是從這裡送出的、比較舊或已經損壞。
    pub replace: bool,
    /// 這台電腦的資料明顯變少。
    pub shrink: bool,
}

/// 筆數明顯變少的月份。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Lost {
    pub month: String,
    pub before: usize,
    pub after: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum PublishError {
    Store(Error),
    Local(String),
    /// 儲存空間裡的目錄不是這個安裝寫的。
    DuplicateDevice,
    /// 儲存空間裡的目錄比上次送出的舊。
    Stale,
    /// 目錄打不開：損壞，或被沒有金鑰的人改過。
    Unreadable,
    /// 目錄是較新的程式寫的。
    NewerFormat,
    Shrunk(Vec<Lost>),
    /// 送到一半時，使用者中斷、暫停或改了設定。
    Changed,
}

impl PublishError {
    /// 使用者確認後要用的選項，包含之前已經同意的 `given`；不能跳過時是 `None`。
    pub(crate) fn force(&self, given: Force) -> Option<Force> {
        match self {
            Self::DuplicateDevice | Self::Stale | Self::Unreadable => Some(Force {
                replace: true,
                ..given
            }),
            Self::Shrunk(_) => Some(Force {
                shrink: true,
                ..given
            }),
            Self::Store(_) | Self::Local(_) | Self::NewerFormat | Self::Changed => None,
        }
    }
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::Local(error) => f.write_str(error),
            Self::DuplicateDevice => f.write_str(
                "S3 上有這台電腦的資料，但不是從這裡送出的。可能是還原過備份，或整個資料夾被\
                 複製到另一台電腦",
            ),
            Self::Stale => f.write_str("S3 上這台電腦的資料比上次送出的舊"),
            Self::Unreadable => f.write_str("S3 上這台電腦的資料已經損壞"),
            Self::Changed => f.write_str("同步設定已經改變，先停止這一次"),
            Self::NewerFormat => f.write_str("這台電腦上次是用較新的版本送出，請先更新程式"),
            Self::Shrunk(months) => {
                let months: Vec<_> = (months.iter())
                    .map(|lost| {
                        format!("{} 從 {} 筆變成 {} 筆", lost.month, lost.before, lost.after)
                    })
                    .collect();
                let months = months.join("、");
                write!(f, "這台電腦的資料明顯變少（{months}），已停止送出")
            }
        }
    }
}

impl From<Error> for PublishError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

/// 為什麼還沒讀到。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Wait {
    /// 目錄提到的檔案還不在。
    NotArrived,
    Denied,
    Unreachable,
}

impl std::fmt::Display for Wait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotArrived => "檔案還沒到",
            Self::Denied => "沒有權限讀取",
            Self::Unreachable => "暫時讀不到",
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Status {
    Updated,
    Unchanged,
    /// 還沒到齊，保留上次的資料。
    Waiting(Wait),
    NeedsUpdate,
    /// 內容被改過，或放在別的名稱底下。
    Tampered,
    /// 儲存空間換回了較舊的版本。
    RolledBack,
    /// 兩個安裝用同一個裝置 ID 送出。
    Forked,
    /// 以前有，現在不在清單上。保留本機的資料。
    Vanished,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PullReport {
    /// 裝置標籤。
    pub tag: String,
    /// 對方的名稱；從來沒有讀到過就是 `None`。
    pub name: Option<String>,
    pub status: Status,
}

#[derive(Debug)]
pub(crate) enum PullError {
    Store(Error),
    Local(String),
}

impl std::fmt::Display for PullError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::Local(error) => f.write_str(error),
        }
    }
}

impl From<Error> for PullError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

/// 送出時的選項。
pub(crate) struct Options<'a> {
    /// 這個月份（含）之後每天一份。
    pub recent: &'a str,
    pub titles: bool,
    pub force: Force,
    /// 現在的 Unix 秒。
    pub now: u64,
    /// 每次上傳前再問一次；使用者中斷連線後不可以繼續送。
    pub go_on: &'a dyn Fn() -> bool,
}

pub(crate) struct Space<'a, S: Store + ?Sized> {
    pub store: &'a S,
    pub keys: &'a Keys,
    pub prefix: &'a str,
    /// 測試連線時的結果。
    pub conditional_writes: bool,
}

/// 準備好、還沒上傳的一份資料。
struct Prepared {
    part: String,
    sha256: String,
    rows: usize,
    zipped: Vec<u8>,
}

impl<S: Store + ?Sized> Space<'_, S> {
    pub(super) fn manifest_key(&self, tag: &str) -> String {
        format!("{}v2/{}/m/{tag}", self.prefix, self.keys.id())
    }

    pub(super) fn part_key(&self, tag: &str, object: &str) -> String {
        format!("{}v2/{}/o/{tag}/{object}", self.prefix, self.keys.id())
    }

    fn open_manifest(&self, key: &str, body: &[u8]) -> Result<Manifest, ManifestError> {
        #[derive(Deserialize)]
        struct FormatOnly {
            format: u32,
        }
        let plain = self
            .keys
            .open(Type::Manifest, key, body)
            .map_err(|_: OpenError| ManifestError::Invalid)?;
        // 新版可能改了其他欄位，先只看格式版本。
        let format: FormatOnly =
            serde_json::from_slice(&plain).map_err(|_| ManifestError::Invalid)?;
        if format.format > FORMAT {
            return Err(ManifestError::NewerFormat);
        }
        let manifest: Manifest =
            serde_json::from_slice(&plain).map_err(|_| ManifestError::Invalid)?;
        let is_hex = |text: &str, length: usize| {
            text.len() == length && text.bytes().all(|byte| byte.is_ascii_hexdigit())
        };
        let valid = canonical_device_id(&manifest.device_id).is_some()
            && manifest.parts.len() <= MAX_PARTS
            && manifest.parts.iter().all(|(part, entry)| {
                snapshot::is_valid_part(part)
                    && is_hex(&entry.sha256, 64)
                    && is_hex(&entry.object, 32)
                    && entry.bytes <= MAX_PART
            });
        valid.then_some(manifest).ok_or(ManifestError::Invalid)
    }

    /// `save` 回傳之前，必須已經把紀錄寫進磁碟。回傳這次送出的筆數。
    pub fn publish(
        &self,
        conn: &Connection,
        device: &LocalDevice,
        peers: &SeenMap,
        state: &mut Published,
        options: &Options<'_>,
        save: &mut dyn FnMut(&Published) -> Result<(), String>,
    ) -> Result<usize, PublishError> {
        let tag = self.keys.device_tag(&device.id);
        let key = self.manifest_key(&tag);
        // 用清單判斷存不存在：權限不足時，S3 對不存在的物件會回 403 而不是 404。
        let listed = self.store.list(&key)?;
        let listed = listed.into_iter().find(|meta| meta.key == key);
        let current = match &listed {
            None => Got::Missing,
            Some(listed) => match self.store.get(&key, MAX_MANIFEST, None) {
                // 自己寫的不會這麼大，當作損壞的內容處理。
                Err(error) if error.kind == Kind::TooLarge => {
                    Got::Body(Vec::new(), listed.tag.clone())
                }
                current => current?,
            },
        };
        let mut ours = false;
        let (previous, when) = match current {
            Got::Body(body, etag) => {
                let previous = match self.open_manifest(&key, &body) {
                    Ok(manifest) => Some(manifest),
                    Err(ManifestError::NewerFormat) => return Err(PublishError::NewerFormat),
                    Err(ManifestError::Invalid) if options.force.replace => None,
                    Err(ManifestError::Invalid) => return Err(PublishError::Unreadable),
                };
                if let Some(manifest) = &previous {
                    ours = manifest.nonce == state.nonce
                        || Some(&manifest.nonce) == state.pending.as_ref();
                    if !ours && !options.force.replace {
                        return Err(if manifest.seq < state.seq {
                            PublishError::Stale
                        } else {
                            PublishError::DuplicateDevice
                        });
                    }
                    if ours {
                        // 上次寫完目錄後就結束的話，先補上紀錄。否則下一個 `pending`
                        // 會蓋掉唯一能證明那份是自己寫的資料。
                        state.nonce = manifest.nonce.clone();
                        state.seq = manifest.seq;
                    }
                }
                (previous, When::Matches(etag))
            }
            _ => (None, When::Absent),
        };
        let before = previous.as_ref().map(|manifest| &manifest.parts);
        let folder = self.part_key(&tag, "");
        let stored: BTreeMap<String, u64> = self
            .store
            .list(&folder)?
            .into_iter()
            .filter_map(|meta| Some((meta.key.strip_prefix(&folder)?.to_string(), meta.size)))
            .collect();

        // 內容相同而且檔案還在，就沿用。
        let reuse = |part: &str, sha256: &str| {
            [
                before.and_then(|before| before.get(part)),
                state.uploaded.get(part),
            ]
            .into_iter()
            .flatten()
            .find(|entry| entry.sha256 == sha256 && stored.get(&entry.object) == Some(&entry.bytes))
            .cloned()
        };
        let rows = before.into_iter().flatten();
        let mut rows_before = by_month(rows.map(|(part, entry)| (part, entry.rows)));
        if !ours {
            // S3 上的目錄不見、比較舊或不是自己寫的，要和上次送出的一起比。
            for (month, rows) in by_month(state.rows.iter().map(|(part, rows)| (part, *rows))) {
                let before = rows_before.entry(month).or_default();
                *before = rows.max(*before);
            }
        }
        let (mut entries, waiting) = prepare(conn, device, &rows_before, options, &reuse)?;
        let allowed = |when: When| match self.conditional_writes {
            true => when,
            false => When::Always,
        };
        // 先上傳資料。目錄還沒提到它們之前，沒有人會讀。
        for part in waiting {
            if !(options.go_on)() {
                return Err(PublishError::Changed);
            }
            let object = random_name();
            let object_key = self.part_key(&tag, &object);
            let sealed = self.keys.seal(Type::Part, &object_key, &part.zipped);
            if sealed.len() as u64 > MAX_PART {
                return Err(Error::new(Kind::TooLarge).into());
            }
            // 名稱是隨機的，已經存在只可能是自己重試的那一次。
            match (self.store).put(&object_key, &sealed, &allowed(When::Absent)) {
                Err(error) if error.kind != Kind::Conflict => return Err(error.into()),
                _ => {}
            }
            let entry = PartEntry {
                object,
                sha256: part.sha256,
                rows: part.rows,
                bytes: sealed.len() as u64,
            };
            state.uploaded.insert(part.part.clone(), entry.clone());
            save(state).map_err(PublishError::Local)?;
            entries.insert(part.part, entry);
        }

        if !(options.go_on)() {
            return Err(PublishError::Changed);
        }
        let known = peers.values().filter_map(|seen| seen.peers.get(&tag));
        let last = (known.copied().max().unwrap_or(0))
            .max(previous.as_ref().map_or(0, |manifest| manifest.seq))
            .max(state.seq);
        let rows = entries.values().map(|entry| entry.rows).sum();
        let manifest = Manifest {
            format: FORMAT,
            device_id: device.id.clone(),
            name: device.name.clone(),
            platform: std::env::consts::OS.to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            published_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            seq: last + 1,
            nonce: random_name(),
            parts: entries,
            peers: (peers.iter())
                .map(|(tag, seen)| (tag.clone(), seen.seq))
                .collect(),
        };
        state.pending = Some(manifest.nonce.clone());
        save(state).map_err(PublishError::Local)?;
        let plain = serde_json::to_vec(&manifest)
            .map_err(|error| PublishError::Local(error.to_string()))?;
        let sealed = self.keys.seal(Type::Manifest, &key, &plain);
        match self.store.put(&key, &sealed, &allowed(when)) {
            Ok(_) => {}
            // 另一台電腦先寫了，或是自己的請求成功但沒收到回應。
            Err(error) if error.kind == Kind::Conflict => {
                let found = self.store.get(&key, MAX_MANIFEST, None)?;
                let ours = matches!(&found, Got::Body(body, _)
                    if self.open_manifest(&key, body)
                        .is_ok_and(|stored| stored.nonce == manifest.nonce));
                if !ours {
                    return Err(PublishError::DuplicateDevice);
                }
            }
            Err(error) => return Err(error.into()),
        }
        state.seq = manifest.seq;
        state.nonce = manifest.nonce;
        state.pending = None;
        state.uploaded.clear();
        state.rows = (manifest.parts.iter())
            .map(|(part, entry)| (part.clone(), entry.rows))
            .collect();

        // 只清理自己的資料夾，而且從「發現不再使用」起算夠久才刪。
        let used: Vec<_> = manifest.parts.values().map(|entry| &entry.object).collect();
        (state.retired).retain(|object, _| stored.contains_key(object) && !used.contains(&object));
        for object in stored.keys().filter(|object| !used.contains(object)) {
            let since = *state.retired.entry(object.clone()).or_insert(options.now);
            let old = options.now.saturating_sub(since) >= GRACE_SECONDS;
            if old && self.store.delete(&self.part_key(&tag, object)).is_ok() {
                state.retired.remove(object);
            }
        }
        save(state).map_err(PublishError::Local)?;
        Ok(rows)
    }

    /// 讀取其他電腦。一台有問題不影響其他台；每讀完一台就呼叫 `save`。
    pub fn pull(
        &self,
        conn: &mut Connection,
        own_id: &str,
        seen: &mut SeenMap,
        save: &mut dyn FnMut(&Connection, &SeenMap) -> Result<(), String>,
    ) -> Result<Vec<PullReport>, PullError> {
        let own = self.keys.device_tag(own_id);
        let folder = self.manifest_key("");
        let mut found = BTreeMap::new();
        let mut failed = None;
        // 連續兩台都連不到就是網路的問題，不必每台都等到逾時。
        let mut offline = 0;
        for meta in self.store.list(&folder)? {
            let Some(tag) =
                (meta.key.strip_prefix(&folder)).filter(|tag| *tag != own && is_tag(tag))
            else {
                continue;
            };
            let result = match offline {
                0 | 1 => self.pull_device(conn, tag, &meta.tag, seen),
                _ => Err(Error::new(Kind::Offline).into()),
            };
            match &result {
                Err(PullError::Store(error)) if error.kind == Kind::Offline => offline += 1,
                _ => offline = 0,
            }
            let status = match result {
                Ok(status) => status,
                Err(PullError::Store(error)) => match error.kind {
                    Kind::Denied => Status::Waiting(Wait::Denied),
                    Kind::TooLarge => Status::Tampered,
                    _ if error.is_temporary() => {
                        failed.get_or_insert(error);
                        Status::Waiting(Wait::Unreachable)
                    }
                    _ => Status::Waiting(Wait::NotArrived),
                },
                Err(error) => return Err(error),
            };
            if status == Status::Updated {
                save(conn, seen).map_err(PullError::Local)?;
            }
            found.insert(tag.to_string(), status);
        }
        // 只有一台讀不到時繼續讀其他台；全部都讀不到，就是連線的問題。
        let is_waiting = |status: &Status| matches!(status, Status::Waiting(_));
        if let Some(error) = failed.filter(|_| found.values().all(is_waiting)) {
            return Err(error.into());
        }
        for tag in seen.keys() {
            found.entry(tag.clone()).or_insert(Status::Vanished);
        }
        // 其他電腦看過比這裡更新的版本。
        for (tag, known) in seen.iter() {
            let newest = seen.values().filter_map(|other| other.peers.get(tag)).max();
            let is_quiet = matches!(found.get(tag), Some(Status::Unchanged | Status::Updated));
            if is_quiet && newest.is_some_and(|newest| *newest > known.seq) {
                found.insert(tag.clone(), Status::RolledBack);
            }
        }
        let name = |tag: &str| seen.get(tag).map(|seen| seen.name.clone());
        Ok((found.into_iter())
            .map(|(tag, status)| PullReport {
                name: name(&tag),
                tag,
                status,
            })
            .collect())
    }

    fn pull_device(
        &self,
        conn: &mut Connection,
        tag: &str,
        listed: &Tag,
        seen: &mut SeenMap,
    ) -> Result<Status, PullError> {
        let key = self.manifest_key(tag);
        let known = seen.get(tag).cloned().unwrap_or_default();
        // 資料庫重建過，或曾經改用資料夾同步時，紀錄和實際的內容會不同。
        let applied = match known.id.is_empty() {
            true => BTreeMap::new(),
            false => store::applied_months(conn, &known.id).map_err(PullError::Local)?,
        };
        let known_tag =
            (!known.etag.is_empty() && applied == known.parts).then(|| Tag(known.etag.clone()));
        // 清單就帶有每一份的 ETag，沒有新資料時一輪只要一個請求。
        if known_tag.as_ref().is_some_and(|tag| tag == listed) {
            return Ok(Status::Unchanged);
        }
        // 讀到目錄之後，資料可能剛好被對方清掉，所以重讀一次。
        for round in 0..2 {
            let (body, etag) = match self.store.get(&key, MAX_MANIFEST, known_tag.as_ref())? {
                Got::Body(body, etag) => (body, etag),
                Got::Unchanged => return Ok(Status::Unchanged),
                Got::Missing => return Ok(Status::Vanished),
            };
            let manifest = match self.open_manifest(&key, &body) {
                Ok(manifest) => manifest,
                Err(ManifestError::NewerFormat) => return Ok(Status::NeedsUpdate),
                Err(ManifestError::Invalid) => return Ok(Status::Tampered),
            };
            if self.keys.device_tag(&manifest.device_id) != tag {
                return Ok(Status::Tampered);
            }
            if manifest.seq < known.seq {
                return Ok(Status::RolledBack);
            }
            if manifest.seq == known.seq && manifest.nonce != known.nonce {
                return Ok(Status::Forked);
            }
            match self.apply(conn, tag, &manifest)? {
                Status::Waiting(_) if round == 0 => continue,
                Status::Updated => {}
                status => return Ok(status),
            }
            let name = clean_name(&manifest.name).unwrap_or_else(|| manifest.device_id.clone());
            let parts = manifest.parts.into_iter();
            let now = Seen {
                id: manifest.device_id,
                name,
                seq: manifest.seq,
                nonce: manifest.nonce,
                etag: etag.0,
                parts: parts.map(|(part, entry)| (part, entry.sha256)).collect(),
                peers: manifest.peers,
            };
            seen.insert(tag.into(), now);
            return Ok(Status::Updated);
        }
        Ok(Status::Waiting(Wait::NotArrived))
    }

    /// 下載有變的資料。會取代舊資料時全部放進同一筆交易，報表才不會少算或重複；只有新增時
    /// 分批寫入，第一次讀取中途斷線後可以接著讀。
    fn apply(
        &self,
        conn: &mut Connection,
        tag: &str,
        manifest: &Manifest,
    ) -> Result<Status, PullError> {
        let applied = store::applied_months(conn, &manifest.device_id).map_err(PullError::Local)?;
        let changed: Vec<String> = (manifest.parts.iter())
            .filter(|(part, entry)| applied.get(*part) != Some(&entry.sha256))
            .map(|(part, _)| part.clone())
            .collect();
        let total: u64 = changed.iter().map(|part| manifest.parts[part].bytes).sum();
        if total > MAX_ROUND {
            return Ok(Status::Tampered);
        }
        let current: BTreeMap<String, String> = (manifest.parts.iter())
            .map(|(part, entry)| (part.clone(), entry.sha256.clone()))
            .collect();
        let only_adds = applied
            .iter()
            .all(|(part, sha)| current.get(part) == Some(sha));
        if only_adds && changed.len() > 1 {
            let mut so_far = applied;
            for part in changed {
                so_far.insert(part.clone(), current[&part].clone());
                match self.load(conn, tag, manifest, &so_far, &[part])? {
                    Status::Updated => {}
                    status => return Ok(status),
                }
            }
            return Ok(Status::Updated);
        }
        self.load(conn, tag, manifest, &current, &changed)
    }

    /// 下載 `changed`，連同已經有的一起成為 `current`。
    fn load(
        &self,
        conn: &mut Connection,
        tag: &str,
        manifest: &Manifest,
        current: &BTreeMap<String, String>,
        changed: &[String],
    ) -> Result<Status, PullError> {
        let mut loaded = BTreeMap::new();
        for part in changed {
            let entry = &manifest.parts[part];
            let key = self.part_key(tag, &entry.object);
            let body = match self.store.get(&key, entry.bytes, None) {
                Ok(Got::Body(body, _)) => body,
                Ok(_) => return Ok(Status::Waiting(Wait::NotArrived)),
                Err(error) if error.kind == Kind::Denied => {
                    return Ok(Status::Waiting(Wait::Denied));
                }
                Err(error) if error.kind == Kind::TooLarge => return Ok(Status::Tampered),
                Err(error) => return Err(error.into()),
            };
            let Ok(zipped) = self.keys.open(Type::Part, &key, &body) else {
                return Ok(Status::Tampered);
            };
            loaded.insert(part.as_str(), zipped);
        }
        let text = |text: &str| clean_name(text).unwrap_or_default();
        let device = RemoteDevice {
            id: manifest.device_id.clone(),
            name: clean_name(&manifest.name).unwrap_or_else(|| manifest.device_id.clone()),
            platform: text(&manifest.platform),
            app_version: text(&manifest.app_version),
            published_at: text(&manifest.published_at),
        };
        let load = |part: &str, row: &mut dyn FnMut(Vec<Value>) -> rusqlite::Result<()>| {
            let entry = &manifest.parts[part];
            snapshot::read_rows(
                loaded[part].as_slice(),
                part,
                &entry.sha256,
                entry.rows,
                row,
            )
        };
        match store::replace_months(conn, &device, current, changed, load) {
            Ok(()) => Ok(Status::Updated),
            Err(ReplaceError::Unreadable(_)) => Ok(Status::Tampered),
            Err(ReplaceError::Database(error)) => Err(PullError::Local(format!(
                "寫入「{}」的資料失敗: {error}",
                device.name
            ))),
        }
    }
}

enum ManifestError {
    NewerFormat,
    Invalid,
}

fn is_tag(name: &str) -> bool {
    name.len() == 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

type Entries = BTreeMap<String, PartEntry>;

/// 從資料庫準備好要上傳的資料。全部在同一筆交易裡讀，看到的才是同一個時間點；上傳可能很慢，
/// 所以讀完就結束交易。
fn prepare(
    conn: &Connection,
    device: &LocalDevice,
    before: &BTreeMap<String, usize>,
    options: &Options<'_>,
    reuse: &dyn Fn(&str, &str) -> Option<PartEntry>,
) -> Result<(Entries, Vec<Prepared>), PublishError> {
    let conn = conn
        .unchecked_transaction()
        .map_err(|error| PublishError::Local(format!("讀取本機使用量失敗: {error}")))?;
    let counts = snapshot::part_counts(&conn, options.recent).map_err(PublishError::Local)?;
    if !options.force.shrink {
        let now = by_month(counts.iter().map(|(part, rows)| (part, *rows)));
        check_shrink(before, &now)?;
    }
    let (mut entries, mut waiting) = (Entries::new(), Vec::new());
    for part in counts.keys() {
        let built = snapshot::build_part(&conn, &device.id, part, options.recent, options.titles)
            .map_err(PublishError::Local)?;
        if let Some(entry) = reuse(part, &built.sha256) {
            entries.insert(part.clone(), entry);
            continue;
        }
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        let zipped = (encoder.write_all(&built.content))
            .and_then(|()| encoder.finish())
            .map_err(|error| PublishError::Local(format!("壓縮 {part} 失敗: {error}")))?;
        waiting.push(Prepared {
            part: part.clone(),
            sha256: built.sha256,
            rows: built.rows,
            zipped,
        });
    }
    Ok((entries, waiting))
}

/// 每天一份的月份之後會合併成一份，不能用名稱直接比，所以先加總成每月的筆數。
fn by_month<'a>(parts: impl Iterator<Item = (&'a String, usize)>) -> BTreeMap<String, usize> {
    let mut months = BTreeMap::new();
    for (part, rows) in parts {
        let month = part.get(..7).unwrap_or(part).to_string();
        *months.entry(month).or_default() += rows;
    }
    months
}

fn check_shrink(
    before: &BTreeMap<String, usize>,
    after: &BTreeMap<String, usize>,
) -> Result<(), PublishError> {
    let mut lost = 0;
    let mut months = Vec::new();
    for (month, &before) in before {
        let after = after.get(month).copied().unwrap_or(0);
        if after * 2 < before {
            lost += before - after;
            months.push(Lost {
                month: month.clone(),
                before,
                after,
            });
        }
    }
    if lost < SHRINK_GUARD_MIN_ROWS {
        return Ok(());
    }
    Err(PublishError::Shrunk(months))
}
