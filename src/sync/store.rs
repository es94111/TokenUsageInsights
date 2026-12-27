//! 其他電腦的資料存放在這裡，和 `usage_entries` 完全分開。

use super::snapshot::{Kind, COLUMNS};
use rusqlite::{params, types::Value, Connection, TransactionBehavior};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RemoteDevice {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    pub published_at: String,
}

#[derive(Debug)]
pub(crate) enum ReplaceError {
    /// 驗證後、寫入前檔案又讀不到了，例如對方剛好發布新版本。下次再讀即可。
    Unreadable(String),
    Database(rusqlite::Error),
}

impl From<rusqlite::Error> for ReplaceError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    let columns = COLUMNS
        .iter()
        .map(|column| {
            let kind = match column.kind {
                Kind::Text => "TEXT",
                Kind::Integer => "INTEGER",
                Kind::Real => "REAL",
            };
            let required = if column.required { " NOT NULL" } else { "" };
            format!("{} {kind}{required}", column.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS sync_devices (
            device_id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            platform TEXT NOT NULL,
            app_version TEXT NOT NULL,
            published_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS sync_months (
            device_id TEXT NOT NULL,
            month TEXT NOT NULL,
            sha256 TEXT NOT NULL,
            PRIMARY KEY (device_id, month)
         );
         CREATE TABLE IF NOT EXISTS remote_usage_entries (
            device_id TEXT NOT NULL,
            month TEXT NOT NULL,
            {columns}
         );
         CREATE INDEX IF NOT EXISTS idx_remote_usage_date ON remote_usage_entries(date);
         CREATE INDEX IF NOT EXISTS idx_remote_usage_device
            ON remote_usage_entries(device_id, month);"
    ))
    .map_err(|error| format!("建立多機同步資料表失敗: {error}"))
}

/// 可直接放進 `FROM` 的遠端來源，欄位名稱與 `usage_entries` 相同。
///
/// 路徑沒有同步，`cwd` 改放電腦名稱，專案彙總才會依電腦分組，而不是全部混進
/// 「Unknown CWD」。
pub(crate) const REMOTE_ROWS_SQL: &str = "(SELECT r.*, NULL AS transcript_path,
        '[' || d.name || ']' AS cwd,
        'device:' || r.device_id || COALESCE(':' || r.source_key, '') AS source_dir_key
    FROM remote_usage_entries r JOIN sync_devices d ON d.device_id = r.device_id)";

pub(crate) fn list_devices(conn: &Connection) -> Result<Vec<RemoteDevice>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT device_id, name, platform, app_version, published_at
             FROM sync_devices ORDER BY name, device_id",
        )
        .map_err(|error| format!("讀取電腦清單失敗: {error}"))?;
    let devices = stmt
        .query_map([], |row| {
            Ok(RemoteDevice {
                id: row.get(0)?,
                name: row.get(1)?,
                platform: row.get(2)?,
                app_version: row.get(3)?,
                published_at: row.get(4)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(|error| format!("讀取電腦清單失敗: {error}"))?;
    Ok(devices)
}

pub(crate) fn applied_months(
    conn: &Connection,
    device_id: &str,
) -> Result<BTreeMap<String, String>, String> {
    let mut stmt = conn
        .prepare("SELECT month, sha256 FROM sync_months WHERE device_id = ?")
        .map_err(|error| format!("讀取同步進度失敗: {error}"))?;
    let months = stmt
        .query_map([device_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .and_then(Iterator::collect)
        .map_err(|error| format!("讀取同步進度失敗: {error}"))?;
    Ok(months)
}

/// 在同一筆交易內整月替換，任何一個月失敗就全部維持原樣。`current` 是對方目錄列出的
/// 全部月份，不在其中的舊月份代表對方已經沒有那個月的資料。
///
/// `load` 逐列提供 `changed` 的內容，不必把整個月份放進記憶體。交易期間其他寫入
/// 都要等待，所以呼叫前要先確認檔案已經在本機。
pub(crate) fn replace_months(
    conn: &mut Connection,
    device: &RemoteDevice,
    current: &BTreeMap<String, String>,
    changed: &[String],
    load: impl Fn(&str, &mut dyn FnMut(Vec<Value>) -> rusqlite::Result<()>) -> Result<(), ReplaceError>,
) -> Result<(), ReplaceError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO sync_devices (device_id, name, platform, app_version, published_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(device_id) DO UPDATE SET
            name = excluded.name, platform = excluded.platform,
            app_version = excluded.app_version, published_at = excluded.published_at",
        params![
            device.id,
            device.name,
            device.platform,
            device.app_version,
            device.published_at
        ],
    )?;

    let stored: Vec<String> = tx
        .prepare("SELECT month FROM sync_months WHERE device_id = ?")?
        .query_map([&device.id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let gone = stored.iter().filter(|month| !current.contains_key(*month));
    for month in gone.chain(changed) {
        tx.execute(
            "DELETE FROM remote_usage_entries WHERE device_id = ? AND month = ?",
            params![device.id, month],
        )?;
        tx.execute(
            "DELETE FROM sync_months WHERE device_id = ? AND month = ?",
            params![device.id, month],
        )?;
    }

    let names = COLUMNS
        .iter()
        .map(|column| column.name)
        .collect::<Vec<_>>()
        .join(", ");
    let mut insert = tx.prepare(&format!(
        "INSERT INTO remote_usage_entries (device_id, month, {names}) VALUES (?, ?{})",
        ", ?".repeat(COLUMNS.len())
    ))?;
    for month in changed {
        load(month, &mut |row| {
            let values = [Value::Text(device.id.clone()), Value::Text(month.clone())]
                .into_iter()
                .chain(row);
            insert.execute(rusqlite::params_from_iter(values))?;
            Ok(())
        })?;
        tx.execute(
            "INSERT INTO sync_months (device_id, month, sha256) VALUES (?, ?, ?)",
            params![device.id, month, current[month]],
        )?;
    }
    drop(insert);
    tx.commit()?;
    Ok(())
}
