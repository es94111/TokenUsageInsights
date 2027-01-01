//! 報表查詢的同步入口，網頁 API 與原生桌面程式共用同一份邏輯。
//!
//! 這裡的函式會讀取 SQLite 並計算費用，可能需要數秒，呼叫端必須放在背景執行緒。
//! 沒有資料時回傳 `None`，那是正常結果而不是錯誤。

use crate::db::{self, DatedUsageEntry};
use crate::handlers::{
    self, aggregate_usage_details, dated_entries, ModelSessionDetail, MonthlyDailyBreakdown,
    MonthlyDetailsResponse, UsageDetailsResponse, YearlyDetailsResponse, YearlyMonthlyBreakdown,
};
use crate::pricing::Pricing;
use crate::reporting::build_period_report;
use crate::session_search::{self, SessionSearchResponse};
use crate::sync::{report::usage_by_device, DeviceScope};
use rusqlite::Connection;

/// 用量、其他電腦與價格的摘要。內容相同時，每一份報表也會相同。
#[derive(Clone, Debug, PartialEq)]
struct Content {
    /// 每一筆用量寫入就加一。
    usage: i64,
    /// 是哪一個資料庫檔案；換成備份或刪除重建後，`usage` 可能剛好相同。
    file: i64,
    prices: u64,
    /// 使用者在 `config.yaml` 自訂的價格。
    own_prices: Option<String>,
}

/// 資料目前的樣子，用來判斷畫面需不需要更新。
#[derive(Clone, Debug)]
pub struct Version {
    /// 其他連線每次寫入都會改變，不代表用量有變。
    commits: i64,
    content: Content,
}

impl Version {
    pub fn is_same(&self, other: &Self) -> bool {
        self.content == other.content
    }
}

/// 沒有人寫入時只需要幾微秒，可以經常呼叫。
pub fn version(conn: &Connection, before: Option<&Version>) -> Result<Version, String> {
    let describe = |error: rusqlite::Error| format!("無法檢查用量有沒有更新: {error}");
    let number = |query: &str| conn.query_row(query, [], |row| row.get::<_, i64>(0));
    let commits = number("PRAGMA data_version").map_err(describe)?;
    let file = number("SELECT id FROM usage_database").unwrap_or(0);
    let same = |before: &&Version| before.commits == commits && before.content.file == file;
    let usage = match before.filter(same) {
        Some(before) => before.content.usage,
        None => match number("SELECT value FROM usage_revision") {
            Ok(usage) => usage,
            // 看板還沒更新到會記錄變更的版本，改用較粗略的方式判斷。
            Err(_) => number(
                "SELECT COUNT(*) + MAX(id) + CAST(TOTAL(delta_total) AS INTEGER) FROM usage_entries",
            )
            .map_err(describe)?,
        },
    };
    crate::prices::feed::reload();
    Ok(Version {
        commits,
        content: Content {
            usage,
            file,
            prices: crate::prices::current().book().revision,
            own_prices: crate::config::read_config_file()
                .ok()
                .flatten()
                .map(|(_, text)| text),
        },
    })
}

pub fn daily(
    conn: &Connection,
    date: &str,
    assistant: &str,
    scope: &DeviceScope,
) -> Result<Option<UsageDetailsResponse>, String> {
    let rows = db::get_usage_entries_by_date_in_scope(conn, date, assistant, scope)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let pricing_rules = Pricing::load();
    let (summary, sessions, raw_entries, models) = aggregate_usage_details(&rows, &pricing_rules);
    let devices = usage_by_device(
        rows.iter()
            .map(|row| (&row.record.entry, row.assistant_type.as_str())),
        &pricing_rules,
    );
    Ok(Some(UsageDetailsResponse {
        date: date.to_string(),
        home_dir: dirs::home_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        summary,
        sessions,
        raw_entries,
        models,
        devices,
    }))
}

/// 有資料的 UTC 日期，由新到舊。
pub fn dates(
    conn: &Connection,
    assistant: &str,
    scope: &DeviceScope,
) -> Result<Vec<String>, String> {
    db::get_available_dates_in_scope(conn, assistant, scope)
}

/// 當天哪些會話的使用者提示詞包含 `query`，不分大小寫。
///
/// 要逐一讀取對話檔案，可能很久。`stop` 回傳 `true` 時提早結束，結果不完整。
pub fn search_prompts(
    conn: &Connection,
    date: &str,
    assistant: &str,
    scope: &DeviceScope,
    query: &str,
    stop: &dyn Fn() -> bool,
) -> Result<SessionSearchResponse, String> {
    let query = query.trim().to_lowercase();
    session_search::search_user_prompts(conn, assistant, date, &query, scope, stop)
}

