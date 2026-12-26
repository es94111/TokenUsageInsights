//! 這台電腦的身分：隨機 ID 用來辨識，名稱只用來顯示。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const DEVICE_FILE: &str = "device.json";
const MAX_NAME_CHARS: usize = 60;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct LocalDevice {
    pub id: String,
    pub name: String,
}

fn device_file() -> PathBuf {
    crate::db::get_insights_dir().join(DEVICE_FILE)
}

/// 讀取既有身分；從未啟用同步時回傳 `None`，不會順手建立檔案。
pub(crate) fn load() -> Result<Option<LocalDevice>, String> {
    load_from(&device_file())
}

fn load_from(path: &Path) -> Result<Option<LocalDevice>, String> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("無法讀取 {}: {error}", path.display())),
    };
    // 檔案損壞時必須報錯。若改成重新產生 ID，同一台電腦的歷史會被當成兩台而重複計算。
    let device: LocalDevice = serde_json::from_str(&content)
        .map_err(|error| format!("{} 格式錯誤: {error}", path.display()))?;
    if super::canonical_device_id(&device.id).is_none() {
        return Err(format!("{} 的裝置 ID 格式錯誤", path.display()));
    }
    Ok(Some(device))
}

/// 讀取身分，第一次使用時建立。ID 存在資料庫之外，重建資料庫不會變成新電腦。
pub(crate) fn load_or_create() -> Result<LocalDevice, String> {
    if let Some(device) = load()? {
        return Ok(device);
    }
    let device = LocalDevice {
        id: Uuid::now_v7().hyphenated().to_string(),
        name: crate::blob_export::computer_name(),
    };
    save(&device)?;
    Ok(device)
}

pub(crate) fn rename(name: &str) -> Result<LocalDevice, String> {
    let name = clean_name(name).ok_or("電腦名稱不可空白")?;
    let mut device = load_or_create()?;
    device.name = name;
    save(&device)?;
    Ok(device)
}

fn save(device: &LocalDevice) -> Result<(), String> {
    let path = device_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("無法建立 {}: {error}", parent.display()))?;
    }
    let content = serde_json::to_vec_pretty(device).map_err(|error| error.to_string())?;
    super::folder::write_atomically(&path, &content)
}

/// 名稱會顯示在其他電腦上，去掉控制字元並限制長度。
pub(crate) fn clean_name(raw: &str) -> Option<String> {
    let name: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keep_chinese_and_drop_control_characters() {
        assert_eq!(
            clean_name("  實驗室 Windows\n").as_deref(),
            Some("實驗室 Windows")
        );
        assert_eq!(clean_name(" \t\n"), None);
        assert_eq!(clean_name(&"a".repeat(200)).unwrap().len(), MAX_NAME_CHARS);
    }

    #[test]
    fn a_damaged_identity_file_is_an_error_instead_of_a_new_device() {
        let dir = std::env::temp_dir().join(format!("tui-device-{}", Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(DEVICE_FILE);
        assert_eq!(load_from(&path), Ok(None));
        fs::write(&path, "{").unwrap();
        assert!(load_from(&path).is_err());
        fs::write(&path, r#"{"id":"../escape","name":"x"}"#).unwrap();
        assert!(load_from(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
