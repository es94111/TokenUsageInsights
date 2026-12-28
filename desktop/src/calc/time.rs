//! 記錄檔的時間與日期。沒有寫時區的時間是 UTC。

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
    DateTime::parse_from_rfc3339(text)
        .map(|time| time.to_utc())
        .or_else(|_| {
            let text = text.replacen(' ', "T", 1);
            NaiveDateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M:%S%.f").map(|time| time.and_utc())
        })
        .ok()
}

/// 轉成這台電腦的時間。
pub fn local(timestamp: &str, format: &str) -> Option<String> {
    Some(show(parse(timestamp)?, format))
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
    }

    #[test]
    fn days_cross_months() {
        let day = date("2026-03-01").unwrap();
        assert_eq!(shift(day, -1), date("2026-02-28"));
        assert_eq!(shift(day, 31), date("2026-04-01"));
        assert_eq!(date("2026-13-01"), None);
    }
}