/// 有資料的月份，由新到舊。
pub fn months(
    conn: &Connection,
    assistant: &str,
    scope: &DeviceScope,
) -> Result<Vec<String>, String> {
    db::get_available_months(conn, assistant, scope)
}

pub fn monthly(
    conn: &Connection,
    year_month: &str,
    assistant: &str,
    scope: &DeviceScope,
) -> Result<Option<MonthlyDetailsResponse>, String> {
    let entries = db::get_usage_entries_by_month(conn, year_month, assistant, scope)?;
    Ok(by_day(year_month.to_string(), &entries))
}

/// 月報、年報或區間報表中某一列模型的所有會話，由新到舊。
pub fn model_sessions(
    conn: &Connection,
    period: &str,
    assistant: &str,
    scope: &DeviceScope,
    model: &str,
    mode: Option<&str>,
) -> Result<Vec<ModelSessionDetail>, String> {
    handlers::monthly::model_sessions(conn, period, assistant, scope, model, mode)
}

/// `start` 與 `end` 都包含在內，格式必須先由呼叫端驗證。
pub fn range(
    conn: &Connection,
    start: &str,
    end: &str,
    assistant: &str,
    scope: &DeviceScope,
) -> Result<Option<MonthlyDetailsResponse>, String> {
    let entries = db::get_usage_entries_by_range(conn, start, end, assistant, scope)?;
    Ok(by_day(format!("{start}~{end}"), &entries))
}

fn by_day(period: String, entries: &[DatedUsageEntry]) -> Option<MonthlyDetailsResponse> {
    if entries.is_empty() {
        return None;
    }
    let pricing_rules = Pricing::load();
    let report = build_period_report(entries, str::to_string, &pricing_rules);
    Some(MonthlyDetailsResponse {
        year_month: period,
        summary: report.summary,
        daily_breakdown: report
            .breakdown
            .into_iter()
            .map(|item| MonthlyDailyBreakdown {
                date: item.label,
                total_tokens: item.usage.total_tokens,
                total_input_tokens: item.usage.input_tokens,
                total_output_tokens: item.usage.output_tokens,
                total_cache_read_tokens: item.usage.cache_read_tokens,
                total_reasoning_tokens: item.usage.reasoning_tokens,
                sessions_count: item.sessions_count,
                cost_usd: item.usage.cost_usd,
                estimated_cost_usd: item.usage.estimated_cost_usd,
                unpriced_tokens: item.usage.unpriced_tokens,
                agents: item.agents,
            })
            .collect(),
        projects: report.projects,
        models: report.models,
        agent_breakdown: report.agent_breakdown,
        devices: usage_by_device(dated_entries(entries), &pricing_rules),
    })
}

/// 有資料的年份，由新到舊。
pub fn years(
    conn: &Connection,
    assistant: &str,
    scope: &DeviceScope,
) -> Result<Vec<String>, String> {
    db::get_available_years(conn, assistant, scope)
}

