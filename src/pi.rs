//! Shared parser for the Pi Coding Agent (<https://pi.dev/>) local session
//! files, and for its open-source fork OMP (<https://omp.sh/>), which persists
//! sessions using the exact same tree-structured JSONL format under
//! `<dir>/agent/sessions/`.
//!
//! File layout: `<dir>/agent/sessions/--<cwd>--/<timestamp>_<uuid>.jsonl`.
//! Format reference:
//! <https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/session-format.md>
use crate::db::{CostStats, TokenStats, UsageEntry};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub(crate) const SOURCE_KIND: &str = "pi-session";

/// Recursively collects every `*.jsonl` session file under
/// `<dir>/agent/sessions/`.
pub(crate) fn find_session_files(dir: &Path) -> Vec<PathBuf> {
    fn visit(directory: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                visit(&path, files);
            } else if file_type.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
            {
                files.push(path);
            }
        }
    }

    let mut files = Vec::new();
    let sessions_dir = dir.join("agent").join("sessions");
    if sessions_dir.is_dir() {
        visit(&sessions_dir, &mut files);
    }
    files.sort();
    files
}

fn value_as_u64(value: Option<&Value>) -> Option<u64> {
    value.and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
    })
}

fn parse_token_stats(usage: &Value) -> Option<TokenStats> {
    let input = value_as_u64(usage.get("input")).unwrap_or(0);
    let output = value_as_u64(usage.get("output")).unwrap_or(0);
    let cache_read = value_as_u64(usage.get("cacheRead"));
    let cache_write = value_as_u64(usage.get("cacheWrite"));
    // 保存 1 小時的寫入比較貴，只有 Anthropic 會分開列出。
    let cache_write_1h = value_as_u64(usage.get("cacheWrite1h"));
    let reasoning = value_as_u64(usage.get("reasoning"));
    let total = value_as_u64(usage.get("totalTokens")).unwrap_or_else(|| {
        input
            .saturating_add(output)
            .saturating_add(cache_read.unwrap_or(0))
            .saturating_add(cache_write.unwrap_or(0))
    });

    if input == 0 && output == 0 && cache_read.unwrap_or(0) == 0 && total == 0 {
        return None;
    }

    Some(TokenStats {
        input,
        output,
        cache_read: cache_read.filter(|value| *value > 0),
        cache_write: cache_write.filter(|value| *value > 0),
        cache_write_5m: cache_write_1h.map(|long| cache_write.unwrap_or(0).saturating_sub(long)),
        cache_write_1h,
        reasoning: reasoning.filter(|value| *value > 0),
        total,
    })
}

pub(crate) fn parse_reported_cost(usage: &Value) -> Option<f64> {
    usage
        .get("cost")
        .and_then(|cost| cost.get("total"))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
}

/// 這一行花費的用量，以及它屬於哪個模型。
pub(crate) struct Spent<'a> {
    pub usage: Option<&'a Value>,
    pub model: Model<'a>,
}

pub(crate) enum Model<'a> {
    Named(Option<&'a str>),
    /// 摘要由對話當時的模型產生。
    Current,
    /// 工具或外掛自行呼叫的模型，記錄沒有寫明。
    Unknown,
}

/// 回覆以外，壓縮摘要、分支摘要、快取保溫與工具也會另外花費用量。
///
/// 每一個回傳值占用一個回合編號；用量與對話內容都用這個規則編號，兩邊才會對得起來。
pub(crate) fn spent(entry: &Value) -> Option<Spent<'_>> {
    let usage = entry.get("usage").filter(|usage| usage.is_object());
    match entry.get("type").and_then(Value::as_str)? {
        "message" => {
            let message = entry.get("message")?;
            let usage = message.get("usage").filter(|usage| usage.is_object());
            match message.get("role").and_then(Value::as_str)? {
                "assistant" => Some(Spent {
                    usage,
                    model: Model::Named(message.get("model").and_then(Value::as_str)),
                }),
                "toolResult" => usage.map(|usage| Spent {
                    usage: Some(usage),
                    model: Model::Unknown,
                }),
                _ => None,
            }
        }
        "usage" => usage.map(|usage| Spent {
            usage: Some(usage),
            model: Model::Named(entry.get("model").and_then(Value::as_str)),
        }),
        "compaction" | "branch_summary" => usage.map(|usage| Spent {
            usage: Some(usage),
            model: match entry.get("fromHook").and_then(Value::as_bool) {
                Some(true) => Model::Unknown,
                _ => Model::Current,
            },
        }),
        _ => None,
    }
}

