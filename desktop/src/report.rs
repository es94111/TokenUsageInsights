//! 每日、每月與每年報表需要的查詢，都在讀取執行緒上執行。

use crate::{agents, calc::time};
use chrono::{Datelike as _, Local, NaiveDate};
use std::collections::BTreeMap;
use token_usage_insights::{
    handlers::{
        ModelSessionDetail, MonthlyDailyBreakdown, MonthlyDetailsResponse, UsageDetailsResponse,
        YearlyDetailsResponse, YearlyMonthlyBreakdown,
    },
    reader::Connection,
    reporting::{
        AgentBreakdown, AgentPeriodUsage, DaySummary, MonthlyModelSummary, MonthlyProjectSummary,
    },
    reports,
    sync::{
        DeviceScope,
        report::{DeviceInfo, DeviceUsage, list_devices},
    },
};

/// 要看的期間。`None` 代表最近一個有資料的日期、月份或年份。
#[derive(Clone, Debug, PartialEq)]
pub enum Period {
    /// UTC 日期。
    Day(Option<NaiveDate>),
    Month(Option<String>),
    Year(Option<String>),
}

impl Period {
    pub fn is_day(&self) -> bool {
        matches!(self, Self::Day(_))
    }

    pub fn is_year(&self) -> bool {
        matches!(self, Self::Year(_))
    }

    /// `2026-12-23`、`2026-12` 或 `2026`；還不知道是哪一天時沒有。
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Day(day) => day.map(|day| day.to_string()),
            Self::Month(text) | Self::Year(text) => text.clone(),
        }
    }

    /// 往前或往後幾天、幾個月或幾年。
    pub fn shift(&self, by: i32) -> Option<Self> {
        match self {
            Self::Day(day) => time::shift((*day)?, by).map(|day| Self::Day(Some(day))),
            Self::Month(month) => {
                shift_month(month.as_deref()?, by).map(|month| Self::Month(Some(month)))
            }
            Self::Year(year) => {
                let year = year.as_deref()?.parse::<i32>().ok()? + by;
                (1..=9999)
                    .contains(&year)
                    .then(|| Self::Year(Some(format!("{year:04}"))))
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
    Year(YearlyDetailsResponse),
}

impl Body {
    pub fn devices(&self) -> &[DeviceUsage] {
        match self {
            Self::Day(report) => &report.devices,
            Self::Month(report) => &report.devices,
            Self::Year(report) => &report.devices,
        }
    }
}

/// 月報的某一天，或年報的某一個月。
pub struct Part<'a> {
    /// `2026-12-23` 或 `2026-12`。
    pub period: &'a str,
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache: u64,
    pub reasoning: u64,
    pub sessions: usize,
    pub cost: f64,
    /// `cost` 之中只能推估的部分。
    pub estimated: f64,
    pub unpriced: u64,
    pub agents: &'a BTreeMap<String, AgentPeriodUsage>,
}

impl<'a> From<&'a MonthlyDailyBreakdown> for Part<'a> {
    fn from(day: &'a MonthlyDailyBreakdown) -> Self {
        Self {
            period: &day.date,
            tokens: day.total_tokens,
            input: day.total_input_tokens,
            output: day.total_output_tokens,
            cache: day.total_cache_read_tokens,
            reasoning: day.total_reasoning_tokens,
            sessions: day.sessions_count,
            cost: day.cost_usd,
            estimated: day.estimated_cost_usd,
            unpriced: day.unpriced_tokens,
            agents: &day.agents,
        }
    }
}

impl<'a> From<&'a YearlyMonthlyBreakdown> for Part<'a> {
    fn from(month: &'a YearlyMonthlyBreakdown) -> Self {
        Self {
            period: &month.month,
            tokens: month.total_tokens,
            input: month.total_input_tokens,
            output: month.total_output_tokens,
            cache: month.total_cache_read_tokens,
            reasoning: month.total_reasoning_tokens,
            sessions: month.sessions_count,
            cost: month.cost_usd,
            estimated: month.estimated_cost_usd,
            unpriced: month.unpriced_tokens,
            agents: &month.agents,
        }
    }
}

