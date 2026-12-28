//! 每日與每月報表需要的查詢，都在讀取執行緒上執行。

use crate::{agents, calc::time};
use chrono::{Datelike as _, Local, NaiveDate};
use token_usage_insights::{
    handlers::{ModelSessionDetail, MonthlyDetailsResponse, UsageDetailsResponse},
    reader::Connection,
    reports,
    sync::{
        DeviceScope,
        report::{DeviceInfo, list_devices},
    },
};

/// 要看的期間。`None` 代表最近一個有資料的日期或月份。
#[derive(Clone, Debug, PartialEq)]
pub enum Period {
    /// UTC 日期。
    Day(Option<NaiveDate>),
    Month(Option<String>),
}

impl Period {
    pub fn is_day(&self) -> bool {
        matches!(self, Self::Day(_))
    }

    /// `2026-12-23` 或 `2026-12`；還不知道是哪一天時沒有。
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Day(day) => day.map(|day| day.to_string()),
            Self::Month(month) => month.clone(),
        }
    }

    /// 往前或往後幾天或幾個月。
    pub fn shift(&self, by: i32) -> Option<Self> {
        match self {
            Self::Day(day) => time::shift((*day)?, by).map(|day| Self::Day(Some(day))),
            Self::Month(month) => {
                shift_month(month.as_deref()?, by).map(|month| Self::Month(Some(month)))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub agent: String,
    pub period: Period,
    pub device: DeviceScope,
}

pub enum Body {
    Day(UsageDetailsResponse),
    Month(MonthlyDetailsResponse),
}

/// 一次查詢的完整結果。
pub struct Page {
    /// 實際顯示的範圍，日期或月份已經決定。
    pub query: Query,
    /// 有資料的日期或月份，由新到舊。
    pub known: Vec<String>,
    /// 這段期間沒有資料時是 `None`。
    pub body: Option<Body>,
    /// 沒有其他電腦的資料時是空的。
    pub devices: Vec<DeviceInfo>,
}

impl Page {
    pub fn day(&self) -> Option<&UsageDetailsResponse> {
        match &self.body {
            Some(Body::Day(report)) => Some(report),
            _ => None,
        }
    }

    pub fn month(&self) -> Option<&MonthlyDetailsResponse> {
        match &self.body {
            Some(Body::Month(report)) => Some(report),
            _ => None,
        }
    }
}

pub fn load(conn: &Connection, query: &Query) -> Result<Page, String> {
    let (agent, device) = (&query.agent, &query.device);
    let devices = list_devices(conn)?;
    let (known, period, body) = match &query.period {
        Period::Day(day) => {
            let known = reports::dates(conn, agent, device)?;
            let day = day.or_else(|| known.first().and_then(|day| time::date(day)));
            let report = match day {
                Some(day) => reports::daily(conn, &day.to_string(), agent, device)?,
                None => None,
            };
            (known, Period::Day(day), report.map(Body::Day))
        }
        Period::Month(month) => {
            let known = reports::months(conn, agent, device)?;
            let month = month.clone().or_else(|| known.first().cloned());
            let report = match &month {
                Some(month) => reports::monthly(conn, month, agent, device)?,
                None => None,
            };
            (known, Period::Month(month), report.map(Body::Month))
        }
    };
    Ok(Page {
        query: Query {
            period,
            ..query.clone()
        },
        known,
        body,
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
    let period = query.period.text().unwrap_or_default();
    reports::model_sessions(conn, &period, &query.agent, &query.device, model, mode)
}

pub fn is_all(agent: &str) -> bool {
    agent == agents::ALL
}

fn shift_month(month: &str, by: i32) -> Option<String> {
    let first = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()?;
    let months = first.year() * 12 + first.month0() as i32 + by;
    Some(format!(
        "{:04}-{:02}",
        months.div_euclid(12),
        months.rem_euclid(12) + 1
    ))
}

pub fn this_month() -> String {
    let now = time::now().with_timezone(&Local);
    now.format("%Y-%m").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_cross_the_year() {
        let month = |text: &str| Period::Month(Some(text.into()));
        assert_eq!(month("2026-12").shift(1), Some(month("2027-01")));
        assert_eq!(month("2026-01").shift(-1), Some(month("2025-12")));
        assert_eq!(month("2026-13").shift(1), None);
        let day = |text| Period::Day(time::date(text));
        assert_eq!(day("2026-12-31").shift(1), Some(day("2027-01-01")));
        assert_eq!(Period::Day(None).shift(1), None);
    }
}
