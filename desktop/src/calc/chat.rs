//! 一段對話要顯示的內容：訊息、工具、推理與系統記錄。規則和網頁的
//! `createSessionChatRow` 相同。

use super::{format, sessions};
use crate::text::{
    flow::{Inline, Look},
    markdown::{self, Document, visible},
};
use serde_json::Value;
use token_usage_insights::session_details::{SessionDetails, SessionEvent};
use unicode_normalization::UnicodeNormalization as _;

/// 收合時最多顯示這麼多字。
const PREVIEW: usize = 1500;
/// 搜尋符合處前後各顯示這麼多字。
const AROUND: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Message,
    Tools,
    Reasoning,
    System,
    /// 只有 Token 的回覆，不受選項控制。
    Usage,
}

/// 哪一種 Token，顯示名稱由介面語言決定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Count {
    Input,
    Output,
    Reasoning,
    CacheRead,
    CacheWrite,
    Total,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Running,
    Success,
    Failed,
}

/// 名稱是記錄檔裡的文字，或由介面語言決定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Label {
    Reasoning,
    Instructions,
    Developer,
    Compaction,
    BetweenAgents,
    System,
}

/// 固定的系統訊息，換成介面語言。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Known {
    Started,
    Ended,
    Compacted,
    SegmentMissing,
}

#[derive(Debug)]
pub struct Message {
    pub user: bool,
    pub model: String,
    pub effort: String,
    /// 複製按鈕複製的原文。
    pub source: String,
    pub body: Body,
    /// 收合時顯示的純文字。
    pub preview: Inline,
    /// 搜尋用，已統一全形半形與空白。
    pub search: String,
    /// 類型與檔名，以及完整的路徑。
    pub files: Vec<(String, Option<String>)>,
    pub reasoning: Option<Inline>,
}

#[derive(Debug)]
pub enum Body {
    Plain(Inline),
    Markdown(Document),
}

#[derive(Debug)]
pub enum Content {
    Message(Box<Message>),
    /// 收合的一列，展開後是純文字。
    Detail(Label, Inline),
    Tool {
        name: String,
        status: Status,
        arguments: String,
        output: String,
    },
    Line(Inline),
    Known(Known),
    Usage,
}

#[derive(Debug)]
pub struct Entry {
    /// 在原本事件清單裡的位置，全域搜尋用它指定要跳到哪裡。
    pub event: usize,
    pub kind: Kind,
    pub time: String,
    pub counts: Vec<(Count, u64)>,
    pub duration: u64,
    pub content: Content,
}

fn text<'a>(data: &'a Value, key: &str) -> &'a str {
    data[key].as_str().unwrap_or_default()
}

fn plain(text: &str) -> Inline {
    Inline::plain(visible(text), Look::default())
}

fn mono(text: &str) -> Inline {
    let look = Look {
        mono: true,
        ..Look::default()
    };
    Inline::plain(visible(text), look)
}

impl Entry {
    /// 這一則有沒有 `words`，已經用 [`normalize`] 整理過。標記符號（例如 `**`）不算內容。
    pub fn contains(&self, words: &str) -> bool {
        let has = |text: &str| find(&normalize(text), words).is_some();
        match &self.content {
            Content::Message(message) => {
                let reasoning = message.reasoning.as_ref();
                find(&message.search, words).is_some()
                    || has(&message.source)
                    || reasoning.is_some_and(|reasoning| has(&reasoning.text))
            }
            Content::Detail(_, body) | Content::Line(body) => has(&body.text),
            Content::Tool {
                name,
                arguments,
                output,
                ..
            } => [name, arguments, output].into_iter().any(|text| has(text)),
            Content::Known(_) | Content::Usage => false,
        }
    }
}

pub fn entries(details: &SessionDetails) -> Vec<Entry> {
    let events = details.timeline.iter().enumerate();
    events.filter_map(|(ix, event)| entry(ix, event)).collect()
}

