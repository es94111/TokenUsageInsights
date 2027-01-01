//! 把記錄中的模型名稱對應到價格檔的鍵。
//!
//! 接受完整名稱、登記的別名與可唯一對應的 GPT 短名稱。可以移除的字尾是固定清單，而且每移除一個就重新
//! 比對，所以 `gpt-5.1-codex-max` 這類名稱不會被拆壞。

use super::{Charge, Doubt, Mode, PriceBook, Unpriced, Usage};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// 不影響價格的推理強度。較長的必須在前，否則 `extra-high` 會只移除 `high`。
pub(crate) const EFFORTS: &[&str] = &[
    "extra-high",
    "extra-low",
    "xhigh",
    "minimal",
    "medium",
    "high",
    "low",
    "none",
    "extra",
];

/// 記錄中的供應商前綴與價格檔的平台名稱。
const PLATFORMS: &[(&str, &str)] = &[
    ("anthropic", "anthropic"),
    ("openai", "openai"),
    ("openai-codex", "openai"),
    ("google", "google"),
    ("gemini", "google"),
    ("xai", "xai"),
    ("x-ai", "xai"),
    ("github-copilot", "github-copilot"),
    ("moonshotai", "moonshotai"),
    ("zai", "zai"),
    ("z-ai", "zai"),
    ("minimax", "minimax"),
    ("deepseek", "deepseek"),
    ("meta", "meta"),
    ("xiaomi", "xiaomi"),
    ("alibaba", "alibaba"),
    ("qwen", "alibaba"),
    ("mistral", "mistral"),
    ("mistralai", "mistral"),
    ("ollama", "ollama-cloud"),
    ("ollama-cloud", "ollama-cloud"),
];

/// 模型名稱開頭與原廠。
const VENDORS: &[(&str, &str)] = &[
    ("claude-", "anthropic"),
    ("gpt-", "openai"),
    ("codex-", "openai"),
    ("o1", "openai"),
    ("o3", "openai"),
    ("o4", "openai"),
    ("gemini-", "google"),
    ("grok-", "xai"),
    ("kimi-", "moonshotai"),
    ("glm-", "zai"),
    ("minimax-", "minimax"),
    ("deepseek-", "deepseek"),
    ("muse-", "meta"),
    ("mimo-", "xiaomi"),
    ("qwen", "alibaba"),
    ("mistral-", "mistral"),
    ("ministral-", "mistral"),
    ("devstral-", "mistral"),
];

fn vendor(name: &str) -> Option<&'static str> {
    VENDORS
        .iter()
        .find(|(prefix, _)| name.starts_with(prefix))
        .map(|(_, platform)| *platform)
}

/// `5-6-sol` 等短名稱有明確的版本與型號，例如 `gpt-5.6-sol`。
fn is_gpt_shorthand(name: &str) -> bool {
    name.split_once('-').is_some_and(|(version, variant)| {
        !version.is_empty()
            && version.bytes().all(|byte| byte.is_ascii_digit())
            && variant.bytes().any(|byte| byte.is_ascii_lowercase())
    })
}

/// 工具本身就有提供這個廠牌的模型，不需要使用者另外接其他平台。
fn offers(agent: &str, platform: &str) -> bool {
    match agent {
        "codex" => platform == "openai",
        "claude" => platform == "anthropic",
        "antigravity" => ["google", "anthropic", "openai"].contains(&platform),
        "grok" => platform == "xai",
        "muse" => platform == "meta",
        "mcode" => platform == "minimax",
        _ => false,
    }
}

fn price_candidates<'a>(
    platform: Option<&'a str>,
    agent: &str,
    name: &'a str,
) -> Vec<(&'a str, &'a str, Option<Doubt>)> {
    let mut candidates: Vec<(&str, &str, Option<Doubt>)> = Vec::new();
    match (platform, agent) {
        (Some(platform), _) => candidates.push((platform, name, None)),
        (None, "copilot") => {
            candidates.push(("github-copilot", name, None));
            // 不在 Copilot 清單的模型來自使用者自訂的供應商，記錄沒有寫明是哪一家。
            candidates.push(("ollama-cloud", name, Some(Doubt::Platform)));
            candidates.extend(vendor(name).map(|v| (v, name, Some(Doubt::Platform))));
        }
        (None, "cursor") => {
            let plain = name.strip_prefix("cursor-").unwrap_or(name);
            candidates.push(("cursor", name, None));
            candidates.extend(vendor(plain).map(|v| (v, plain, None)));
        }
        // 用了工具沒有提供的模型，代表接了其他平台，記錄沒有寫明是哪一家。
        (None, _) => candidates.extend(vendor(name).map(|platform| {
            let doubt = (!offers(agent, platform)).then_some(Doubt::Platform);
            (platform, name, doubt)
        })),
    }
    candidates
}

