//! 快照內容：把本機收集的使用量列轉成每月一份的 JSON Lines，再還原回來。
//!
//! 送出的欄位以 [`COLUMNS`] 為準。對話內容不在資料庫裡，只有 `session_name` 會帶到
//! 第一句提示詞的前 100 字。`transcript_path` 與 `cwd` 刻意不列入；藏在識別欄位裡的路徑則由 [`scrub_paths`] 換成雜湊。

use super::store::ReplaceError;
use super::MAX_COUNT;
use flate2::read::GzDecoder;
use rusqlite::types::{Value, ValueRef};
use serde_json::{Map, Number};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};

/// 日期無法辨識的列（例如 `unknown`）集中在這一份。
pub(crate) const OTHER_MONTH: &str = "other";
/// 對話標題，多半是第一句提示詞的前 100 字。
const TITLE: &str = "session_name";
/// 真實資料的一行不到 2 KB。
const MAX_LINE_BYTES: u64 = 64 * 1024;
/// 很小的壓縮檔也能解開成很大的內容。
const MAX_CONTENT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Text,
    Integer,
    Real,
}

pub(crate) struct Column {
    /// 快照與 `remote_usage_entries` 使用的名稱。
    pub name: &'static str,
    /// `usage_entries` 的欄位名稱。
    local: &'static str,
    pub kind: Kind,
    pub required: bool,
    /// 內容可能夾帶十六進位編碼的本機路徑。
    scrub: bool,
}

const fn column(name: &'static str, kind: Kind, required: bool) -> Column {
    Column {
        name,
        local: name,
        kind,
        required,
        scrub: false,
    }
}

const fn identity(name: &'static str, local: &'static str) -> Column {
    Column {
        name,
        local,
        kind: Kind::Text,
        required: false,
        scrub: true,
    }
}

pub(crate) const COLUMNS: &[Column] = &[
    column("assistant_type", Kind::Text, true),
    column("timestamp", Kind::Text, true),
    column("date", Kind::Text, true),
    column("session_id", Kind::Text, true),
    column("turn_no", Kind::Integer, true),
    column("source_kind", Kind::Text, true),
    column("session_name", Kind::Text, false),
    column("version", Kind::Text, false),
    column("model", Kind::Text, false),
    column("model_id", Kind::Text, false),
    column("tokens_input", Kind::Integer, false),
    column("tokens_output", Kind::Integer, false),
    column("tokens_cache_read", Kind::Integer, false),
    column("tokens_cache_write", Kind::Integer, false),
    column("tokens_cache_write_5m", Kind::Integer, false),
    column("tokens_cache_write_1h", Kind::Integer, false),
    column("tokens_reasoning", Kind::Integer, false),
    column("tokens_total", Kind::Integer, false),
    column("delta_input", Kind::Integer, false),
    column("delta_output", Kind::Integer, false),
    column("delta_cache_read", Kind::Integer, false),
    column("delta_cache_write", Kind::Integer, false),
    column("delta_cache_write_5m", Kind::Integer, false),
    column("delta_cache_write_1h", Kind::Integer, false),
    column("delta_reasoning", Kind::Integer, false),
    column("delta_total", Kind::Integer, false),
    column("duration_ms", Kind::Integer, false),
    column("premium_requests", Kind::Integer, false),
    column("reported_cost_usd", Kind::Real, false),
    column("parent_session_id", Kind::Text, false),
    column("agent_nickname", Kind::Text, false),
    column("agent_role", Kind::Text, false),
    column("reasoning_effort", Kind::Text, false),
    identity("source_key", "source_dir_key"),
    identity("usage_identity", "usage_identity"),
    identity("import_source_id", "import_source_id"),
];

#[derive(Debug)]
pub(crate) struct MonthSnapshot {
    pub content: Vec<u8>,
    pub sha256: String,
    pub rows: usize,
}

pub(crate) fn is_valid_month(month: &str) -> bool {
    month == OTHER_MONTH
        || (month.len() == 7
            && month.bytes().enumerate().all(|(index, byte)| match index {
                4 => byte == b'-',
                _ => byte.is_ascii_digit(),
            }))
}

