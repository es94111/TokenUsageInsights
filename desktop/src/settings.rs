//! 面板自己的設定。和資料庫分開存放，壞掉時回到預設值。

use crate::{
    agents, calc::candles::INTERVALS, chart::stacked::Metric, i18n::Lang, panel::chat::Shown,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

/// 自動刷新的間隔，單位是秒。
pub const EVERY: [u32; 3] = [5, 10, 30];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    /// 語言代碼，省略代表跟隨電腦。
    pub language: Option<String>,
    /// 側欄是否收合；省略代表依視窗寬度決定。
    pub collapsed: Option<bool>,
    pub agent: String,
    pub by_tokens: bool,
    /// 開啟時先看月報，否則是日報。
    pub monthly: bool,
    /// 開啟時先看年報，優先於 `monthly`。
    pub yearly: bool,
    /// 開啟時先看本週的區間報表，優先於 `monthly` 與 `yearly`。
    pub range: bool,
    /// 日報的圖表是會話趨勢，否則是 K 線。
    pub trend: bool,
    /// 每根 K 棒幾分鐘。
    pub minutes: u32,
    pub live: bool,
    pub every: u32,
    /// 對話內容要顯示哪些記錄。
    pub chat: Shown,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // 原版不跟隨系統，第一次開啟就是深色。
            dark: true,
            language: None,
            collapsed: None,
            agent: agents::ALL.into(),
            by_tokens: false,
            monthly: false,
            yearly: false,
            range: false,
            trend: false,
            minutes: 60,
            live: false,
            every: 10,
            chat: Shown::default(),
        }
    }
}

impl Settings {
    pub fn lang(&self) -> Option<Lang> {
        self.language.as_deref().and_then(Lang::from_tag)
    }

    pub fn metric(&self) -> Metric {
        if self.by_tokens {
            Metric::Tokens
        } else {
            Metric::Cost
        }
    }
}

/// `None` 代表不存檔，供測試使用。
pub struct Store(pub Option<PathBuf>);

impl Store {
    pub fn load(&self) -> Settings {
        let text = self.0.as_ref().and_then(|path| fs::read(path).ok());
        let mut settings: Settings = text
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        if !agents::ids().any(|id| id == settings.agent) {
            settings.agent = agents::ALL.into();
        }
        let normal = Settings::default();
        if !INTERVALS.contains(&settings.minutes) {
            settings.minutes = normal.minutes;
        }
        if !EVERY.contains(&settings.every) {
            settings.every = normal.every;
        }
        settings
    }

    /// 存不了只影響下次開啟時的樣子，不打斷使用。
    pub fn save(&self, settings: &Settings) {
        let Some(path) = &self.0 else { return };
        let temporary = path.with_extension("json.tmp");
        let written = serde_json::to_vec_pretty(settings)
            .map_err(std::io::Error::other)
            .and_then(|text| fs::write(&temporary, text))
            .and_then(|()| fs::rename(&temporary, path));
        if let Err(error) = written {
            eprintln!("無法儲存面板設定: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart_and_bad_files_do_no_harm() {
        let path = std::env::temp_dir().join(format!("panel-{}.json", std::process::id()));
        let store = Store(Some(path.clone()));
        let settings = Settings {
            dark: false,
            language: Some("ja".into()),
            agent: "codex".into(),
            ..Settings::default()
        };
        store.save(&settings);
        assert_eq!(store.load(), settings);
        assert_eq!(store.load().lang(), Some(Lang::Ja));
        fs::write(
            &path,
            r#"{"agent": "nobody", "minutes": 7, "every": 0, "unknown": 1}"#,
        )
        .unwrap();
        assert_eq!(store.load(), Settings::default());
        fs::write(&path, "{").unwrap();
        assert_eq!(store.load(), Settings::default());
        fs::remove_file(path).unwrap();
    }
}