fn entry(event: usize, item: &SessionEvent) -> Option<Entry> {
    let data = &item.event_data;
    let made = |kind, content| Entry {
        event,
        kind,
        time: text(data, "timestamp").to_string(),
        counts: Vec::new(),
        duration: 0,
        content,
    };
    let detail = |kind, label, body: &str| {
        let body = (!body.trim().is_empty()).then(|| mono(body))?;
        Some(made(kind, Content::Detail(label, body)))
    };
    match item.event_type.as_str() {
        "ToolStep" => Some(made(Kind::Tools, tool(data))),
        "Reasoning" => detail(Kind::Reasoning, Label::Reasoning, text(data, "reasoning")),
        "SystemStatus" if text(data, "status_type") == "segment_missing" => {
            Some(made(Kind::System, Content::Known(Known::SegmentMissing)))
        }
        "SystemStatus" => {
            let message = text(data, "message");
            let known = match message {
                "會話開始 (Session Started)" => Some(Known::Started),
                "會話結束 (Session Ended)" => Some(Known::Ended),
                "會話狀態壓縮完成 (Session Compaction Completed)" => Some(Known::Compacted),
                _ => None,
            };
            let label = match text(data, "status_type") {
                "system_prompt" => Some(Label::Instructions),
                "developer_instruction" => Some(Label::Developer),
                "compaction" => Some(Label::Compaction),
                _ => None,
            };
            let long = message.encode_utf16().count() > 160 || message.contains('\n');
            if label.is_some() || long {
                return detail(Kind::System, label.unwrap_or(Label::System), message);
            }
            if message.trim().is_empty() {
                return None;
            }
            let content = known.map_or_else(|| Content::Line(plain(message)), Content::Known);
            Some(made(Kind::System, content))
        }
        "UserPrompt" => {
            let source = data["prompt_text"].as_str().unwrap_or(text(data, "prompt"));
            if text(data, "sender_role") == "agent" {
                return detail(Kind::System, Label::BetweenAgents, source);
            }
            let files = files(&data["attachments"]);
            if source.trim().is_empty() && files.is_empty() {
                return None;
            }
            let body = plain(source);
            let message = Message {
                user: true,
                model: String::new(),
                effort: String::new(),
                source: source.to_string(),
                preview: preview(&body.text),
                search: normalize(&body.text),
                body: Body::Plain(body),
                files,
                reasoning: None,
            };
            Some(made(Kind::Message, Content::Message(Box::new(message))))
        }
        "AssistantReply" => {
            let source = data["reply_text"].as_str().unwrap_or(text(data, "reply"));
            let reasoning = text(data, "reasoning").trim();
            let counts = counts(data);
            let duration = data["duration_ms"].as_u64().unwrap_or(0);
            let made = |kind, content| Entry {
                counts: counts.clone(),
                duration,
                ..made(kind, content)
            };
            if source.trim().is_empty() {
                if !reasoning.is_empty() {
                    let content = Content::Detail(Label::Reasoning, mono(reasoning));
                    return Some(made(Kind::Reasoning, content));
                }
                let nothing = counts.is_empty() && duration == 0;
                return (!nothing).then(|| made(Kind::Usage, Content::Usage));
            }
            let document = markdown::parse(source);
            let whole = document.text();
            let message = Message {
                user: false,
                model: text(data, "model").to_string(),
                effort: text(data, "reasoning_effort").to_string(),
                source: source.to_string(),
                preview: preview(&whole),
                search: normalize(&whole),
                body: Body::Markdown(document),
                files: Vec::new(),
                reasoning: (!reasoning.is_empty()).then(|| mono(reasoning)),
            };
            Some(made(Kind::Message, Content::Message(Box::new(message))))
        }
        _ => None,
    }
}

fn counts(data: &Value) -> Vec<(Count, u64)> {
    let all = [
        (Count::Input, "input_tokens"),
        (Count::Output, "output_tokens"),
        (Count::Reasoning, "reasoning_tokens"),
        (Count::CacheRead, "cache_read_tokens"),
        (Count::CacheWrite, "cache_write_tokens"),
        (Count::Total, "total_tokens"),
    ];
    let known = all
        .into_iter()
        .filter_map(|(count, key)| Some((count, data[key].as_u64()?)));
    known.filter(|(_, value)| *value > 0).collect()
}

fn files(attachments: &Value) -> Vec<(String, Option<String>)> {
    let files = attachments.as_array().into_iter().flatten();
    files
        .map(|file| {
            let kind = file["type"].as_str().unwrap_or("file");
            let path = [&file["filePath"], &file["path"]]
                .into_iter()
                .find_map(|path| path.as_str().filter(|path| !path.is_empty()));
            (kind.to_string(), path.map(visible))
        })
        .collect()
}

fn tool(data: &Value) -> Content {
    let result = &data["result"];
    let status = match (data["status"].as_str(), result.is_null()) {
        (Some("success"), _) | (None, false) => Status::Success,
        (Some("failed"), _) => Status::Failed,
        _ => Status::Running,
    };
    let output = ["textResultForLlm", "content"]
        .iter()
        .map(|key| &result[*key])
        .find(|value| !value.is_null())
        .unwrap_or(result);
    let arguments = if data["arguments"].is_null() {
        "{}".to_string()
    } else {
        shown(&data["arguments"])
    };
    Content::Tool {
        name: text(data, "tool_name").to_string(),
        status,
        arguments,
        output: shown(output),
    }
}