/// S3 的一份資料：一天、一個月或 [`OTHER_MONTH`]。
pub(crate) fn is_valid_part(part: &str) -> bool {
    is_valid_month(part) || is_day(part)
}

fn is_day(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

/// `date` 的列放在這一份是否正確。
fn belongs(date: &str, part: &str) -> bool {
    if is_day(part) {
        date == part
    } else {
        month_of(date) == part
    }
}

fn month_of(date: &str) -> &str {
    date.get(..7)
        .filter(|month| is_valid_month(month))
        .unwrap_or(OTHER_MONTH)
}

/// 只有本機收集的列。手動匯入的列屬於別的來源，不可當成這台電腦的資料再送出去。
const LOCAL_ROWS: &str = "usage_entries WHERE import_batch_id IS NULL";
/// 與 [`is_valid_month`] 相同的規則，寫成 SQLite 的 `GLOB`。
const DATED: &str = "[0-9][0-9][0-9][0-9]-[0-9][0-9]*";

/// 各月份的本機筆數。
pub(crate) fn month_counts(conn: &rusqlite::Connection) -> Result<BTreeMap<String, usize>, String> {
    conn.prepare(&format!(
        "SELECT CASE WHEN date GLOB '{DATED}' THEN substr(date, 1, 7) ELSE '{OTHER_MONTH}' END,
                COUNT(*)
         FROM {LOCAL_ROWS} GROUP BY 1"
    ))
    .and_then(|mut stmt| {
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    })
    .map_err(|error| format!("讀取本機使用量失敗: {error}"))
}

/// 產生一個月份的快照。一次只處理一個月，資料累積多年後也不必全部放進記憶體。
pub(crate) fn build_month(
    conn: &rusqlite::Connection,
    device_id: &str,
    month: &str,
) -> Result<MonthSnapshot, String> {
    let (operator, pattern) = match month {
        OTHER_MONTH => ("NOT GLOB", DATED.to_string()),
        month => ("GLOB", format!("{month}*")),
    };
    build(
        conn,
        device_id,
        &format!("date {operator} ?1"),
        &pattern,
        true,
    )
}

/// 完整的日期。
const DAY: &str = "[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]";

/// S3 每一份的本機筆數。`recent` 起的月份每天一份，更早的每月一份：每小時都會重傳今天的
/// 資料，整個月放在一起的話，月底會越傳越多。
pub(crate) fn part_counts(
    conn: &rusqlite::Connection,
    recent: &str,
) -> Result<BTreeMap<String, usize>, String> {
    conn.prepare(&format!(
        "SELECT CASE WHEN date GLOB '{DAY}' AND substr(date, 1, 7) >= ?1 THEN date
                     WHEN date GLOB '{DATED}' THEN substr(date, 1, 7)
                     ELSE '{OTHER_MONTH}' END,
                COUNT(*)
         FROM {LOCAL_ROWS} GROUP BY 1"
    ))
    .and_then(|mut stmt| {
        stmt.query_map([recent], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    })
    .map_err(|error| format!("讀取本機使用量失敗: {error}"))
}

/// 產生 S3 的一份資料。`titles` 是要不要包含對話標題。
pub(crate) fn build_part(
    conn: &rusqlite::Connection,
    device_id: &str,
    part: &str,
    recent: &str,
    titles: bool,
) -> Result<MonthSnapshot, String> {
    let (filter, value) = if is_day(part) {
        ("date = ?1".to_string(), part.to_string())
    } else if part == OTHER_MONTH {
        ("date NOT GLOB ?1".to_string(), DATED.to_string())
    } else if part >= recent {
        // 最近的月份裡，寫法不完整的日期仍然放在整個月的那一份。
        (
            format!("date GLOB ?1 AND date NOT GLOB '{DAY}'"),
            format!("{part}*"),
        )
    } else {
        ("date GLOB ?1".to_string(), format!("{part}*"))
    };
    build(conn, device_id, &filter, &value, titles)
}

/// 讀取符合 `filter` 的列。`filter` 只有一個參數 `value`。
fn build(
    conn: &rusqlite::Connection,
    device_id: &str,
    filter: &str,
    value: &str,
    titles: bool,
) -> Result<MonthSnapshot, String> {
    let select = COLUMNS
        .iter()
        .map(|column| column.local)
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = conn
        .prepare(&format!("SELECT {select} FROM {LOCAL_ROWS} AND {filter}"))
        .map_err(|error| format!("準備讀取本機使用量失敗: {error}"))?;
    let mut rows = stmt
        .query([value])
        .map_err(|error| format!("讀取本機使用量失敗: {error}"))?;

    let mut lines = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|error| format!("讀取本機使用量失敗: {error}"))?
    {
        let mut record = Map::new();
        for (index, column) in COLUMNS.iter().enumerate() {
            if column.name == TITLE && !titles {
                continue;
            }
            let value = row
                .get_ref(index)
                .map_err(|error| format!("讀取欄位 {} 失敗: {error}", column.name))?;
            if let Some(value) = to_json(column, value, device_id) {
                record.insert(column.name.to_string(), value);
            }
        }
        lines.push(serde_json::to_string(&record).map_err(|error| error.to_string())?);
    }

    // 收集器重讀對話時會刪除再新增，列的順序與 id 都會變；排序後內容相同
    // 就得到相同雜湊，不會為了沒有變化的資料重寫檔案。
    lines.sort_unstable();
    let rows = lines.len();
    let mut content = lines.join("\n").into_bytes();
    content.push(b'\n');
    let sha256 = hex::encode(Sha256::digest(&content));
    Ok(MonthSnapshot {
        content,
        sha256,
        rows,
    })
}

fn to_json(column: &Column, value: ValueRef<'_>, device_id: &str) -> Option<serde_json::Value> {
    match value {
        ValueRef::Null | ValueRef::Blob(_) => None,
        // 對方會拒絕範圍外的數字；一筆異常不可以讓整個月都無法同步。
        ValueRef::Integer(value) => Some(value.clamp(0, MAX_COUNT).into()),
        ValueRef::Real(value) if column.kind == Kind::Integer => {
            Some((value as i64).clamp(0, MAX_COUNT).into())
        }
        ValueRef::Real(value) => {
            Number::from_f64(value.clamp(0.0, MAX_COUNT as f64)).map(Into::into)
        }
        ValueRef::Text(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            if text.is_empty() && !column.required {
                None
            } else if column.scrub {
                Some(scrub_paths(&text, device_id).into())
            } else {
                Some(text.into_owned().into())
            }
        }
    }
}

/// 把識別字串中以十六進位編碼的絕對路徑換成雜湊，其餘部分（包含費用彙整依賴的
/// `:call:` 標記）保持原樣。加入裝置 ID 是為了讓不同電腦的相同路徑得到不同結果。
fn scrub_paths(text: &str, device_id: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let hex_len = rest
            .find(|c: char| !c.is_ascii_hexdigit())
            .unwrap_or(rest.len());
        let (run, tail) = rest.split_at(hex_len);
        if is_encoded_path(run) {
            let digest = Sha256::digest(format!("{device_id}:{run}").as_bytes());
            output.push_str(&hex::encode(digest)[..16]);
        } else {
            output.push_str(run);
        }
        let next = tail.chars().next().map_or(0, char::len_utf8);
        output.push_str(&tail[..next]);
        rest = &tail[next..];
    }
    output
}