struct SessionHeaderInfo {
    session_id: String,
    cwd: Option<String>,
}

fn read_session_header(path: &Path) -> SessionHeaderInfo {
    let fallback_id = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown")
        .to_string();

    let Ok(file) = File::open(path) else {
        return SessionHeaderInfo {
            session_id: fallback_id,
            cwd: None,
        };
    };
    let reader = BufReader::new(file);
    // The `session` header entry is usually the first line, but OMP (and
    // potentially future Pi versions) may prepend metadata lines such as
    // `{"type":"title",...}` before it, so scan a handful of leading lines
    // rather than assuming line 1 is always the header.
    for line in reader.lines().take(10) {
        let Ok(line) = line else {
            continue;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(header) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if header.get("type").and_then(Value::as_str) == Some("session") {
            let session_id = header
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or(fallback_id);
            let cwd = header
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_string);
            return SessionHeaderInfo { session_id, cwd };
        }
    }

    SessionHeaderInfo {
        session_id: fallback_id,
        cwd: None,
    }
}

/// `/fork` 與 `/clone` 會把原本對話的紀錄照抄到新的檔案。
pub(crate) struct Fork {
    /// 原本對話的檔案。
    pub parent: String,
    /// 分出來的時間；更早的紀錄都是抄來的。
    pub at: DateTime<Utc>,
}

pub(crate) fn fork_of(path: &Path) -> Option<Fork> {
    let lines = BufReader::new(File::open(path).ok()?).lines().take(10);
    let header = lines
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .find(|entry| entry["type"] == "session")?;
    Some(Fork {
        parent: header["parentSession"].as_str()?.to_string(),
        at: header["timestamp"].as_str()?.parse().ok()?,
    })
}

impl Fork {
    pub fn copied(&self, entry: &UsageEntry) -> bool {
        (entry.timestamp.parse::<DateTime<Utc>>()).is_ok_and(|time| time <= self.at)
    }
}

