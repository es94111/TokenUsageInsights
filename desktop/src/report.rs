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
        auto::{AutoSyncStatus, saved_status},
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
    /// 開始與結束的 UTC 日期，都包含在內。
    Range(NaiveDate, NaiveDate),
}

/// 區間最長的天數，和網頁相同。
const LONGEST: i64 = 366;

impl Period {
    pub fn is_day(&self) -> bool {
        matches!(self, Self::Day(_))
    }

    pub fn is_year(&self) -> bool {
        matches!(self, Self::Year(_))
    }

    /// 開始晚於結束，或超過 366 天時沒有。
    pub fn range(start: NaiveDate, end: NaiveDate) -> Option<Self> {
        let days = (end - start).num_days();
        (0..LONGEST)
            .contains(&days)
            .then_some(Self::Range(start, end))
    }

    /// 本週是 0，上週是 -1；週一開始，週日結束。
    pub fn week(offset: i32) -> Self {
        let today = time::today();
        let monday = -(today.weekday().num_days_from_monday() as i32) + offset * 7;
        let day = |by| time::shift(today, by).unwrap_or(today);
        Self::Range(day(monday), day(monday + 6))
    }

    /// 最近幾週，今天是最後一天。
    pub fn weeks(count: i32) -> Self {
        let today = time::today();
        let start = time::shift(today, 1 - count * 7).unwrap_or(today);
        Self::Range(start, today)
    }

    pub fn is_range(&self) -> bool {
        matches!(self, Self::Range(..))
    }

    /// `2026-12-23`、`2026-12`、`2026` 或 `2026-12-14~2026-12-23`；還不知道是哪一天時沒有。
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Day(day) => day.map(|day| day.to_string()),
            Self::Month(text) | Self::Year(text) => text.clone(),
            Self::Range(start, end) => Some(format!("{start}~{end}")),
        }
    }

    /// 往前或往後幾天、幾個月或幾年。區間依自己的天數整段移動。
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
            Self::Range(start, end) => {
                let days = i32::try_from((*end - *start).num_days()).ok()? + 1;
                let day = |day| time::shift(day, by * days);
                Some(Self::Range(day(*start)?, day(*end)?))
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
    /// 自訂區間，內容和月報相同，只有文字不同。
    pub ranged: bool,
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
    /// 沒有開啟自動同步時是 `None`。
    pub sync: Option<AutoSyncStatus>,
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
                ranged: self.query.period.is_range(),
                summary: &report.summary,
                parts: report.daily_breakdown.iter().map(Part::from).collect(),
                projects: &report.projects,
                models: &report.models,
                agents: &report.agent_breakdown,
            },
            Body::Year(report) => Overview {
                yearly: true,
                ranged: false,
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
    let sync = saved_status(conn);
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
        Period::Range(start, end) => {
            let known = reports::dates(conn, agent, device)?;
            let (from, to) = (start.to_string(), end.to_string());
            let report = reports::range(conn, &from, &to, agent, device)?;
            (known, query.period.clone(), report.map(Body::Month))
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
        sync,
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

    #[test]
    fn ranges_move_by_their_own_length() {
        let day = |text| time::date(text).unwrap();
        let range = |start, end| Period::range(day(start), day(end));
        let ten = range("2026-12-14", "2026-12-23").unwrap();
        assert_eq!(ten.shift(-1), range("2026-12-04", "2026-12-13"));
        assert_eq!(ten.shift(1), range("2026-12-24", "2027-01-02"));
        assert_eq!(ten.text().unwrap(), "2026-12-14~2026-12-23");
        // 最長 366 天，開始不可以晚於結束。
        assert!(range("2026-01-01", "2027-01-01").is_some());
        assert_eq!(range("2026-01-01", "2027-01-02"), None);
        assert_eq!(range("2026-01-02", "2026-01-01"), None);
        // 2026-12-27 是週日，仍屬於 12-21 開始的那一週。
        time::set_clock(|| "2026-12-27T23:00:00Z".parse().unwrap());
        assert_eq!(Some(Period::week(0)), range("2026-12-21", "2026-12-27"));
        assert_eq!(Some(Period::week(-1)), range("2026-12-14", "2026-12-20"));
        assert_eq!(Some(Period::weeks(2)), range("2026-12-14", "2026-12-27"));
    }
}
