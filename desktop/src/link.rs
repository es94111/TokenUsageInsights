//! 指定報表的網址，格式和網頁相同，兩邊可以互相開啟：
//! `http://localhost:3003/?agent=claude&tab=daily&date=2026-12-23&dir=~/work&chart=trend`

use crate::{agents, calc::time, report::Period};
use chrono::NaiveDate;
use token_usage_insights::{
    handlers::normalize_assistant_name,
    sync::{DeviceScope, device},
};
use url::form_urlencoded;

/// 之後打包成 App 時使用的網址開頭。
pub const SCHEME: &str = "token-usage-insights";

/// 沒有寫明的部分保持目前的樣子；但寫明了要看哪一份報表時，沒寫的目錄代表全部。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub agent: Option<String>,
    pub tab: Option<Tab>,
    /// 日期、月份或年份，依報表取需要的部分。
    pub date: Option<String>,
    pub device: Option<DeviceScope>,
    pub folder: Option<String>,
    /// 日報顯示會話趨勢，否則是 K 線。
    pub trend: Option<bool>,
    /// 區間報表的開始與結束。
    pub range: Option<(NaiveDate, NaiveDate)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Day,
    Month,
    Year,
    Range,
}

impl Link {
    /// 不是報表網址時回傳 `None`。只讀取參數，不會連線。
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.contains(char::is_whitespace) {
            return None;
        }
        let (place, query) = text.split_once('?')?;
        if !place.is_empty() && !is_ours(place) {
            return None;
        }
        let query = query.split('#').next().unwrap_or(query);
        let mut link = Self::default();
        let (mut start, mut end) = (None, None);
        for (key, value) in form_urlencoded::parse(query.as_bytes()) {
            let value = value.trim();
            match &*key {
                "agent" => {
                    let id = normalize_assistant_name(value);
                    let known = id == agents::ALL || agents::ids().any(|known| known == id);
                    link.agent = known.then_some(id);
                }
                "tab" => {
                    link.tab = match value {
                        "daily" => Some(Tab::Day),
                        "monthly" => Some(Tab::Month),
                        "yearly" => Some(Tab::Year),
                        "range" => Some(Tab::Range),
                        _ => None,
                    }
                }
                "date" => link.date = is_date(value).then(|| value.to_string()),
                "device" => {
                    let own = device::load().ok().flatten().map(|own| own.id);
                    link.device = DeviceScope::parse(Some(value), own.as_deref()).ok();
                }
                "start" => start = time::date(value),
                "end" => end = time::date(value),
                "dir" => link.folder = (!value.is_empty()).then(|| value.to_string()),
                "chart" => {
                    link.trend = match value.to_ascii_lowercase().as_str() {
                        "trend" => Some(true),
                        "kline" => Some(false),
                        _ => None,
                    }
                }
                _ => {}
            }
        }
        link.range = start.zip(end);
        (link != Self::default()).then_some(link)
    }

    /// 要看的期間。日期不夠完整時看最近一個有資料的。
    pub fn period(&self, tab: Tab) -> Period {
        let date = self.date.as_deref();
        let part = |length: usize| date.and_then(|date| date.get(..length)).map(str::to_string);
        match tab {
            Tab::Month => Period::Month(part(7)),
            Tab::Year => Period::Year(part(4)),
            Tab::Day => Period::Day(date.and_then(time::date)),
            // 沒有寫明或不正確時看本週，和網頁相同。
            Tab::Range => (self.range)
                .and_then(|(start, end)| Period::range(start, end))
                .unwrap_or(Period::week(0)),
        }
    }

    /// 可以貼到瀏覽器，也可以貼回面板。
    pub fn url(&self) -> String {
        let mut query = form_urlencoded::Serializer::new(String::new());
        let mut add = |key, value: Option<&str>| {
            if let Some(value) = value {
                query.append_pair(key, value);
            }
        };
        add("agent", self.agent.as_deref());
        let tab = self.tab.map(|tab| match tab {
            Tab::Day => "daily",
            Tab::Month => "monthly",
            Tab::Year => "yearly",
            Tab::Range => "range",
        });
        add("tab", tab);
        let device = self.device.as_ref().map(|device| match device {
            DeviceScope::All => "all",
            DeviceScope::Local => "local",
            DeviceScope::Remote(id) => id.as_str(),
        });
        add("device", device);
        add("date", self.date.as_deref());
        let range = self.range;
        let range = range.map(|(start, end)| (start.to_string(), end.to_string()));
        if let Some((start, end)) = &range {
            add("start", Some(start));
            add("end", Some(end));
        }
        add("dir", self.folder.as_deref());
        let chart = self
            .trend
            .map(|trend| if trend { "trend" } else { "kline" });
        add("chart", chart);
        let port = std::env::var("PORT").ok();
        let port = port.and_then(|port| port.parse::<u16>().ok());
        let port = port.unwrap_or(3003);
        format!("http://localhost:{port}/?{}", query.finish())
    }
}

/// 看板只在這台電腦上，其他網站的網址不算。
fn is_ours(place: &str) -> bool {
    let place = place.to_ascii_lowercase();
    if place.starts_with(&format!("{SCHEME}:")) {
        return true;
    }
    let host = (place.strip_prefix("http://")).or_else(|| place.strip_prefix("https://"));
    let host = host.unwrap_or(&place);
    let host = host.split('/').next().unwrap_or(host);
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    ["localhost", "127.0.0.1", "[::1]"].contains(&name)
}

/// `2026`、`2026-12` 或 `2026-12-23`。
fn is_date(text: &str) -> bool {
    let whole = match text.len() {
        4 => format!("{text}-01-01"),
        7 => format!("{text}-01"),
        _ => text.to_string(),
    };
    time::date(&whole).is_some_and(|date| date.to_string() == whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_from_the_web_page_are_understood() {
        let web = "http://127.0.0.1:3003/?agent=claude-code&tab=daily&date=2026-12-23&dir=%7E%2Fmy+work&chart=trend#top";
        let link = Link::parse(web).unwrap();
        assert_eq!(link.agent.as_deref(), Some("claude"));
        assert_eq!(link.folder.as_deref(), Some("~/my work"));
        assert_eq!((link.tab, link.trend), (Some(Tab::Day), Some(true)));
        // 產生的網址讀回來要相同。
        assert_eq!(Link::parse(&link.url()), Some(link.clone()));
        for (tab, text) in [
            (Tab::Day, "2026-12-23"),
            (Tab::Month, "2026-12"),
            (Tab::Year, "2026"),
        ] {
            assert_eq!(link.period(tab).text().as_deref(), Some(text));
        }
        let range = Link::parse("?tab=range&start=2026-12-14&end=2026-12-23").unwrap();
        let ten = range.period(Tab::Range);
        assert_eq!(ten.text().unwrap(), "2026-12-14~2026-12-23");
        assert_eq!(Link::parse(&range.url()), Some(range));
        // 月報的網址沒有日期，改看日報時就看最新的一天。
        let month = Link::parse("?date=2026-12").unwrap();
        assert_eq!(month.period(Tab::Day), Period::Day(None));
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "",
            "hello",
            "https://example.com/?tab=daily",
            "http://localhost.example.com/?tab=daily",
            "http://localhost:3003/",
            "?agent=nobody&tab=weekly&date=2026-13-01&chart=pie",
            "?tab=daily and more",
        ] {
            assert_eq!(Link::parse(text), None, "{text}");
        }
        let odd = Link::parse("token-usage-insights://open?tab=yearly&date=2026-02-30").unwrap();
        assert_eq!((odd.tab, odd.date), (Some(Tab::Year), None));
    }
}