/// Parses one Pi/OMP session JSONL file into per-turn [`UsageEntry`] rows.
/// Every record accepted by [`spent`] is a complete, self-contained turn
/// (Pi/OMP already report token counts and cost per call, unlike providers
/// that require delta accumulation across streaming chunks).
pub(crate) fn parse_session_usage_file(
    path: &Path,
    source_kind: &str,
) -> Result<Vec<UsageEntry>, String> {
    let file =
        File::open(path).map_err(|error| format!("無法開啟 session 檔案 {:?}: {error}", path))?;
    let reader = BufReader::new(file);
    let header = read_session_header(path);
    let transcript_path = path.to_string_lossy().into_owned();
    let mut entries = Vec::new();
    let mut turn_no = 0u32;
    let mut session_name: Option<String> = None;
    let mut current_model: Option<String> = None;

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(entry_value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let entry_type = entry_value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("");

        if entry_type == "session_info" {
            if let Some(name) = entry_value.get("name").and_then(Value::as_str) {
                session_name = Some(name.to_string());
            }
            continue;
        }

        if entry_type == "model_change" {
            // Pi 寫 `modelId`，OMP 寫 `model`。
            let changed = entry_value
                .get("modelId")
                .or_else(|| entry_value.get("model"));
            current_model = changed.and_then(Value::as_str).map(str::to_string);
            continue;
        }

        let Some(spent) = spent(&entry_value) else {
            continue;
        };
        turn_no += 1;
        let model = match spent.model {
            Model::Named(model) => model.map(str::to_string),
            Model::Current => current_model.clone(),
            Model::Unknown => None,
        };
        if entry_type == "message" && model.is_some() {
            current_model.clone_from(&model);
        }
        let Some(usage) = spent.usage else {
            continue;
        };
        let Some(tokens) = parse_token_stats(usage) else {
            continue;
        };
        let reported_cost_usd = parse_reported_cost(usage);
        let timestamp = entry_value
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        entries.push(UsageEntry {
            merged_requests: false,
            timestamp,
            session_id: header.session_id.clone(),
            session_name: session_name.clone(),
            transcript_path: Some(transcript_path.clone()),
            cwd: header.cwd.clone(),
            version: None,
            turn_no,
            model: model.clone(),
            model_id: model,
            tokens: Some(tokens.clone()),
            delta_tokens: Some(tokens),
            context: None,
            cost: reported_cost_usd.map(|reported_cost_usd| CostStats {
                total_api_duration_ms: None,
                total_duration_ms: None,
                total_premium_requests: None,
                reported_cost_usd: Some(reported_cost_usd),
            }),
            source_kind: Some(source_kind.to_string()),
            source_dir_key: None,
            parent_session_id: None,
            agent_nickname: None,
            agent_role: None,
            reasoning_effort: None,
        });
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_jsonl_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "token-usage-insights-pi-test-{}-{}",
            label,
            std::process::id()
        ))
    }

    #[test]
    fn parse_session_usage_file_reads_cwd_when_title_precedes_session_header() {
        // OMP prepends a `{"type":"title",...}` line before the session
        // header, unlike Pi which starts directly with `{"type":"session"}`.
        let root = temp_jsonl_path("omp-title-prefix");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("session.jsonl");
        let mut file = File::create(&path).unwrap();
        writeln!(
            file,
            r#"{{"type":"title","v":1,"title":"","updatedAt":"2024-12-03T14:00:00.000Z"}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"type":"session","version":3,"id":"omp-sess-1","timestamp":"2024-12-03T14:00:00.000Z","cwd":"/tmp/omp-project"}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"type":"model_change","id":"m0","parentId":null,"timestamp":"2024-12-03T14:00:00.500Z","model":"ollama/glm-5.3-flash:cloud"}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"type":"message","id":"m1","parentId":null,"timestamp":"2024-12-03T14:00:01.000Z","message":{{"role":"assistant","content":[{{"type":"text","text":"Hi!"}}],"model":"ollama/glm-5.3-flash:cloud","usage":{{"input":10,"output":5,"totalTokens":15,"cost":{{"total":0}}}}}}}}"#
        )
        .unwrap();

        let entries = parse_session_usage_file(&path, SOURCE_KIND).unwrap();

        fs::remove_dir_all(&root).ok();

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, "omp-sess-1");
        assert_eq!(entries[0].cwd.as_deref(), Some("/tmp/omp-project"));
    }

    #[test]
    fn find_session_files_recurses_under_agent_sessions() {
        let root = temp_jsonl_path("find-session-files");
        let session_dir = root.join("agent").join("sessions").join("--tmp--project");
        fs::create_dir_all(&session_dir).unwrap();
        let session_file = session_dir.join("2024-12-03T14-00-00_abc.jsonl");
        fs::write(&session_file, "").unwrap();
        // Non-jsonl files must be ignored.
        fs::write(session_dir.join("notes.txt"), "ignore me").unwrap();

        let files = find_session_files(&root);

        fs::remove_dir_all(&root).ok();
        assert_eq!(files, vec![session_file]);
    }

    #[test]
    fn parse_session_usage_file_extracts_turns_with_cost() {
        let root = temp_jsonl_path("parse-usage");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("session.jsonl");
        let mut file = File::create(&path).unwrap();
        writeln!(
            file,
            r#"{{"type":"session","version":3,"id":"sess-1","timestamp":"2024-12-03T14:00:00.000Z","cwd":"/tmp/project"}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"type":"message","id":"m1","parentId":null,"timestamp":"2024-12-03T14:00:01.000Z","message":{{"role":"user","content":"Hello"}}}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"type":"message","id":"m2","parentId":"m1","timestamp":"2024-12-03T14:00:02.000Z","message":{{"role":"assistant","content":[{{"type":"text","text":"Hi!"}}],"provider":"anthropic","model":"claude-sonnet-4-5","usage":{{"input":100,"output":50,"cacheRead":10,"cacheWrite":0,"reasoning":15,"totalTokens":150,"cost":{{"input":0.001,"output":0.002,"cacheRead":0.0001,"cacheWrite":0,"total":0.0031}}}},"stopReason":"stop"}}}}"#
        )
        .unwrap();

        let entries = parse_session_usage_file(&path, SOURCE_KIND).unwrap();

        fs::remove_dir_all(&root).ok();

        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.session_id, "sess-1");
        assert_eq!(entry.cwd.as_deref(), Some("/tmp/project"));
        assert_eq!(entry.turn_no, 1);
        assert_eq!(entry.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(entry.source_kind.as_deref(), Some(SOURCE_KIND));
        let tokens = entry.tokens.as_ref().unwrap();
        assert_eq!(tokens.input, 100);
        assert_eq!(tokens.output, 50);
        assert_eq!(tokens.cache_read, Some(10));
        assert_eq!(tokens.reasoning, Some(15));
        assert_eq!(tokens.total, 150);
        assert_eq!(
            entry.cost.as_ref().and_then(|cost| cost.reported_cost_usd),
            Some(0.0031)
        );
    }

    #[test]
    fn every_kind_of_spending_is_counted_with_its_model() {
        let root = temp_jsonl_path("spending");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("session.jsonl");
        let usage = |input: u64| {
            serde_json::json!({"input": input, "output": 1, "cacheRead": 0, "cacheWrite": 300,
                "cacheWrite1h": 100, "totalTokens": input + 301, "cost": {"total": 0}})
        };
        let lines = [
            serde_json::json!({"type": "session", "id": "s", "cwd": "/tmp/project"}),
            serde_json::json!({"type": "model_change", "modelId": "model-a"}),
            serde_json::json!({"type": "message", "message": {"role": "assistant", "model": "model-a", "usage": usage(1)}}),
            // 中斷的回覆沒有用量，但仍占一個回合。
            serde_json::json!({"type": "message", "message": {"role": "assistant", "model": "model-a"}}),
            serde_json::json!({"type": "message", "message": {"role": "toolResult", "usage": usage(3)}}),
            serde_json::json!({"type": "compaction", "summary": "s", "usage": usage(4)}),
            serde_json::json!({"type": "compaction", "summary": "s", "fromHook": true, "usage": usage(5)}),
            serde_json::json!({"type": "compaction", "summary": "s"}),
            serde_json::json!({"type": "model_change", "modelId": "model-b"}),
            serde_json::json!({"type": "branch_summary", "summary": "s", "usage": usage(6)}),
            serde_json::json!({"type": "usage", "kind": "cache_warm", "provider": "p", "model": "model-c", "usage": usage(7)}),
        ];
        fs::write(&path, lines.map(|line| format!("{line}\n")).concat()).unwrap();

        let entries = parse_session_usage_file(&path, SOURCE_KIND).unwrap();

        fs::remove_dir_all(&root).ok();
        let found: Vec<_> = entries
            .iter()
            .map(|entry| {
                let tokens = entry.tokens.as_ref().unwrap();
                assert_eq!(
                    (tokens.cache_write_5m, tokens.cache_write_1h),
                    (Some(200), Some(100))
                );
                (entry.turn_no, tokens.input, entry.model.as_deref())
            })
            .collect();
        assert_eq!(
            found,
            [
                (1, 1, Some("model-a")),
                (3, 3, None),
                (4, 4, Some("model-a")),
                (5, 5, None),
                (6, 6, Some("model-b")),
                (7, 7, Some("model-c")),
            ]
        );
    }

    #[test]
    fn parse_session_usage_file_skips_non_usage_messages() {
        let root = temp_jsonl_path("parse-skip");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("session.jsonl");
        let mut file = File::create(&path).unwrap();
        writeln!(
            file,
            r#"{{"type":"session","version":3,"id":"sess-2","timestamp":"2024-12-03T14:00:00.000Z","cwd":"/tmp/project"}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"type":"message","id":"m1","parentId":null,"timestamp":"2024-12-03T14:00:01.000Z","message":{{"role":"user","content":"Hello"}}}}"#
        )
        .unwrap();
        writeln!(
            file,
            r#"{{"type":"message","id":"m2","parentId":"m1","timestamp":"2024-12-03T14:00:02.000Z","message":{{"role":"toolResult","toolCallId":"call_1","toolName":"bash","content":[{{"type":"text","text":"ok"}}],"isError":false}}}}"#
        )
        .unwrap();

        let entries = parse_session_usage_file(&path, SOURCE_KIND).unwrap();

        fs::remove_dir_all(&root).ok();
        assert!(entries.is_empty());
    }
}