/// 小寫，並把空格、`.`、`_`、`:` 統一成 `-`。數字不會黏在一起，因此 `gpt-62` 不等於
/// `gpt-6.2`。其他字元原樣保留，讓不認識的名稱無法比對成功。
fn canonical(name: &str) -> String {
    let mut result = String::with_capacity(name.len());
    for c in name.trim().chars() {
        if matches!(c, '-' | '_' | '.' | ' ' | ':' | '@') {
            if !result.is_empty() && !result.ends_with('-') {
                result.push('-');
            }
        } else {
            result.push(c.to_ascii_lowercase());
        }
    }
    result.truncate(result.trim_end_matches('-').len());
    result
}

/// Cursor 的 `claude-4-5-sonnet` 等同官方的 `claude-sonnet-4-5`。
fn claude_word_order(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.strip_prefix("claude-")?.split('-').collect();
    let version = parts
        .iter()
        .take_while(|part| part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit()))
        .count();
    let family = parts.get(version).filter(|_| version > 0)?;
    if !["opus", "sonnet", "haiku", "fable"].contains(family) {
        return None;
    }
    let mut words = vec!["claude", family];
    words.extend(&parts[..version]);
    words.extend(&parts[version + 1..]);
    Some(words.join("-"))
}

/// 移除 `-20260929` 或 `-2026-09-29`。
fn without_date(name: &str) -> Option<&str> {
    let digits =
        |part: &str, len: usize| part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
    let (head, last) = name.rsplit_once('-')?;
    if digits(last, 8) && last.starts_with("20") {
        return Some(head);
    }
    let (head, month) = head.rsplit_once('-')?;
    let (head, year) = head.rsplit_once('-')?;
    (digits(last, 2) && digits(month, 2) && digits(year, 4) && year.starts_with("20"))
        .then_some(head)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Match {
    key: String,
    mode: Mode,
    doubts: Vec<Doubt>,
}

pub struct PriceIndex {
    book: PriceBook,
    /// `平台/標準化名稱` 對應到鍵。兩個模型標準化後同名但不同價時為 `None`。
    names: HashMap<String, Option<String>>,
    /// 只在同一付費平台有唯一的完整 GPT 名稱時接受短名稱。
    gpt_shorthands: HashMap<String, Option<String>>,
    aliases: HashMap<String, String>,
    /// 一份報表有數十萬列，但名稱只有數十種。
    found: Mutex<HashMap<(String, String), Result<Match, Unpriced>>>,
}

impl PriceIndex {
    pub fn new(book: PriceBook) -> Self {
        let mut names: HashMap<String, Option<String>> = HashMap::new();
        let mut gpt_shorthands = HashMap::new();
        for (key, prices) in &book.models {
            let Some((platform, model)) = key.split_once('/') else {
                continue;
            };
            let name = canonical(model);
            names
                .entry(format!("{platform}/{name}"))
                .and_modify(|known| {
                    if known.as_ref().is_some_and(|k| book.models[k] != *prices) {
                        *known = None;
                    }
                })
                .or_insert_with(|| Some(key.clone()));
            if let Some(short) = name.strip_prefix("gpt-").filter(|name| {
                matches!(platform, "openai" | "github-copilot") && is_gpt_shorthand(name)
            }) {
                gpt_shorthands
                    .entry(format!("{platform}/{short}"))
                    .and_modify(|known| *known = None)
                    .or_insert_with(|| Some(key.clone()));
            }
        }
        let aliases = book
            .aliases
            .iter()
            .map(|(alias, key)| (canonical(alias), key.clone()))
            .collect();
        Self {
            book,
            names,
            gpt_shorthands,
            aliases,
            found: Mutex::default(),
        }
    }

    pub fn book(&self) -> &PriceBook {
        &self.book
    }

    pub fn price(&self, usage: &Usage) -> Result<Charge, Unpriced> {
        let found = self
            .found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry((usage.agent.to_string(), usage.model.to_string()))
            .or_insert_with(|| self.find(usage.agent, usage.model))
            .clone()?;
        let prices = self
            .book
            .models
            .get(&found.key)
            .ok_or(Unpriced::UnknownModel)?;
        let mut doubts = found.doubts;
        let pico_usd = prices.charge(&found.key, found.mode, usage, &mut doubts)?;
        doubts.sort_unstable();
        doubts.dedup();
        Ok(Charge {
            key: found.key,
            pico_usd,
            doubts,
        })
    }

    fn lookup(&self, platform: &str, name: &str) -> Option<&String> {
        let listed = self.names.get(&format!("{platform}/{name}"));
        listed.and_then(Option::as_ref).or_else(|| {
            self.aliases.get(name).filter(|key| {
                key.strip_prefix(platform)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        })
    }

    fn on_platform(&self, platform: &str, name: &str) -> Option<Match> {
        let mut found = Match {
            key: String::new(),
            mode: Mode::Standard,
            doubts: Vec::new(),
        };
        if let Some(key) = self.lookup(platform, name) {
            found.key = key.clone();
            return Some(found);
        }
        let claude = name.starts_with("claude-");
        let mut rest = claude_word_order(name).unwrap_or_else(|| name.to_string());
        loop {
            if let Some(key) = self.lookup(platform, &rest) {
                found.key = key.clone();
                return Some(found);
            }
            let suffix = |word: &str| {
                rest.strip_suffix(word)
                    .and_then(|head| head.strip_suffix('-'))
            };
            // `max` 與 `thinking` 在其他廠牌是模型名稱的一部分。
            let shorter = if let Some(head) = EFFORTS.iter().find_map(|word| suffix(word)) {
                head
            } else if let Some(head) = ["max", "thinking", "1m"]
                .iter()
                .find_map(|word| suffix(word))
                .filter(|_| claude)
            {
                head
            } else if let Some(head) = suffix("fast").filter(|_| found.mode == Mode::Standard) {
                found.mode = Mode::Fast;
                head
            } else {
                let head = without_date(&rest)?;
                // Anthropic 沒有日期的名稱就是同一個模型；其他廠牌的舊版本可能不同價。
                if !claude {
                    found.doubts.push(Doubt::DatedVersion);
                }
                head
            };
            rest = shorter.to_string();
        }
    }

    fn find(&self, agent: &str, model: &str) -> Result<Match, Unpriced> {
        // 本程式顯示用的裝飾：` · high`、`[1m]`、` (High)`。
        let label = model.split(" · ").next().unwrap_or(model).trim();
        if label.is_empty() {
            return Err(Unpriced::NoModelName);
        }
        let mut label = label.to_ascii_lowercase();
        if let Some(head) = label.strip_suffix("[1m]") {
            label = head.to_string();
        }
        if label.starts_with("orchestrator") {
            label = label.replace(['(', ')'], "");
        } else if let Some((head, tag)) = label
            .strip_suffix(')')
            .and_then(|head| head.rsplit_once('('))
        {
            let tag = canonical(tag);
            if !EFFORTS.contains(&tag.as_str()) && tag != "thinking" && tag != "max" {
                return Err(Unpriced::UnknownModel);
            }
            label = head.to_string();
        }

        // 供應商前綴決定付費平台，不認識就不計價。
        let mut platform = None;
        if let Some((prefix, rest)) = label.split_once('/') {
            let prefix = canonical(prefix);
            let known = PLATFORMS.iter().find(|(name, _)| *name == prefix);
            platform = Some(known.ok_or(Unpriced::UnknownModel)?.1);
            label = rest.to_string();
        }
        if let Some(head) = label.strip_suffix(":cloud") {
            platform = Some("ollama-cloud");
            label = head.to_string();
        }

        let name = canonical(&label);
        for (platform, name, doubt) in price_candidates(platform, agent, &name) {
            if let Some(mut found) = self.on_platform(platform, name) {
                found.doubts.extend(doubt);
                return Ok(found);
            }
        }
        // 與平台無關的別名，例如 `Orchestrator (Carbon)`。
        if let Some(key) = self.aliases.get(&name).filter(|_| platform.is_none()) {
            return Ok(Match {
                key: key.clone(),
                mode: Mode::Standard,
                doubts: Vec::new(),
            });
        }
        if is_gpt_shorthand(&name) {
            let full = format!("gpt-{name}");
            for (provider, _, doubt) in price_candidates(platform, agent, &full) {
                if let Some(key) = self.gpt_shorthands.get(&format!("{provider}/{name}")) {
                    return Ok(Match {
                        key: key.clone().ok_or(Unpriced::UnknownModel)?,
                        mode: Mode::Standard,
                        doubts: doubt.into_iter().collect(),
                    });
                }
            }
        }
        Err(Unpriced::UnknownModel)
    }
}
