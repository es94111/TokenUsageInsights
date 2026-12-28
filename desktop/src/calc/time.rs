//! 記錄檔的時間與日期。沒有寫時區的時間是 UTC。

use crate::i18n::Lang;
use chrono::{DateTime, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Utc};
use std::cell::Cell;

type Clock = fn() -> DateTime<Utc>;

thread_local! {
    static CLOCK: Cell<Clock> = const { Cell::new(Utc::now) };
}

pub fn now() -> DateTime<Utc> {
    CLOCK.get()()
}

/// 換掉這條執行緒的時鐘，讓測試與截圖不受執行當天影響。
pub fn set_clock(clock: Clock) {
    CLOCK.set(clock);
}

pub fn parse(timestamp: &str) -> Option<DateTime<Utc>> {
    let text = timestamp.trim();
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(time.to_utc());
    }
    // 少見的寫法：沒有秒數、時差沒有冒號、結尾是 `UTC`。
    let bare = ["UTC", "Z", "z"]
        .iter()
        .find_map(|end| text.strip_suffix(end));
    let text = bare.unwrap_or(text).trim_end().replacen(' ', "T", 1);
    ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|format| {
            let zoned = || DateTime::parse_from_str(&text, &format!("{format}%z")).ok();
            let plain = NaiveDateTime::parse_from_str(&text, format).ok();
            plain
                .map(|time| time.and_utc())
                .or_else(|| zoned().map(|time| time.to_utc()))
        })
}

/// 轉成這台電腦的時間。
pub fn local(timestamp: &str, format: &str) -> Option<String> {
    Some(show(parse(timestamp)?, format))
}

/// 日期的寫法，和瀏覽器各語言的習慣相同。
fn day_format(language: Lang) -> &'static str {
    match language {
        Lang::En => "%m/%d/%Y",
        Lang::Ko => "%Y. %m. %d.",
        _ => "%Y/%m/%d",
    }
}

pub fn moment(timestamp: &str, language: Lang) -> Option<String> {
    local(timestamp, &format!("{} %H:%M:%S", day_format(language)))
}

/// 只到分鐘。
pub fn short_moment(time: DateTime<Utc>, language: Lang) -> String {
    show(time, &format!("{} %H:%M", day_format(language)))
}

fn show(time: DateTime<Utc>, format: &str) -> String {
    time.with_timezone(&Local).format(format).to_string()
}

/// 一天中的第幾分鐘（UTC）。
pub fn minute(timestamp: &str) -> Option<u32> {
    let time = parse(timestamp)?;
    let since = time.time() - NaiveTime::MIN;
    u32::try_from(since.num_minutes()).ok()
}

pub fn date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

/// 某個 UTC 日開始後的第幾分鐘。
pub fn at(day: NaiveDate, minutes: u32) -> DateTime<Utc> {
    day.and_time(NaiveTime::MIN).and_utc() + TimeDelta::minutes(minutes.into())
}

pub fn at_local(day: NaiveDate, minutes: u32, format: &str) -> String {
    show(at(day, minutes), format)
}

pub fn today() -> NaiveDate {
    now().date_naive()
}

pub fn shift(day: NaiveDate, by: i32) -> Option<NaiveDate> {
    let days = Days::new(by.unsigned_abs().into());
    if by < 0 {
        day.checked_sub_days(days)
    } else {
        day.checked_add_days(days)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_without_a_zone_are_utc() {
        let zoned = local("2026-12-02T03:04:05Z", "%F %T").unwrap();
        assert_eq!(local("2026-12-02 03:04:05", "%F %T"), Some(zoned));
        assert_eq!(local("soon", "%T"), None);
        assert_eq!(minute("2026-12-02 03:04:59.9"), Some(184));
        assert_eq!(minute("2026-12-02T03:04:05+08:00"), Some(19 * 60 + 4));
        for (text, expected) in [
            ("2026-12-02T01:30Z", 90),
            ("2026-12-02 01:30", 90),
            ("2026-12-02T09:30:00+0800", 90),
            ("2026-12-02T01:30:00 UTC", 90),
            ("2026-12-02T01:30:00z", 90),
        ] {
            assert_eq!(minute(text), Some(expected), "{text}");
        }
        assert_eq!(minute("2026-12-02T99:99:99Z"), None);
    }

    #[test]
    fn days_cross_months() {
        let day = date("2026-03-01").unwrap();
        assert_eq!(shift(day, -1), date("2026-02-28"));
        assert_eq!(shift(day, 31), date("2026-04-01"));
        assert_eq!(date("2026-13-01"), None);
    }
}
