//! 多台電腦的使用量同步。
//!
//! 每台電腦只寫自己的快照檔，再讀取其他電腦的快照。其他電腦的資料放在獨立的
//! `remote_usage_entries`，本機收集器永遠碰不到，因此 `usage_entries` 的寫入、
//! 唯一索引與遷移都維持原樣。
//!
//! 讀出報表時，遠端列的 `source_dir_key` 會帶上 `device:<裝置 ID>` 前綴。既有的
//! Session 身分（後端 `SessionIdentity`、前端 `sessionIdentityKey`）本來就包含這個
//! 欄位，所以兩台電腦的同名 Session 會自然分開，不需要另外新增身分欄位。

pub mod auto;
pub(crate) mod cli;
pub mod cloud;
pub mod device;
pub(crate) mod folder;
pub(crate) mod merge;
pub mod report;
pub(crate) mod snapshot;
pub(crate) mod store;
#[cfg(test)]
mod tests_folder;

use uuid::Uuid;

const REMOTE_KEY_PREFIX: &str = "device:";
/// 遠大於任何真實的單筆數字。沒有上限時，一筆異常就會讓報表的總數溢位。
pub(crate) const MAX_COUNT: i64 = 1_000_000_000_000;

/// 報表要納入哪些電腦的資料。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum DeviceScope {
    /// 本機加上所有已同步的電腦；完全相同的列只算一次。
    #[default]
    All,
    /// 只看本機收集與手動匯入的資料，等同加入同步功能之前的行為。
    Local,
    /// 只看某一台其他電腦。
    Remote(String),
}

impl DeviceScope {
    /// 解析網址的 `device` 參數：省略或 `all` 代表全部，`local` 或本機 ID 代表本機。
    pub fn parse(raw: Option<&str>, local_id: Option<&str>) -> Result<Self, String> {
        let value = raw.map(str::trim).unwrap_or_default();
        if value.is_empty() || value == "all" {
            return Ok(Self::All);
        }
        if value == "local" {
            return Ok(Self::Local);
        }
        let id = canonical_device_id(value).ok_or("device 參數格式不正確。")?;
        if local_id == Some(id.as_str()) {
            return Ok(Self::Local);
        }
        Ok(Self::Remote(id))
    }
}

/// 只接受標準小寫、含連字號的 UUID，避免同一台電腦出現兩種寫法，也避免資料夾
/// 名稱夾帶路徑字元。
pub(crate) fn canonical_device_id(raw: &str) -> Option<String> {
    let canonical = Uuid::parse_str(raw).ok()?.hyphenated().to_string();
    (canonical == raw).then_some(canonical)
}

/// 從報表列的 `source_dir_key` 取出遠端裝置 ID；本機列回傳 `None`。
pub(crate) fn remote_device_id(source_dir_key: Option<&str>) -> Option<&str> {
    let rest = source_dir_key?.strip_prefix(REMOTE_KEY_PREFIX)?;
    Some(rest.split(':').next().unwrap_or(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "019b5a00-0000-7000-8000-000000000001";

    #[test]
    fn scope_parses_all_local_and_remote_devices() {
        assert_eq!(DeviceScope::parse(None, None), Ok(DeviceScope::All));
        assert_eq!(DeviceScope::parse(Some("all"), None), Ok(DeviceScope::All));
        assert_eq!(
            DeviceScope::parse(Some("local"), None),
            Ok(DeviceScope::Local)
        );
        assert_eq!(
            DeviceScope::parse(Some(ID), Some(ID)),
            Ok(DeviceScope::Local)
        );
        assert_eq!(
            DeviceScope::parse(Some(ID), None),
            Ok(DeviceScope::Remote(ID.to_string()))
        );
        assert!(DeviceScope::parse(Some("../x"), None).is_err());
        assert!(DeviceScope::parse(Some(&ID.replace('-', "")), None).is_err());
    }

    #[test]
    fn remote_keys_are_told_apart_from_local_directory_keys() {
        assert_eq!(remote_device_id(Some(&format!("device:{ID}"))), Some(ID));
        assert_eq!(
            remote_device_id(Some(&format!("device:{ID}:abc"))),
            Some(ID)
        );
        assert_eq!(remote_device_id(Some("2f686f6d65")), None);
        assert_eq!(remote_device_id(None), None);
    }
}