/// 月報與年報共同的內容，兩者的版面幾乎相同。
pub struct Overview<'a> {
    pub yearly: bool,
    pub summary: &'a DaySummary,
    pub parts: Vec<Part<'a>>,
    pub projects: &'a [MonthlyProjectSummary],
    pub models: &'a [MonthlyModelSummary],
    pub agents: &'a BTreeMap<String, AgentBreakdown>,
}

/// 一次查詢的完整結果。
pub struct Page {
    /// 實際顯示的範圍，日期、月份或年份已經決定。
    pub query: Query,
    /// 有資料的日期、月份或年份，由新到舊。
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

    /// 月報或年報的內容。
    pub fn overview(&self) -> Option<Overview<'_>> {
        Some(match self.body.as_ref()? {
            Body::Day(_) => return None,
            Body::Month(report) => Overview {
                yearly: false,
                summary: &report.summary,
                parts: report.daily_breakdown.iter().map(Part::from).collect(),
                projects: &report.projects,
                models: &report.models,
                agents: &report.agent_breakdown,
            },
            Body::Year(report) => Overview {
                yearly: true,
                summary: &report.summary,
                parts: report.monthly_breakdown.iter().map(Part::from).collect(),
                projects: &report.projects,
                models: &report.models,
                agents: &report.agent_breakdown,
            },
        })
    }
}

pub fn load(conn: &Connection, query: &Query) -> Result<Page, String> {
    let (agent, device) = (&query.agent, &query.device);
    let devices = list_devices(conn)?;
    let (known, period, body) = match &query.period {
        Period::Day(day) => {
            let known = reports::dates(conn, agent, device)?;
            // 記錄檔的日期可能是 `unknown`，開啟時略過，但仍留在選單裡。
            let latest = || known.iter().find_map(|day| time::date(day));
            let day = day.or_else(latest);
            let report = match day {
                Some(day) => reports::daily(conn, &day.to_string(), agent, device)?,
                None => None,
            };
            (known, Period::Day(day), report.map(Body::Day))
        }
        Period::Month(month) => {
            let known = reports::months(conn, agent, device)?;
            let latest = || known.iter().find(|month| is_month(month)).or(known.first());
            let month = month.clone().or_else(|| latest().cloned());
            let report = match &month {
                Some(month) => reports::monthly(conn, month, agent, device)?,
                None => None,
            };
            (known, Period::Month(month), report.map(Body::Month))
        }
        Period::Year(year) => {
            let known = reports::years(conn, agent, device)?;
            let latest = || known.iter().find(|year| is_year(year)).or(known.first());
            let year = year.clone().or_else(|| latest().cloned());
            let report = match &year {
                Some(year) => reports::yearly(conn, year, agent, device)?,
                None => None,
            };
            (known, Period::Year(year), report.map(Body::Year))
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

/// 格式是 `2026-12` 而且真的有這個月。
pub fn is_month(text: &str) -> bool {
    shift_month(text, 0).is_some_and(|month| month == text)
}

fn is_year(text: &str) -> bool {
    text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit())
}

/// 這台電腦的時區現在是哪個月或哪一年。
pub fn this_month() -> String {
    now("%Y-%m")
}

pub fn this_year() -> String {
    now("%Y")
}

fn now(format: &str) -> String {
    time::now().with_timezone(&Local).format(format).to_string()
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
        assert!(is_month("2026-12") && !is_month("2026-13") && !is_month("2026"));
        let day = |text| Period::Day(time::date(text));
        assert_eq!(day("2026-12-31").shift(1), Some(day("2027-01-01")));
        assert_eq!(Period::Day(None).shift(1), None);
        let year = |text: &str| Period::Year(Some(text.into()));
        assert_eq!(year("2026").shift(-1), Some(year("2025")));
        assert_eq!(year("9999").shift(1), None);
        assert_eq!(year("soon").shift(1), None);
    }
}