/// 物件以縮排 2 的 JSON 顯示。
fn shown(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        value => serde_json::to_string_pretty(value).unwrap_or_default(),
    }
}

/// 文字佔多少容量，例如 `2.3 KB`。
pub fn bytes(length: usize) -> String {
    if length < 1024 {
        return format!("{} B", format::number(length as u64));
    }
    let mut value = length as f64 / 1024.0;
    let mut units = ["KB", "MB", "GB", "TB"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    while value >= 1024.0
        && let Some(next) = units.next()
    {
        value /= 1024.0;
        unit = next;
    }
    let digits = if value < 10.0 { 1 } else { 0 };
    format!("{} {unit}", format::to_fixed(value, digits))
}

fn preview(text: &str) -> Inline {
    let text = text.trim();
    let end = text
        .char_indices()
        .nth(PREVIEW)
        .map_or(text.len(), |(ix, _)| ix);
    Inline::plain(&text[..end], Look::default())
}

/// 全形半形相同，連續空白視為一個。
pub fn normalize(text: &str) -> String {
    let text: String = text.nfkc().collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 不分大小寫，第一個符合的範圍。
pub fn find(text: &str, wanted: &str) -> Option<std::ops::Range<usize>> {
    let wanted: Vec<char> = wanted.chars().flat_map(char::to_lowercase).collect();
    let first = *wanted.first()?;
    // 大小寫轉換可能改變長度，所以逐字比對，位置才對得回原文。
    text.char_indices().find_map(|(start, c)| {
        if c.to_lowercase().next() != Some(first) {
            return None;
        }
        let mut left = wanted.iter();
        for (ix, c) in text[start..].char_indices() {
            for lower in c.to_lowercase() {
                match left.next() {
                    Some(want) if *want == lower => {}
                    None => return Some(start..start + ix),
                    Some(_) => return None,
                }
            }
            if left.as_slice().is_empty() {
                return Some(start..start + ix + c.len_utf8());
            }
        }
        None
    })
}

/// 符合處前後各 48 字，並標示符合的文字。
pub fn excerpt(text: &str, found: std::ops::Range<usize>) -> Inline {
    let before = &text[..found.start];
    let after = &text[found.end..];
    let start = before
        .char_indices()
        .rev()
        .nth(AROUND - 1)
        .map_or(0, |(ix, _)| ix);
    let end = after
        .char_indices()
        .nth(AROUND)
        .map_or(after.len(), |(ix, _)| ix);
    let marked = Look {
        marked: true,
        ..Look::default()
    };
    let mut line = Inline::default();
    if start > 0 {
        line.push("…", Look::default());
    }
    line.push(&before[start..], Look::default());
    line.push(&text[found], marked);
    line.push(&after[..end], Look::default());
    if end < after.len() {
        line.push("…", Look::default());
    }
    line
}

/// 會話詳細資料。`None` 的欄位顯示 `-`。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub cwd: Option<String>,
    pub repository: Option<String>,
    pub branch: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub nickname: Option<String>,
    pub role: Option<String>,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache: u64,
    pub total: u64,
    /// 壓縮過幾次；讀到對話之前不知道。
    pub compactions: Option<u64>,
}

impl Facts {
    /// 對話內容補上清單沒有的資料；兩邊都有時以對話為準。
    pub fn with(&self, details: &SessionDetails, home: &str) -> Self {
        let words = |key: &str, old: &Option<String>| {
            let new = details.metadata.get(key).and_then(Value::as_str);
            let new = new.filter(|text| !text.trim().is_empty());
            new.map(crate::ui::one_line).or(old.clone())
        };
        let count = |key: &str, old: u64| {
            let new = details.metadata.get(key).and_then(Value::as_u64);
            new.filter(|count| *count > 0).unwrap_or(old)
        };
        Self {
            cwd: words("cwd", &self.cwd).map(|path| sessions::short(&path, home)),
            repository: words("repository", &self.repository),
            branch: words("git_branch", &self.branch),
            model: words("selected_model", &self.model),
            effort: words("reasoning_effort", &self.effort),
            nickname: words("agent_nickname", &self.nickname),
            role: words("agent_role", &self.role),
            input: count("total_input_tokens", self.input),
            output: count("total_output_tokens", self.output),
            reasoning: count("total_reasoning_tokens", self.reasoning),
            cache: count("total_cache_read_tokens", self.cache),
            total: count("total_tokens", self.total),
            compactions: Some(compactions(details)),
        }
    }
}

/// 網頁的這個數字永遠是 0，因為後端沒有提供，所以從記錄計算。
fn compactions(details: &SessionDetails) -> u64 {
    let events = details.timeline.iter();
    let count = events.filter(|event| {
        let data = &event.event_data;
        event.event_type == "SystemStatus"
            && (text(data, "status_type") == "compaction"
                || text(data, "message").contains("Session Compaction Completed"))
    });
    count.count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(events: Value) -> Vec<Entry> {
        let events = events.as_array().unwrap().iter();
        let timeline = events.map(|event| SessionEvent {
            event_type: event[0].as_str().unwrap().into(),
            event_data: event[1].clone(),
        });
        entries(&SessionDetails {
            metadata: Default::default(),
            timeline: timeline.collect(),
        })
    }

    #[test]
    fn a_gap_is_visible_without_a_message_and_keeps_the_next_event_index() {
        let rows = read(json!([
            ["SystemStatus", {"status_type": "segment_missing"}],
            ["UserPrompt", {"prompt": "continued"}],
        ]));
        assert!(matches!(
            rows[0].content,
            Content::Known(Known::SegmentMissing)
        ));
        assert_eq!(rows[1].event, 1);
    }

    #[test]
    fn events_become_the_rows_the_page_shows() {
        let rows = read(json!([
            ["UserPrompt", {"prompt": "raw", "prompt_text": "hello", "attachments": [{"type": "file", "path": "/a/b.txt"}, {}]}],
            ["UserPrompt", {"prompt": "from agent", "sender_role": "agent"}],
            ["UserPrompt", {"prompt": "  "}],
            ["AssistantReply", {"reply": "old", "reply_text": "**hi**", "reasoning": "why", "input_tokens": 5, "output_tokens": 0, "total_tokens": 5}],
            ["AssistantReply", {"reply_text": "", "reasoning": "only thoughts", "total_tokens": 2}],
            ["AssistantReply", {"reply_text": "", "total_tokens": 9}],
            ["AssistantReply", {"reply_text": ""}],
            ["ToolStep", {"tool_name": "Bash", "arguments": {"b": 1, "a": 2}, "status": "failed", "result": {"content": "no"}}],
            ["ToolStep", {"tool_name": "Read", "arguments": null, "status": "running", "result": null}],
            ["SystemStatus", {"status_type": "session_start", "message": "會話開始 (Session Started)"}],
            ["SystemStatus", {"status_type": "x", "message": "a\nb"}],
            ["SystemStatus", {"status_type": "system_prompt", "message": "be nice"}],
            ["Unknown", {}],
        ]));
        let kinds: Vec<_> = rows.iter().map(|row| (row.event, row.kind)).collect();
        use Kind::*;
        assert_eq!(
            kinds,
            [
                (0, Message),
                (1, System),
                (3, Message),
                (4, Reasoning),
                (5, Usage),
                (7, Tools),
                (8, Tools),
                (9, System),
                (10, System),
                (11, System)
            ]
        );
        let Content::Message(first) = &rows[0].content else {
            panic!()
        };
        assert_eq!(first.search, "hello");
        assert_eq!(
            first.files,
            [
                ("file".into(), Some("/a/b.txt".into())),
                ("file".into(), None)
            ]
        );
        assert_eq!(rows[2].counts, [(Count::Input, 5), (Count::Total, 5)]);
        let Content::Tool {
            arguments, status, ..
        } = &rows[5].content
        else {
            panic!()
        };
        assert_eq!(*status, Status::Failed);
        // 欄位維持記錄檔裡的順序。
        assert!(arguments.starts_with("{\n  \"b\": 1"), "{arguments}");
        assert!(matches!(rows[7].content, Content::Known(Known::Started)));
    }

    #[test]
    fn searching_ignores_case_width_and_spacing() {
        let text = normalize("Ａｂｃ  def\nİstanbul 中文");
        assert_eq!(text, "Abc def İstanbul 中文");
        assert_eq!(find(&text, "BC D"), Some(1..5));
        assert_eq!(&text[find(&text, "中文").unwrap()], "中文");
        assert_eq!(find(&text, "nowhere"), None);
        assert_eq!(find(&text, ""), None);
        let long = format!("{}needle{}", "a".repeat(100), "b".repeat(10));
        let line = excerpt(&long, find(&long, "NEEDLE").unwrap());
        assert_eq!(
            line.text,
            format!("…{}needle{}", "a".repeat(48), "b".repeat(10))
        );
        assert!(
            line.looks
                .iter()
                .any(|(length, look)| look.marked && *length == 6)
        );
    }

    #[test]
    fn sizes_read_like_the_page() {
        let shown = [107, 1023, 1024, 2355, 10 * 1024, 3 << 20].map(bytes);
        assert_eq!(
            shown,
            ["107 B", "1,023 B", "1.0 KB", "2.3 KB", "10 KB", "3.0 MB"]
        );
    }
}
