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
