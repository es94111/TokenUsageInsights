//! 透過 S3 相容的儲存空間和其他電腦交換用量。
//!
//! ```text
//! 資料庫 ─▶ 快照（近兩個月每天一份，其餘每月一份）─▶ gzip ─▶ 加密 ─▶ S3
//! sync.json：位置與選項，不含祕密        鑰匙圈：存取金鑰與同步金鑰
//! ```
//!
//! 內容在離開這台電腦之前就加密，儲存商只看得到檔案數量、大小與時間。

mod check;
pub mod config;
pub(crate) mod engine;
pub mod place;
pub(crate) mod s3;
mod seal;
pub mod secrets;
pub mod session;
#[cfg(test)]
mod tests;

pub use check::{Report, Step};
pub use engine::{Force, Lost, PublishError, PullReport, Status, Wait};
pub use seal::{KeyProblem, SyncKey};

use serde::{Deserialize, Serialize};
use std::fmt;

/// 物件的版本：S3 的 ETag。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Tag(pub String);

#[derive(Clone, Debug)]
pub(crate) struct Meta {
    pub key: String,
    pub tag: Tag,
    pub size: u64,
}

#[derive(Debug)]
pub(crate) enum Got {
    Body(Vec<u8>, Tag),
    Unchanged,
    Missing,
}

#[derive(Clone, Debug)]
pub(crate) enum When {
    Always,
    Absent,
    Matches(Tag),
}

/// 請求失敗的原因。畫面依它選擇說明文字。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Kind {
    Offline,
    Tls,
    BadCredentials,
    Denied,
    NoBucket,
    WrongRegion,
    Clock,
    Conflict,
    Throttled,
    Server,
    TooLarge,
    /// 回應不是 S3 的格式，多半是端點填錯。
    NotS3,
    /// 寫進去和讀出來的內容不同，或刪除後還在。
    Inconsistent,
    Other,
}

/// 只放種類與代碼。S3 的錯誤內容會重複存取金鑰與待簽字串，網址裡有簽章，都不可以留下。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Error {
    pub kind: Kind,
    pub status: Option<u16>,
    pub code: Option<String>,
    pub request_id: Option<String>,
}

impl Error {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            status: None,
            code: None,
            request_id: None,
        }
    }

    pub(crate) fn is_temporary(&self) -> bool {
        matches!(self.kind, Kind::Offline | Kind::Throttled | Kind::Server)
    }

    /// 給人回報問題用的代碼，例如 `HTTP 403 AccessDenied, request 1A2B`。
    pub fn codes(&self) -> Option<String> {
        let mut text = format!("HTTP {}", self.status?);
        if let Some(code) = &self.code {
            text.push_str(&format!(" {code}"));
        }
        if let Some(id) = &self.request_id {
            text.push_str(&format!(", request {id}"));
        }
        Some(text)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.kind {
            Kind::Offline => "連不到 S3，請檢查網路與端點",
            Kind::Tls => "S3 伺服器的憑證不受信任",
            Kind::BadCredentials => "S3 的存取金鑰或秘密金鑰不正確",
            Kind::Denied => "S3 的權限不足",
            Kind::NoBucket => "找不到 S3 的 bucket",
            Kind::WrongRegion => "S3 的區域或端點不正確",
            Kind::Clock => "這台電腦的時間和 S3 伺服器差太多",
            Kind::Conflict => "S3 上的檔案剛被其他程式改過",
            Kind::Throttled => "S3 要求暫停一下再試",
            Kind::Server => "S3 伺服器暫時有問題",
            Kind::TooLarge => "S3 上的檔案超過大小上限",
            Kind::NotS3 => "這個端點的回應不是 S3 的格式",
            Kind::Inconsistent => "S3 存下來的內容和送出的不同",
            Kind::Other => "S3 拒絕了這個請求",
        })?;
        match self.codes() {
            Some(codes) => write!(f, "（{codes}）"),
            None => Ok(()),
        }
    }
}

/// 同步需要的四個動作。刻意不用非同步：呼叫的是同步專用的執行緒，也握著 SQLite 連線。
pub(crate) trait Store {
    /// 名稱以 `prefix` 開頭的所有物件。
    fn list(&self, prefix: &str) -> Result<Vec<Meta>, Error>;
    /// 最多讀 `max` 個位元組，更大的物件是 `TooLarge`。
    fn get(&self, key: &str, max: u64, known: Option<&Tag>) -> Result<Got, Error>;
    /// 讀的人只會看到舊的或新的整份內容。條件不符是 `Conflict`。
    fn put(&self, key: &str, body: &[u8], when: &When) -> Result<Tag, Error>;
    /// 刪除不存在的物件也算成功。
    fn delete(&self, key: &str) -> Result<(), Error>;
}
