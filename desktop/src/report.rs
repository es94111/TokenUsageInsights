//! 月報需要的查詢，都在讀取執行緒上執行。

use crate::agents;
use chrono::{DateTime, Datelike as _, Local, NaiveDate, NaiveDateTime};
use token_usage_insights::{
    handlers::{ModelSessionDetail, MonthlyDetailsResponse},
    reader::Connection,
    reports,
    sync::{
        DeviceScope,
        report::{DeviceInfo, list_devices},
    },
};

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub agent: String,
    /// `None` 代表最近一個有資料的月份。
    pub month: Option<String>,
    pub device: DeviceScope,
}

/// 一次查詢的完整結果。
pub struct Page {
    /// 實際顯示的範圍，月份已經決定。
    pub query: Query,
    /// 有資料的月份，由新到舊。
    pub months: Vec<String>,
    pub report: Option<MonthlyDetailsResponse>,
    /// 沒有其他電腦的資料時是空的。
    pub devices: Vec<DeviceInfo>,
}

pub fn load(conn: &Connection, query: &Query) -> Result<Page, String> {
    let devices = list_devices(conn)?;
    let months = reports::months(conn, &query.agent, &query.device)?;
    let month = query.month.clone().or_else(|| months.first().cloned());
    let report = match &month {
        Some(month) => reports::monthly(conn, month, &query.agent, &query.device)?,
        None => None,
    };
    Ok(Page {
        query: Query {
            month,
            ..query.clone()
        },
        months,
        report,
        devices,
    })
}

/// 模型那一列展開後的會話。
pub fn sessions(
    conn: &Connection,
    query: &Query,
    model: &str,
    mode: Option<&str>,
) -> Result<Vec<ModelSessionDetail>, String> {
    let month = query.month.as_deref().unwrap_or_default();
    reports::model_sessions(conn, month, &query.agent, &query.device, model, mode)
}

pub fn is_all(agent: &str) -> bool {
    agent == agents::ALL
}

/// 往前或往後數個月。
pub fn shift(month: &str, by: i32) -> Option<String> {
    let first = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()?;
    let months = first.year() * 12 + first.month0() as i32 + by;
    Some(format!(
        "{:04}-{:02}",
        months.div_euclid(12),
        months.rem_euclid(12) + 1
    ))
}

pub fn this_month() -> String {
    Local::now().format("%Y-%m").to_string()
}

/// 記錄檔的時間轉成這台電腦的時間。沒有時區的寫法是 UTC。
pub fn local_time(timestamp: &str, format: &str) -> Option<String> {
    let text = timestamp.trim();
    let time = DateTime::parse_from_rfc3339(text)
        .map(|time| time.to_utc())
        .or_else(|_| {
            let text = text.replacen(' ', "T", 1);
            NaiveDateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M:%S%.f").map(|time| time.and_utc())
        })
        .ok()?;
    Some(time.with_timezone(&Local).format(format).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_cross_the_year() {
        assert_eq!(shift("2026-12", 1).unwrap(), "2027-01");
        assert_eq!(shift("2026-01", -1).unwrap(), "2025-12");
        assert_eq!(shift("2026-13", 1), None);
    }

    #[test]
    fn times_without_a_zone_are_utc() {
        let zoned = local_time("2026-12-02T03:04:05Z", "%F %T").unwrap();
        assert_eq!(local_time("2026-12-02 03:04:05", "%F %T"), Some(zoned));
        assert_eq!(local_time("soon", "%T"), None);
    }
}
