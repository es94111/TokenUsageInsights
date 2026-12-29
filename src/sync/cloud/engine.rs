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

#[derive(Debug)]
pub(crate) enum PublishError {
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
    Shrunk(String),
}

impl PublishError {
    /// 使用者確認後，可以直接以這台電腦的資料覆蓋。
    pub fn can_force(&self) -> bool {
        matches!(
            self,
            Self::DuplicateDevice | Self::Stale | Self::Unreadable | Self::Shrunk(_)
        )
    }
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::Local(error) => f.write_str(error),
            Self::DuplicateDevice => f.write_str(
                "S3 上有另一個程式用同一個身分送出資料，可能是整個資料夾被複製到另一台電腦",
            ),
            Self::Stale => f.write_str("S3 上這台電腦的資料比上次送出的舊"),
            Self::Unreadable => f.write_str("S3 上這台電腦的資料已經損壞"),
            Self::NewerFormat => f.write_str("這台電腦上次是用較新的版本送出，請先更新程式"),
            Self::Shrunk(details) => {
                write!(f, "這台電腦的資料明顯變少（{details}），已停止送出")
            }
        }
    }
}

impl From<Error> for PublishError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Status {
    Updated,
    Unchanged,
    /// 還沒到齊，保留上次的資料。
    Waiting(&'static str),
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

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct PullReport {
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
    /// 使用者確認過，以這台電腦的資料為準。
    pub force: bool,
    /// 現在的 Unix 秒。
    pub now: u64,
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
        let exists = self.store.list(&key)?.iter().any(|meta| meta.key == key);
        let current = if exists {
            self.store.get(&key, MAX_MANIFEST, None)?
        } else {
            Got::Missing
        };
        let (previous, when) = match current {
            Got::Body(body, etag) => {
                let previous = match self.open_manifest(&key, &body) {
                    Ok(manifest) => Some(manifest),
                    Err(ManifestError::NewerFormat) => return Err(PublishError::NewerFormat),
                    Err(ManifestError::Invalid) if options.force => None,
                    Err(ManifestError::Invalid) => return Err(PublishError::Unreadable),
                };
                if let Some(manifest) = &previous {
                    let ours = manifest.nonce == state.nonce
                        || Some(&manifest.nonce) == state.pending.as_ref();
                    if !ours && !options.force {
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

        let is_stored = |entry: &PartEntry| stored.get(&entry.object) == Some(&entry.bytes);
        let (mut entries, waiting) = prepare(conn, device, before, options, &is_stored)?;
        let allowed = |when: When| match self.conditional_writes {
            true => when,
            false => When::Always,
        };
        // 先上傳資料。目錄還沒提到它們之前，沒有人會讀。
        for part in waiting {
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
            entries.insert(part.part, entry);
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
        for meta in self.store.list(&folder)? {
            let Some(tag) =
                (meta.key.strip_prefix(&folder)).filter(|tag| *tag != own && is_tag(tag))
            else {
                continue;
            };
            let status = match self.pull_device(conn, tag, &meta.tag, seen) {
                Ok(status) => status,
                Err(PullError::Store(error)) if !error.is_temporary() => match error.kind {
                    Kind::Denied => Status::Waiting("沒有權限讀取"),
                    _ => Status::Waiting("檔案還沒到"),
                },
                Err(error) => return Err(error),
            };
            if status == Status::Updated {
                save(conn, seen).map_err(PullError::Local)?;
            }
            found.insert(tag.to_string(), status);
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
        Ok(Status::Waiting("檔案還沒到"))
    }

    /// 下載有變的資料，全部放進同一筆交易。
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
        let mut loaded = BTreeMap::new();
        for part in &changed {
            let entry = &manifest.parts[part];
            let key = self.part_key(tag, &entry.object);
            let body = match self.store.get(&key, entry.bytes, None) {
                Ok(Got::Body(body, _)) => body,
                Ok(_) => return Ok(Status::Waiting("檔案還沒到")),
                Err(error) if error.kind == Kind::Denied => {
                    return Ok(Status::Waiting("沒有權限讀取"));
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
        let current: BTreeMap<String, String> = (manifest.parts.iter())
            .map(|(part, entry)| (part.clone(), entry.sha256.clone()))
            .collect();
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
        match store::replace_months(conn, &device, &current, &changed, load) {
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
    before: Option<&Entries>,
    options: &Options<'_>,
    is_stored: &dyn Fn(&PartEntry) -> bool,
) -> Result<(Entries, Vec<Prepared>), PublishError> {
    let conn = conn
        .unchecked_transaction()
        .map_err(|error| PublishError::Local(format!("讀取本機使用量失敗: {error}")))?;
    let counts = snapshot::part_counts(&conn, options.recent).map_err(PublishError::Local)?;
    if let Some(before) = before.filter(|_| !options.force) {
        let before = before.iter().map(|(part, entry)| (part, entry.rows));
        check_shrink(before, counts.iter().map(|(part, rows)| (part, *rows)))?;
    }
    let (mut entries, mut waiting) = (Entries::new(), Vec::new());
    for part in counts.keys() {
        let built = snapshot::build_part(&conn, &device.id, part, options.recent, options.titles)
            .map_err(PublishError::Local)?;
        let same = before
            .and_then(|before| before.get(part))
            .filter(|entry| entry.sha256 == built.sha256 && is_stored(entry));
        if let Some(entry) = same {
            entries.insert(part.clone(), entry.clone());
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

/// 逐月比較：每天一份的月份之後會合併成一份，不能用名稱直接比。
fn check_shrink<'a>(
    before: impl Iterator<Item = (&'a String, usize)>,
    after: impl Iterator<Item = (&'a String, usize)>,
) -> Result<(), PublishError> {
    fn by_month<'a>(parts: impl Iterator<Item = (&'a String, usize)>) -> BTreeMap<&'a str, usize> {
        let mut months = BTreeMap::new();
        for (part, rows) in parts {
            *months.entry(part.get(..7).unwrap_or(part)).or_default() += rows;
        }
        months
    }
    let (before, after) = (by_month(before), by_month(after));
    let mut lost = 0;
    let mut details = Vec::new();
    for (month, before) in before {
        let after = after.get(month).copied().unwrap_or(0);
        if after * 2 < before {
            lost += before - after;
            details.push(format!("{month} 從 {before} 筆變成 {after} 筆"));
        }
    }
    if lost < SHRINK_GUARD_MIN_ROWS {
        return Ok(());
    }
    Err(PublishError::Shrunk(details.join("、")))
}
