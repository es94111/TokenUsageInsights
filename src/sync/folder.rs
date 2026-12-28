//! 共用資料夾的讀寫。
//!
//! ```text
//! <資料夾>/token-usage-insights/v1/devices/<裝置 ID>/
//!   manifest.json                 目錄，最後才更新
//!   2026-12.<雜湊前 16 碼>.jsonl.gz
//! ```
//!
//! 雲端硬碟可能先送到目錄、檔案只下載一半，或產生衝突副本。讀取端必須等目錄列出的
//! 檔案全部到齊且雜湊正確才套用；檔案不見不代表刪除。

use super::device::{clean_name, LocalDevice};
use super::snapshot;
use super::store::{self, RemoteDevice, ReplaceError};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

const FORMAT: u32 = 1;
const MANIFEST: &str = "manifest.json";
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MONTH_BYTES: u64 = 512 * 1024 * 1024;
/// 縮水的月份合計少掉這麼多筆才停止發布，避免為了幾筆修正誤擋。
const SHRINK_GUARD_MIN_ROWS: usize = 20;

#[derive(Debug, Deserialize, Serialize)]
struct Manifest {
    format: u32,
    device_id: String,
    name: String,
    platform: String,
    app_version: String,
    published_at: String,
    months: BTreeMap<String, ManifestMonth>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct ManifestMonth {
    sha256: String,
    rows: usize,
    bytes: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct PublishReport {
    pub rows: usize,
    pub written_months: Vec<String>,
    pub removed_months: Vec<String>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PullStatus {
    Updated(Vec<String>),
    Unchanged,
    /// 尚未到齊或內容不完整，保留上次成功的資料。
    Waiting(String),
    /// 對方使用較新的格式，這一版看不懂。
    NeedsUpdate,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct PullReport {
    pub device_id: String,
    pub name: String,
    pub status: PullStatus,
}

fn devices_dir(root: &Path) -> Result<PathBuf, String> {
    // 不自動建立共用資料夾本身：雲端硬碟沒掛載時，建立出來的只是一個沒人看得到的空目錄。
    if !root.is_dir() {
        return Err(format!("找不到共用資料夾: {}", root.display()));
    }
    Ok(root.join("token-usage-insights").join("v1").join("devices"))
}

fn month_file_name(month: &str, sha256: &str) -> String {
    format!("{month}.{}.jsonl.gz", &sha256[..16])
}

pub(crate) fn publish(
    conn: &rusqlite::Connection,
    root: &Path,
    device: &LocalDevice,
    allow_shrink: bool,
) -> Result<PublishReport, String> {
    let dir = devices_dir(root)?.join(&device.id);
    let previous = match read_manifest(&dir) {
        Ok(previous) => previous,
        Err(ManifestError::NewerFormat) => {
            return Err("這台電腦上次是用較新的版本發布，請先更新程式。".to_string());
        }
        // 讀不到上次的內容就無法判斷資料有沒有變少，不可當成第一次發布。
        Err(ManifestError::Invalid(reason)) if !allow_shrink => {
            return Err(format!(
                "無法確認這台電腦上次發布的內容（{reason}）。等雲端硬碟同步完成後再試，或加上 --force 直接覆蓋。"
            ));
        }
        Err(ManifestError::Invalid(_)) => None,
    };
    // 各月份分開讀取，用同一筆交易確保看到的是同一個時間點的資料。
    let conn = conn
        .unchecked_transaction()
        .map_err(|error| format!("讀取本機使用量失敗: {error}"))?;
    let months = snapshot::month_counts(&conn)?;
    let previous_months = previous.map(|manifest| manifest.months).unwrap_or_default();
    if !allow_shrink {
        check_shrink(&previous_months, &months)?;
    }

    fs::create_dir_all(&dir).map_err(|error| format!("無法建立 {}: {error}", dir.display()))?;
    let mut manifest_months = BTreeMap::new();
    let mut written_months = Vec::new();
    for month in months.keys() {
        let snapshot = snapshot::build_month(&conn, &device.id, month)?;
        let path = dir.join(month_file_name(month, &snapshot.sha256));
        let unchanged = previous_months.get(month).filter(|entry| {
            entry.sha256 == snapshot.sha256
                && fs::metadata(&path).is_ok_and(|file| file.len() == entry.bytes)
        });
        let entry = match unchanged {
            Some(entry) => entry.clone(),
            None => {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
                let compressed = encoder
                    .write_all(&snapshot.content)
                    .and_then(|()| encoder.finish())
                    .map_err(|error| format!("壓縮 {month} 失敗: {error}"))?;
                write_atomically(&path, &compressed)?;
                written_months.push(month.clone());
                ManifestMonth {
                    sha256: snapshot.sha256.clone(),
                    rows: snapshot.rows,
                    bytes: compressed.len() as u64,
                }
            }
        };
        manifest_months.insert(month.clone(), entry);
    }

    let manifest = Manifest {
        format: FORMAT,
        device_id: device.id.clone(),
        name: device.name.clone(),
        platform: std::env::consts::OS.to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        published_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        months: manifest_months,
    };
    let content = serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?;
    write_atomically(&dir.join(MANIFEST), &content)?;
    remove_stale_months(&dir, &manifest);
    let removed_months = previous_months
        .into_keys()
        .filter(|month| !months.contains_key(month))
        .collect();
    Ok(PublishReport {
        rows: months.values().sum(),
        written_months,
        removed_months,
    })
}

/// 逐月檢查，不能只看總筆數：整個舊月份消失時，總數可能仍有一半以上，但其他電腦上
/// 的副本也許是最後一份。
fn check_shrink(
    previous: &BTreeMap<String, ManifestMonth>,
    current: &BTreeMap<String, usize>,
) -> Result<(), String> {
    let mut lost = 0;
    let mut details = Vec::new();
    for (month, before) in previous {
        let after = current.get(month).copied().unwrap_or(0);
        if after * 2 < before.rows {
            lost += before.rows - after;
            details.push(format!("{month} 從 {} 筆變成 {after} 筆", before.rows));
        }
    }
    if lost < SHRINK_GUARD_MIN_ROWS {
        return Ok(());
    }
    Err(format!(
        "這台電腦的資料明顯變少：{}。為避免洗掉其他電腦上的歷史資料，已停止發布。確認要覆蓋時，再加上 --force。",
        details.join("、")
    ))
}

/// 只清除自己資料夾裡、符合命名且目錄已不再引用的舊月份檔；其他檔案一律不碰。
fn remove_stale_months(dir: &Path, manifest: &Manifest) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((month, rest)) = name.split_once('.') else {
            continue;
        };
        let is_month_file = snapshot::is_valid_month(month)
            && rest.strip_suffix(".jsonl.gz").is_some_and(|hash| {
                hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
        let in_use = manifest
            .months
            .get(month)
            .is_some_and(|entry| month_file_name(month, &entry.sha256) == name);
        if is_month_file && !in_use {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn pull(
    conn: &mut rusqlite::Connection,
    root: &Path,
    local_id: &str,
) -> Result<Vec<PullReport>, String> {
    let dir = devices_dir(root)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("無法讀取 {}: {error}", dir.display())),
    };
    let mut ids: Vec<String> = entries
        .flatten()
        .filter_map(|entry| super::canonical_device_id(&entry.file_name().to_string_lossy()))
        .filter(|id| id != local_id)
        .collect();
    ids.sort();

    ids.into_iter()
        .map(|id| pull_device(conn, &dir.join(&id), id))
        .collect()
}

fn pull_device(
    conn: &mut rusqlite::Connection,
    dir: &Path,
    device_id: String,
) -> Result<PullReport, String> {
    let report = |name: &str, status| PullReport {
        device_id: device_id.clone(),
        name: name.to_string(),
        status,
    };
    let manifest = match read_manifest(dir) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Ok(report("?", PullStatus::Waiting("目錄還沒到".to_string()))),
        Err(ManifestError::NewerFormat) => return Ok(report("?", PullStatus::NeedsUpdate)),
        Err(ManifestError::Invalid(reason)) => {
            return Ok(report("?", PullStatus::Waiting(reason)));
        }
    };
    let name = clean_name(&manifest.name).unwrap_or_else(|| device_id.clone());
    if manifest.device_id != device_id {
        let reason = "目錄與資料夾的裝置 ID 不同".to_string();
        return Ok(report(&name, PullStatus::Waiting(reason)));
    }

    let applied = store::applied_months(conn, &device_id)?;
    let current: BTreeMap<String, String> = manifest
        .months
        .iter()
        .map(|(month, entry)| (month.clone(), entry.sha256.clone()))
        .collect();
    // 先逐月確認全部到齊且內容正確，這時可能要等雲端硬碟下載，不可以佔著資料庫。
    let mut changed = Vec::new();
    for (month, entry) in &manifest.months {
        if applied.get(month) == Some(&entry.sha256) {
            continue;
        }
        if let Err(ReplaceError::Unreadable(reason)) =
            read_month(dir, month, entry, &mut |_| Ok(()))
        {
            return Ok(report(&name, PullStatus::Waiting(reason)));
        }
        changed.push(month.clone());
    }

    let status = if applied == current {
        PullStatus::Unchanged
    } else {
        let gone = applied.keys().filter(|month| !current.contains_key(*month));
        PullStatus::Updated(changed.iter().chain(gone).cloned().collect())
    };
    let device = RemoteDevice {
        id: device_id.clone(),
        name: name.clone(),
        platform: manifest.platform,
        app_version: manifest.app_version,
        published_at: manifest.published_at,
    };
    let load = |month: &str, row: &mut dyn FnMut(Vec<Value>) -> rusqlite::Result<()>| {
        read_month(dir, month, &manifest.months[month], row)
    };
    match store::replace_months(conn, &device, &current, &changed, load) {
        Ok(()) => Ok(report(&name, status)),
        Err(ReplaceError::Unreadable(reason)) => Ok(report(&name, PullStatus::Waiting(reason))),
        Err(ReplaceError::Database(error)) => Err(format!("寫入「{name}」的資料失敗: {error}")),
    }
}

enum ManifestError {
    NewerFormat,
    Invalid(String),
}

fn read_manifest(dir: &Path) -> Result<Option<Manifest>, ManifestError> {
    #[derive(Deserialize)]
    struct FormatOnly {
        format: u32,
    }

    let invalid = |reason: String| ManifestError::Invalid(reason);
    let file = match fs::File::open(dir.join(MANIFEST)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(invalid(format!("無法讀取目錄: {error}"))),
    };
    let mut content = Vec::new();
    file.take(MAX_MANIFEST_BYTES)
        .read_to_end(&mut content)
        .map_err(|error| invalid(format!("無法讀取目錄: {error}")))?;
    let incomplete = |_| invalid("目錄內容不完整".to_string());
    // 先只看格式版本：新版可能改了其他欄位，直接解析會被誤判成檔案損壞。
    let version: FormatOnly = serde_json::from_slice(&content).map_err(incomplete)?;
    if version.format > FORMAT {
        return Err(ManifestError::NewerFormat);
    }
    let manifest: Manifest = serde_json::from_slice(&content).map_err(incomplete)?;
    let valid = manifest.months.iter().all(|(month, entry)| {
        snapshot::is_valid_month(month)
            && entry.sha256.len() == 64
            && entry.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if !valid {
        return Err(invalid("目錄內容不正確".to_string()));
    }
    Ok(Some(manifest))
}

/// 每次都從頭核對大小、筆數與雜湊，全部相符才算成功。`row` 可能已經收到一部分的列，
/// 所以失敗時呼叫端必須全部放棄。
fn read_month(
    dir: &Path,
    month: &str,
    entry: &ManifestMonth,
    row: &mut dyn FnMut(Vec<Value>) -> rusqlite::Result<()>,
) -> Result<(), ReplaceError> {
    let unreadable = |reason: String| ReplaceError::Unreadable(format!("{month}：{reason}"));
    let file = fs::File::open(dir.join(month_file_name(month, &entry.sha256)))
        .map_err(|_| unreadable("檔案還沒到".to_string()))?;
    if !file.metadata().is_ok_and(|file| file.len() == entry.bytes) {
        return Err(unreadable("檔案還沒下載完".to_string()));
    }
    let content = HashingReader {
        inner: GzDecoder::new(file).take(MAX_MONTH_BYTES),
        hasher: Sha256::new(),
    };
    let mut rows = snapshot::Rows::new(month, BufReader::new(content));
    while let Some(values) = rows.next_row().map_err(unreadable)? {
        row(values)?;
    }
    let count = rows.count;
    if hex::encode(rows.into_inner().into_inner().hasher.finalize()) != entry.sha256 {
        return Err(unreadable("檔案內容與目錄不符".to_string()));
    }
    if count != entry.rows {
        return Err(unreadable("筆數與目錄不符".to_string()));
    }
    Ok(())
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        Ok(read)
    }
}

/// 先寫入同目錄的暫存檔再改名，其他程式不會看到寫到一半的內容。
pub(crate) fn write_atomically(path: &Path, content: &[u8]) -> Result<(), String> {
    let describe = |error: std::io::Error| format!("無法寫入 {}: {error}", path.display());
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("無法寫入 {}", path.display()))?
        .to_string_lossy();
    let temporary = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    let result = fs::File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.sync_all()
        })
        .and_then(|()| rename_with_retry(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(describe)
}

/// 32 與 33 是 Windows 的「檔案被其他程式使用」，標準庫沒有對應的 `ErrorKind`。
fn is_file_in_use(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)))
}

/// Windows 上雲端硬碟或防毒程式正在讀取檔案時，改名會短暫失敗。
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut result = fs::rename(from, to);
    for _ in 0..5 {
        match &result {
            Err(error) if is_file_in_use(error) => {
                std::thread::sleep(std::time::Duration::from_millis(200));
                result = fs::rename(from, to);
            }
            _ => break,
        }
    }
    result
}
