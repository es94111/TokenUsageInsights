//! 報表需要的電腦清單與各台小計。

use super::{device, store};
use crate::db::UsageEntry;
use crate::pricing::Pricing;
use crate::reporting::{group_sessions, summarize_session_usage};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_local: bool,
    pub platform: String,
    /// 對方最後一次發布的時間；本機沒有這個值。
    pub published_at: Option<String>,
}

/// 某一台電腦在查詢期間內的用量。`device_id` 省略代表本機。
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct DeviceUsage {
    pub device_id: Option<String>,
    pub total_sessions: usize,
    pub total_tokens: u64,
    pub cost_usd: f64,
    /// `cost_usd` 之中只能推估的部分。
    pub estimated_cost_usd: f64,
    pub unpriced_tokens: u64,
}

/// 還沒有其他電腦的資料時回傳空清單，畫面維持單機的樣子。
pub fn list_devices(conn: &Connection) -> Result<Vec<DeviceInfo>, String> {
    let remote = store::list_devices(conn)?;
    if remote.is_empty() {
        return Ok(Vec::new());
    }
    let (id, name) = match device::load().ok().flatten() {
        Some(local) => (local.id, local.name),
        None => ("local".to_string(), crate::blob_export::computer_name()),
    };
    let local = DeviceInfo {
        id,
        name,
        is_local: true,
        platform: std::env::consts::OS.to_string(),
        published_at: None,
    };
    Ok(std::iter::once(local)
        .chain(remote.into_iter().map(|device| DeviceInfo {
            id: device.id,
            name: device.name,
            is_local: false,
            platform: device.platform,
            published_at: Some(device.published_at),
        }))
        .collect())
}

/// 依電腦彙總；沒有任何遠端列時回傳空清單，單機使用者不必多算一次。
pub(crate) fn usage_by_device<'a>(
    entries: impl Iterator<Item = (&'a UsageEntry, &'a str)> + Clone,
    pricing_rules: &Pricing,
) -> Vec<DeviceUsage> {
    let is_remote =
        |entry: &UsageEntry| super::remote_device_id(entry.source_dir_key.as_deref()).is_some();
    if !entries.clone().any(|(entry, _)| is_remote(entry)) {
        return Vec::new();
    }
    let mut devices: BTreeMap<Option<String>, DeviceUsage> = BTreeMap::new();
    for (identity, entries) in group_sessions(entries) {
        let id = super::remote_device_id(identity.source_dir_key.as_deref()).map(str::to_string);
        let usage =
            summarize_session_usage(pricing_rules, &identity.assistant_type, &entries).usage;
        let device = devices.entry(id.clone()).or_default();
        device.device_id = id;
        device.total_sessions += 1;
        device.total_tokens += usage.total_tokens;
        device.cost_usd += usage.cost_usd;
        device.estimated_cost_usd += usage.estimated_cost_usd;
        device.unpriced_tokens += usage.unpriced_tokens;
    }
    devices.into_values().collect()
}