pub fn yearly(
    conn: &Connection,
    year: &str,
    assistant: &str,
    scope: &DeviceScope,
) -> Result<Option<YearlyDetailsResponse>, String> {
    let entries = db::get_usage_entries_by_year(conn, year, assistant, scope)?;
    if entries.is_empty() {
        return Ok(None);
    }
    let pricing_rules = Pricing::load();
    let report = build_period_report(
        &entries,
        |date| date.get(..7).unwrap_or("Unknown").to_string(),
        &pricing_rules,
    );
    Ok(Some(YearlyDetailsResponse {
        year: year.to_string(),
        summary: report.summary,
        monthly_breakdown: report
            .breakdown
            .into_iter()
            .map(|item| YearlyMonthlyBreakdown {
                month: item.label,
                total_tokens: item.usage.total_tokens,
                total_input_tokens: item.usage.input_tokens,
                total_output_tokens: item.usage.output_tokens,
                total_cache_read_tokens: item.usage.cache_read_tokens,
                total_reasoning_tokens: item.usage.reasoning_tokens,
                sessions_count: item.sessions_count,
                cost_usd: item.usage.cost_usd,
                estimated_cost_usd: item.usage.estimated_cost_usd,
                unpriced_tokens: item.usage.unpriced_tokens,
                agents: item.agents,
            })
            .collect(),
        projects: report.projects,
        models: report.models,
        agent_breakdown: report.agent_breakdown,
        devices: usage_by_device(dated_entries(&entries), &pricing_rules),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_report_turns_span_rollouts_without_changing_export_keys() {
        let conn = Connection::open_in_memory().unwrap();
        db::init_db(&conn).unwrap();
        let date = "2026-12-31";
        // 同一段分別以原檔與壓縮檔出現，最後一段只有同步快照保留的識別。
        for (n, turn, segment, path) in [
            (1, 1, "a", Some("rollout-a.jsonl")),
            (2, 2, "a", Some("rollout-a.jsonl.zst")),
            (3, 1, "b", None),
            (4, 2, "b", None),
        ] {
            conn.execute(
                "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id,
                    turn_no, source_kind, model, delta_input, delta_output, delta_total,
                    usage_identity, transcript_path)
                 VALUES ('codex', ?1, ?2, 'continued', ?3, 'codex-cli', 'gpt-5.6-sol', 10, 2, 12, ?4, ?5)",
                rusqlite::params![format!("{date}T12:00:0{n}Z"), date, turn, format!("rollout=rollout-{segment}"), path],
            ).unwrap();
        }
        let report = daily(&conn, date, "codex", &DeviceScope::Local)
            .unwrap()
            .unwrap();
        assert_eq!(report.sessions[0].max_turn_no, 4);
        assert_eq!(report.summary.total_tokens, 48);
        let turns: Vec<_> = report.raw_entries.iter().map(|r| r.entry.turn_no).collect();
        assert_eq!(turns, [1, 2, 3, 4]);
        for period in [date, "2026-12", "2026", "2026-12-30~2027-01-01"] {
            let sessions = model_sessions(
                &conn,
                period,
                "codex",
                &DeviceScope::All,
                "gpt-5.6-sol",
                None,
            )
            .unwrap();
            assert_eq!(sessions[0].max_turn_no, 4, "{period}");
            assert_eq!(sessions[0].total_tokens, 48);
        }
        let rows = db::export_usage_day_entries(&conn, "codex", date).unwrap();
        let turns: Vec<_> = rows.iter().map(|r| r.entry.turn_no).collect();
        assert_eq!(turns, [1, 2, 1, 2]);
    }

    #[test]
    fn only_new_usage_changes_the_version() {
        let path = std::env::temp_dir().join(format!("tui-version-{}.db", uuid::Uuid::now_v7()));
        let writer = Connection::open(&path).unwrap();
        crate::db::init_db(&writer).unwrap();
        let reader = Connection::open(&path).unwrap();
        let add = |id: &str| {
            writer
                .execute(
                    "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id,
                        turn_no, source_kind, model, delta_input, delta_output, delta_total)
                     VALUES ('codex', '', '2026-12-01', ?1, 1, 'legacy', 'm', 5, 0, 5)",
                    [id],
                )
                .unwrap();
        };
        add("a");
        let first = version(&reader, None).unwrap();
        // 看板經常只更新同步進度，那不算新的用量。
        writer
            .execute("INSERT INTO sync_state VALUES ('x', 1, 1)", [])
            .unwrap();
        let second = version(&reader, Some(&first)).unwrap();
        assert!(second.is_same(&first) && second.commits != first.commits);
        // 重新匯入後 Token 相同，內容仍可能不同。
        writer.execute("DELETE FROM usage_entries", []).unwrap();
        add("b");
        add("c");
        writer
            .execute("DELETE FROM usage_entries WHERE session_id = 'b'", [])
            .unwrap();
        let third = version(&reader, Some(&second)).unwrap();
        assert!(!third.is_same(&second));
        // Token 都相同，只有補上模型、更正目錄或日期，也要更新畫面。
        let mut last = third;
        for (change, is_new) in [
            ("UPDATE usage_entries SET model = 'known'", true),
            ("UPDATE usage_entries SET cwd = '/work'", true),
            ("UPDATE usage_entries SET cwd = '/work'", false),
            ("UPDATE usage_entries SET reported_cost_usd = 0.5", true),
            ("UPDATE usage_entries SET date = '2026-12-02'", true),
            (
                "INSERT INTO sync_devices VALUES ('d', 'Office', 'macos', '1', '2026-12-01')",
                true,
            ),
            ("UPDATE sync_devices SET name = 'Home'", true),
            ("UPDATE sync_state SET last_synced_size = 2", false),
        ] {
            writer.execute(change, []).unwrap();
            let next = version(&reader, Some(&last)).unwrap();
            assert_eq!(!next.is_same(&last), is_new, "{change}");
            last = next;
        }
        // Windows 不能刪除還開著的檔案。
        drop((reader, writer));
        std::fs::remove_file(path).unwrap();
    }
}
