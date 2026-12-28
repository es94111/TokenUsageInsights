//! 讀取 `config.yaml` 的 `pricing.models` 自訂價格。

use crate::prices::{matcher::PriceIndex, Tokens, Unpriced, Usage};
use serde::Serialize;
use serde_yaml_ng::{Mapping, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// 美元／每百萬 token。
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct OwnRates {
    pub input: f64,
    pub cache_input: f64,
    pub output: f64,
    #[serde(skip)]
    pub(crate) claude: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnPrice {
    Fixed(OwnRates),
    /// 官方價格檔的模型，仍要依用量時間查價。
    SameAs(String),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OwnModel {
    pub name: String,
    pub price: OwnPrice,
}

#[derive(Debug, Default, Serialize)]
pub struct OwnPrices {
    pub models: Vec<OwnModel>,
    pub warnings: Vec<String>,
    pub config_path: Option<PathBuf>,
}

/// 任何錯誤都只回報警告，其餘有效的項目照常生效。
pub fn load(official: &PriceIndex) -> OwnPrices {
    match crate::config::read_config_file() {
        Ok(Some((path, content))) => parse(&content, &path, official),
        Ok(None) => OwnPrices::default(),
        Err(error) => OwnPrices {
            warnings: vec![error],
            ..OwnPrices::default()
        },
    }
}

/// 忽略大小寫與符號。
pub(crate) fn normalize(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub(crate) fn parse(content: &str, path: &Path, official: &PriceIndex) -> OwnPrices {
    let mut own = OwnPrices {
        config_path: Some(path.to_path_buf()),
        ..OwnPrices::default()
    };
    let file = path.display();
    let models = match models_section(content) {
        Ok(models) => models,
        Err(problem) => {
            own.warnings.push(format!("{file} {problem}"));
            return own;
        }
    };

    let mut fixed: HashMap<String, OwnRates> = HashMap::new();
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    for (key, value) in models {
        let name = key.as_str().unwrap_or_default().trim().to_string();
        let id = normalize(&name);
        let problem = if id.is_empty() {
            Some("不是有效的模型名稱".to_string())
        } else if fixed.contains_key(&id) || aliases.contains_key(&id) {
            Some("與先前的名稱重複（比對時忽略大小寫與符號）".to_string())
        } else if let Value::String(target) = &value {
            aliases.insert(id, target.trim().to_string());
            None
        } else {
            parse_rates(&name, &value)
                .map(|rates| fixed.insert(id, rates))
                .err()
        };
        match problem {
            Some(problem) => own
                .warnings
                .push(format!("{file} 的 pricing.models.{name} 已忽略：{problem}")),
            None => names.push(name),
        }
    }

    for name in names {
        match resolve(&name, &fixed, &aliases, official) {
            Ok(price) => own.models.push(OwnModel { name, price }),
            Err(problem) => own
                .warnings
                .push(format!("{file} 的 pricing.models.{name} 已忽略：{problem}")),
        }
    }
    own
}

fn models_section(content: &str) -> Result<Mapping, String> {
    let document: Value = serde_yaml_ng::from_str(content)
        .map_err(|error| format!("設定格式錯誤，pricing 自訂價格未載入：{error}"))?;
    let section = |parent: &Value, key: &str| parent.get(key).cloned().unwrap_or(Value::Null);
    let pricing = match section(&document, "pricing") {
        Value::Null => return Ok(Mapping::new()),
        Value::Mapping(pricing) => pricing,
        _ => return Err("的 pricing 必須是對照表：`pricing: { models: { ... } }`".to_string()),
    };
    // 打錯鍵名時若不提示，使用者只會看到模型仍然未計價。
    if let Some(unknown) = pricing.keys().find(|key| key.as_str() != Some("models")) {
        let unknown = unknown.as_str().unwrap_or("?");
        return Err(format!("的 pricing 只支援 models 鍵，不支援 {unknown}"));
    }
    match section(&Value::Mapping(pricing), "models") {
        Value::Null => Ok(Mapping::new()),
        Value::Mapping(models) => Ok(models),
        _ => Err("的 pricing.models 必須是「模型名稱: 價格」對照表".to_string()),
    }
}

fn resolve(
    name: &str,
    fixed: &HashMap<String, OwnRates>,
    aliases: &HashMap<String, String>,
    official: &PriceIndex,
) -> Result<OwnPrice, String> {
    let mut current = name;
    let mut visited = HashSet::new();
    loop {
        let id = normalize(current);
        if let Some(rates) = fixed.get(&id) {
            return Ok(OwnPrice::Fixed(*rates));
        }
        let Some(target) = aliases.get(&id) else {
            break;
        };
        if !visited.insert(id) {
            return Err("別名互相指向或指回自己".to_string());
        }
        current = target;
    }
    let known = official.price(&Usage {
        agent: "",
        model: current,
        at: chrono::Utc::now(),
        tokens: Tokens::default(),
        merged: false,
    });
    match known {
        Err(Unpriced::UnknownModel | Unpriced::NoModelName) => Err(format!(
            "官方價格檔沒有「{current}」。請寫完整的模型名稱，例如 gpt-5.5 或 github-copilot/mai-code-2"
        )),
        _ => Ok(OwnPrice::SameAs(current.to_string())),
    }
}

impl OwnPrices {
    /// 啟動訊息；沒有自訂價格時不顯示。
    pub fn summary(&self) -> Option<String> {
        if self.models.is_empty() {
            return None;
        }
        let path = self.config_path.as_deref().unwrap_or(Path::new(""));
        let mut lines = vec![format!(
            "💰 已載入自訂模型價格：{} 筆，設定檔：{}",
            self.models.len(),
            path.display()
        )];
        lines.extend(self.models.iter().map(|model| match &model.price {
            OwnPrice::SameAs(target) => format!("   • {}：等同「{target}」", model.name),
            OwnPrice::Fixed(rates) => format!(
                "   • {}：輸入 ${}／快取輸入 ${}／輸出 ${}（每 1M tokens）",
                model.name, rates.input, rates.cache_input, rates.output
            ),
        }));
        Some(lines.join("\n"))
    }
}

fn parse_rates(name: &str, value: &Value) -> Result<OwnRates, String> {
    let Value::Mapping(map) = value else {
        return Err("值必須是模型名稱（別名）或含 input／output 的價格對照表".to_string());
    };
    Ok(OwnRates {
        input: price_field(map, "input")?,
        cache_input: match map.get("cache_input") {
            None | Some(Value::Null) => 0.0,
            Some(value) => price_value(value, "cache_input")?,
        },
        output: price_field(map, "output")?,
        claude: name.to_ascii_lowercase().contains("claude"),
    })
}

fn price_field(map: &Mapping, key: &str) -> Result<f64, String> {
    match map.get(key) {
        Some(value) if !value.is_null() => price_value(value, key),
        _ => Err(format!("缺少 {key} 單價（每 1M tokens 的美金金額）")),
    }
}

fn price_value(value: &Value, key: &str) -> Result<f64, String> {
    let Some(number) = value.as_f64() else {
        return Err(format!("{key} 必須是數字"));
    };
    if !number.is_finite() {
        return Err(format!("{key} 必須是有限數字"));
    }
    if number < 0.0 {
        return Err(format!("{key} 不可為負數"));
    }
    Ok(number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prices::PriceBook;

    fn own(yaml: &str) -> OwnPrices {
        let official = PriceIndex::new(PriceBook::bundled());
        parse(yaml, Path::new("/tmp/config.yaml"), &official)
    }

    #[test]
    fn missing_sections_stay_silent() {
        for yaml in [
            "",
            "auto_update: false\n",
            "pricing:\n",
            "pricing:\n  models:\n",
        ] {
            let own = own(yaml);
            assert!(own.warnings.is_empty(), "{yaml}: {:?}", own.warnings);
            assert!(own.summary().is_none());
        }
    }

    #[test]
    fn invalid_sections_are_explained() {
        for (yaml, expected) in [
            ("pricing: 5\n", "必須是對照表"),
            ("pricing:\n  model: {}\n", "只支援 models 鍵，不支援 model"),
            ("pricing:\n  models: [codex]\n", "pricing.models"),
            ("pricing: [\n", "設定格式錯誤"),
        ] {
            let warnings = own(yaml).warnings;
            assert_eq!(warnings.len(), 1, "{yaml}: {warnings:?}");
            assert!(warnings[0].contains(expected), "{warnings:?}");
        }
    }

    #[test]
    fn invalid_entries_are_explained_and_the_rest_still_apply() {
        for (entry, expected) in [
            ("{input: 1}", "缺少 output"),
            ("{input: -1, output: 2}", "不可為負數"),
            ("{input: abc, output: 2}", "必須是數字"),
            ("[1, 2]", "值必須是模型名稱"),
            ("totally-unknown", "官方價格檔沒有「totally-unknown」"),
            // 只寫一部分名稱時不可以猜測是哪個版本。
            ("opus", "官方價格檔沒有「opus」"),
            ("bad", "別名互相指向"),
        ] {
            let own = own(&format!(
                "pricing:\n  models:\n    good: {{input: 1, output: 2}}\n    bad: {entry}\n"
            ));
            assert_eq!(own.models.len(), 1, "{entry}");
            assert_eq!(own.warnings.len(), 1, "{entry}: {:?}", own.warnings);
            assert!(own.warnings[0].contains("pricing.models.bad"));
            assert!(own.warnings[0].contains(expected), "{:?}", own.warnings);
        }
        let duplicate = own("pricing:\n  models:\n    Team Dev: gpt-5.5\n    team-dev: gpt-5.5\n");
        assert_eq!((duplicate.models.len(), duplicate.warnings.len()), (1, 1));
    }

    #[test]
    fn aliases_follow_chains_to_official_or_own_prices() {
        let own = own("pricing:\n  models:\n    a: b\n    b: 'GPT-5.5'\n    c: local\n    local: {input: 0.2, output: 0.8}\n    d: github-copilot/mai-code-2\n");
        assert!(own.warnings.is_empty(), "{:?}", own.warnings);
        let price = |name: &str| {
            let model = own.models.iter().find(|model| model.name == name);
            model.unwrap().price.clone()
        };
        assert_eq!(price("a"), OwnPrice::SameAs("GPT-5.5".to_string()));
        assert_eq!(price("a"), price("b"));
        assert_eq!(price("c"), price("local"));
        assert!(matches!(price("d"), OwnPrice::SameAs(_)));

        let summary = own.summary().unwrap();
        assert!(summary.contains("5 筆，設定檔：/tmp/config.yaml"));
        assert!(summary.contains("a：等同「GPT-5.5」"));
        assert!(summary.contains("local：輸入 $0.2／快取輸入 $0／輸出 $0.8"));
    }
}