fn is_encoded_path(run: &str) -> bool {
    let Ok(bytes) = hex::decode(run) else {
        return false;
    };
    match bytes.as_slice() {
        [b'/', _, ..] | [b'\\', b'\\', ..] => true,
        [drive, b':', b'/' | b'\\', ..] => drive.is_ascii_alphabetic(),
        _ => false,
    }
}

/// 逐行還原一個月份的快照，欄位順序與 [`COLUMNS`] 相同。內容來自其他電腦，不可以
/// 整份放進記憶體：很小的壓縮檔也能解開成幾百 MB。
pub(crate) struct Rows<'a, R> {
    reader: R,
    month: &'a str,
    line: Vec<u8>,
    pub count: usize,
}

impl<'a, R: BufRead> Rows<'a, R> {
    pub fn new(month: &'a str, reader: R) -> Self {
        Self {
            reader,
            month,
            line: Vec::new(),
            count: 0,
        }
    }

    pub fn into_inner(self) -> R {
        self.reader
    }

    /// 沒有更多列時回傳 `None`。錯誤訊息只寫位置，不包含對方的內容。
    pub fn next_row(&mut self) -> Result<Option<Vec<Value>>, String> {
        self.line.clear();
        (&mut self.reader)
            .take(MAX_LINE_BYTES + 1)
            .read_until(b'\n', &mut self.line)
            .map_err(|_| "檔案還沒下載完".to_string())?;
        if self.line.is_empty() {
            return Ok(None);
        }
        self.count += 1;
        let number = self.count;
        if self.line.len() as u64 > MAX_LINE_BYTES {
            return Err(format!("第 {number} 行太長"));
        }
        let record: Map<String, serde_json::Value> =
            serde_json::from_slice(&self.line).map_err(|_| format!("第 {number} 行格式錯誤"))?;
        let date = record
            .get("date")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if !belongs(date, self.month) {
            return Err(format!("第 {number} 行不屬於 {}", self.month));
        }
        COLUMNS
            .iter()
            .map(|column| {
                from_json(column, record.get(column.name))
                    .ok_or_else(|| format!("第 {number} 行的 {} 不正確", column.name))
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }
}

/// 解壓縮一份資料並逐列交給 `row`。大小、筆數與雜湊全部相符才算成功；`row` 可能已經收到
/// 一部分的列，所以失敗時呼叫端必須全部放棄。
pub(crate) fn read_rows(
    zipped: impl Read,
    part: &str,
    sha256: &str,
    count: usize,
    row: &mut dyn FnMut(Vec<Value>) -> rusqlite::Result<()>,
) -> Result<(), ReplaceError> {
    let unreadable = |reason: String| ReplaceError::Unreadable(format!("{part}：{reason}"));
    let content = HashingReader {
        inner: GzDecoder::new(zipped).take(MAX_CONTENT_BYTES),
        hasher: Sha256::new(),
    };
    let mut rows = Rows::new(part, BufReader::new(content));
    while let Some(values) = rows.next_row().map_err(unreadable)? {
        row(values)?;
    }
    let found = rows.count;
    if hex::encode(rows.into_inner().into_inner().hasher.finalize()) != sha256 {
        return Err(unreadable("檔案內容與目錄不符".to_string()));
    }
    if found != count {
        return Err(unreadable("筆數與目錄不符".to_string()));
    }
    Ok(())
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        Ok(read)
    }
}

fn from_json(column: &Column, value: Option<&serde_json::Value>) -> Option<Value> {
    match value {
        None | Some(serde_json::Value::Null) => (!column.required).then_some(Value::Null),
        Some(value) => match column.kind {
            Kind::Text => value.as_str().map(|text| Value::Text(text.to_string())),
            Kind::Integer => value
                .as_i64()
                .filter(|count| (0..=MAX_COUNT).contains(count))
                .map(Value::Integer),
            Kind::Real => value
                .as_f64()
                .filter(|amount| (0.0..=MAX_COUNT as f64).contains(amount))
                .map(Value::Real),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_paths_are_hashed_and_call_markers_survive() {
        for path in [
            "/Users/evan/.copilot",
            r"C:\Users\evan\.copilot",
            r"\\?\C:\Users\evan",
        ] {
            let key = hex::encode(path);
            let source = format!("copilot-cli-agents:{key}:session:2026-12-26:main:call:abc123");
            let scrubbed = scrub_paths(&source, "device-a");
            assert!(!scrubbed.contains(&key), "{path}");
            assert!(scrubbed.starts_with("copilot-cli-agents:"));
            assert!(scrubbed.ends_with(":session:2026-12-26:main:call:abc123"));
            assert_eq!(scrubbed, scrub_paths(&source, "device-a"));
            assert_ne!(scrubbed, scrub_paths(&source, "device-b"));
            assert!(!scrub_paths(&format!("source={key};call=x"), "d").contains(&key));
        }
    }

    #[test]
    fn ordinary_identifiers_are_left_alone() {
        for text in [
            "rollout-2026-12-26T10-00-00-019b5a00",
            "agent=6d61696e;model=6770742d35",
            "會話 2f",
        ] {
            assert_eq!(scrub_paths(text, "d"), text);
        }
    }

    #[test]
    fn recent_days_are_separate_and_every_row_has_one_part() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::init_db(&conn).unwrap();
        let dates = [
            "2026-10-31",
            "2026-11-01",
            "2026-11-01",
            "2026-12-29",
            "2026-12",
            "2026-10",
            "unknown",
        ];
        for (ix, date) in dates.iter().enumerate() {
            conn.execute(
                "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id,
                    session_name, turn_no, source_kind, delta_total)
                 VALUES ('codex', ?1, ?1, ?2, '標題', 1, 'legacy', 5)",
                rusqlite::params![date, format!("s{ix}")],
            )
            .unwrap();
        }
        let parts = part_counts(&conn, "2026-11").unwrap();
        let expected = [
            ("2026-10", 2),
            ("2026-11-01", 2),
            ("2026-12", 1),
            ("2026-12-29", 1),
            (OTHER_MONTH, 1),
        ];
        assert_eq!(
            parts,
            expected
                .map(|(name, count)| (name.to_string(), count))
                .into()
        );
        for (part, count) in &parts {
            let with = build_part(&conn, "d", part, "2026-11", true).unwrap();
            let without = build_part(&conn, "d", part, "2026-11", false).unwrap();
            assert_eq!(read(part, &with.content), Ok(*count), "{part}");
            assert_eq!(read(part, &without.content), Ok(*count), "{part}");
            let has_title = |content: &[u8]| String::from_utf8_lossy(content).contains("標題");
            assert!(has_title(&with.content) && !has_title(&without.content));
        }
        assert!(is_valid_part("2026-12-29") && !is_valid_part("2026-12-2x"));
        assert!(!is_valid_part("../../../x"));
    }

    #[test]
    fn months_and_malformed_rows_are_checked() {
        assert!(is_valid_month("2026-12"));
        assert!(is_valid_month(OTHER_MONTH));
        assert!(!is_valid_month("2026/12"));
        assert!(!is_valid_month("../../x"));
        assert_eq!(month_of("unknown"), OTHER_MONTH);
    }

    fn read(month: &str, content: &[u8]) -> Result<usize, String> {
        let mut rows = Rows::new(month, content);
        while rows.next_row()?.is_some() {}
        Ok(rows.count)
    }

    #[test]
    fn a_row_is_refused_as_a_whole_without_repeating_its_content() {
        let row = |extra: &str| {
            format!(
                r#"{{"assistant_type":"claude","timestamp":"2026-12-01T00:00:00Z","date":"2026-12-01","session_id":"s","turn_no":1,"source_kind":"legacy"{extra}}}"#
            )
        };
        let good = row(r#","future_field":1,"delta_total":5,"reported_cost_usd":0.5"#);
        assert_eq!(read("2026-12", good.as_bytes()), Ok(1));
        assert_eq!(
            read("2026-12", format!("{good}\n{good}\n").as_bytes()),
            Ok(2)
        );
        assert_eq!(read("2026-12", b""), Ok(0));

        for (bad, expected) in [
            ("{".to_string(), "第 2 行格式錯誤"),
            (r#""private title""#.to_string(), "第 2 行格式錯誤"),
            (
                r#"{"date":"2026-12-01"}"#.to_string(),
                "第 2 行的 assistant_type 不正確",
            ),
            (
                good.replace("2026-12-01\"", "2026-11-01\""),
                "第 2 行不屬於 2026-12",
            ),
            (row(r#","delta_total":-1"#), "第 2 行的 delta_total 不正確"),
            (
                row(r#","delta_total":9223372036854775807"#),
                "第 2 行的 delta_total 不正確",
            ),
            (
                row(r#","reported_cost_usd":-0.5"#),
                "第 2 行的 reported_cost_usd 不正確",
            ),
            (
                row(&format!(r#","session_name":"{}""#, "x".repeat(70_000))),
                "第 2 行太長",
            ),
        ] {
            let result = read("2026-12", format!("{good}\n{bad}").as_bytes());
            assert_eq!(result, Err(expected.to_string()));
        }
    }
}
