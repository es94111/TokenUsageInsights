//! `sync.json`：S3 的位置與選項。祕密只放在鑰匙圈。

use super::place::Place;
use crate::sync::folder::write_atomically;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const FILE: &str = "sync.json";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// 使用者填的寫法，沒有結尾的 `/`。
    #[serde(default)]
    pub prefix: String,
    /// 同步金鑰的公開代號，用來發現鑰匙圈裡的金鑰被換過。
    pub key_id: String,
    /// 要不要同步對話標題。
    #[serde(default = "yes")]
    pub titles: bool,
    /// 測試連線時的結果。
    #[serde(default)]
    pub conditional_writes: bool,
    #[serde(default)]
    pub paused: bool,
}

fn yes() -> bool {
    true
}

impl Config {
    pub fn place(&self) -> Result<Place, String> {
        Place::parse(&self.endpoint, &self.region, &self.bucket, &self.prefix)
            .map_err(|_| format!("{FILE} 的 S3 位置不正確，請在面板重新設定"))
    }

    /// 同步的是哪一個地方。改變時要重新開始。
    pub(crate) fn id(&self) -> String {
        let Self {
            endpoint,
            bucket,
            prefix,
            key_id,
            ..
        } = self;
        format!("{endpoint} {bucket} {prefix} {key_id}")
    }
}

/// 沒有設定過時回傳 `None`。
pub fn load(folder: &Path) -> Result<Option<Config>, String> {
    let path = folder.join(FILE);
    let content = match fs::read(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("無法讀取 {}: {error}", path.display())),
    };
    serde_json::from_slice(&content)
        .map(Some)
        .map_err(|error| format!("{} 格式錯誤: {error}", path.display()))
}

pub fn save(folder: &Path, config: &Config) -> Result<(), String> {
    let content = serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?;
    write_atomically(&folder.join(FILE), &content)
}

pub fn remove(folder: &Path) -> Result<(), String> {
    match fs::remove_file(folder.join(FILE)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("無法移除 {FILE}: {error}"))
        }
        _ => Ok(()),
    }
}
