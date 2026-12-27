//! 面板自己的設定。和資料庫分開存放，壞掉時回到預設值。

use crate::{agents, chart::stacked::Metric, i18n::Lang};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    /// 語言代碼，省略代表跟隨電腦。
    pub language: Option<String>,
    pub collapsed: bool,
    pub agent: String,
    pub by_tokens: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // 原版不跟隨系統，第一次開啟就是深色。
            dark: true,
            language: None,
            collapsed: false,
            agent: agents::ALL.into(),
            by_tokens: false,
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
        fs::write(&path, r#"{"agent": "nobody", "unknown": 1}"#).unwrap();
        assert_eq!(store.load(), Settings::default());
        fs::write(&path, "{").unwrap();
        assert_eq!(store.load(), Settings::default());
        fs::remove_file(path).unwrap();
    }
}
