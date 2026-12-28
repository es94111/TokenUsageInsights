//! 單日 K 線的資料。規則和原版 `chart-utils.js` 相同。

use super::time;
use chrono::{DateTime, NaiveDate, Utc};
use std::cmp::Ordering;

pub const INTERVALS: [u32; 6] = [5, 15, 30, 60, 120, 240];
/// 移動平均的期數。
pub const PERIODS: usize = 5;
/// 一次最多顯示幾根。
pub const VISIBLE: usize = 24;
const DAY: u32 = 1440;

/// 一筆用量。三個部分加起來就是總量。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Use {
    pub minute: u32,
    pub input: u64,
    pub output: u64,
    pub cache: u64,
    pub cost: f64,
    /// `cost` 之中只能推估的部分。
    pub estimated: f64,
    /// 沒有官方價格的 Token。
    pub unpriced: u64,
}

impl Use {
    /// 各工具對輸入與快取的定義不同，以總量為準拆開。
    pub fn split(minute: u32, input: u64, output: u64, cache: u64, total: u64) -> Self {
        let total = if total > 0 {
            total
        } else {
            (input + output).max(cache + output)
        };
        let output = output.min(total);
        let cache = cache.min(total - output);
        Self {
            minute,
            input: total - output - cache,
            output,
            cache,
            ..Self::default()
        }
    }

    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache
    }
}

#[derive(Clone, Debug)]
pub struct Candle {
    /// 開始時間，以及完整的起訖時間，都是這台電腦的時區。
    pub label: String,
    pub start: String,
    pub end: String,
    pub used: Use,
    /// 到上一根為止，以及到這一根為止的累積量。
    pub open: u64,
    pub close: u64,
    /// 和前一根有用量的相比。
    pub trend: Ordering,
    pub change: Option<f64>,
    /// 是第幾根有用量的，用來錯開費用文字。
    pub active: usize,
    pub future: bool,
}

pub fn candles(uses: &[Use], minutes: u32, day: NaiveDate, now: DateTime<Utc>) -> Vec<Candle> {
    let count = DAY.div_ceil(minutes);
    let mut candles: Vec<Candle> = (0..count)
        .map(|ix| {
            let (start, end) = (ix * minutes, ((ix + 1) * minutes).min(DAY));
            Candle {
                label: time::at_local(day, start, "%H:%M"),
                start: time::at_local(day, start, "%m/%d %H:%M"),
                end: time::at_local(day, end, "%m/%d %H:%M"),
                used: Use::default(),
                open: 0,
                close: 0,
                trend: Ordering::Equal,
                change: None,
                active: 0,
                future: time::at(day, start) > now,
            }
        })
        .collect();
    for part in uses {
        let ix = (part.minute / minutes).min(count - 1);
        let candle = &mut candles[ix as usize];
        if !candle.future {
            candle.used.input += part.input;
            candle.used.output += part.output;
            candle.used.cache += part.cache;
            candle.used.cost += part.cost;
            candle.used.estimated += part.estimated;
            candle.used.unpriced += part.unpriced;
        }
    }
    let (mut sum, mut before, mut active) = (0, None, 0);
    for candle in &mut candles {
        let total = candle.used.total();
        candle.open = sum;
        sum += total;
        candle.close = sum;
        if total == 0 {
            continue;
        }
        if let Some(before) = before {
            candle.trend = total.cmp(&before);
            candle.change = Some((total as f64 - before as f64) / before as f64 * 100.0);
        }
        candle.active = active;
        active += 1;
        before = Some(total);
    }
    candles
}

/// 目前看得到哪幾根，`end` 也包含在內。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub start: usize,
    pub end: usize,
    /// 最多可以往後移到哪裡；0 代表全部都看得到。
    pub last: usize,
}

impl View {
    /// `start` 是 `None` 時停在最新的位置。
    pub fn new(candles: &[Candle], start: Option<usize>) -> Self {
        let count = candles.len();
        let seen = count.min(VISIBLE);
        let latest = (candles.iter().rposition(|candle| !candle.future)).unwrap_or(seen - 1);
        let last = (latest + 1).saturating_sub(seen);
        let start = start.unwrap_or(last).min(last);
        Self {
            start,
            end: (start + seen - 1).min(count - 1),
            last,
        }
    }

    pub fn count(&self) -> usize {
        self.end - self.start + 1
    }
}

/// 累積量的移動平均。只從第一根有用量的算到最後一根。
pub fn averages(candles: &[Candle]) -> Vec<Option<f64>> {
    let is_active = |candle: &Candle| candle.used.total() > 0;
    let mut values = vec![None; candles.len()];
    let first = candles.iter().position(is_active);
    let last = candles.iter().rposition(is_active);
    if let (Some(first), Some(last)) = (first, last) {
        for (ix, value) in values.iter_mut().enumerate().take(last + 1).skip(first) {
            let window = &candles[first.max((ix + 1).saturating_sub(PERIODS))..=ix];
            let sum: f64 = window.iter().map(|candle| candle.close as f64).sum();
            *value = Some(sum / window.len() as f64);
        }
    }
    values
}

/// 移動平均最後幾點的坡度。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slope {
    /// 最後一點是第幾根。
    pub at: usize,
    /// 每小時的 Token。
    pub rate: f64,
    /// 比前一點快或慢多少百分比。
    pub change: Option<f64>,
}

impl Slope {
    /// 只看 `start..=end` 之內的最後一點，但坡度會用到更早的點。
    pub fn new(values: &[Option<f64>], minutes: u32, start: usize, end: usize) -> Option<Self> {
        let at = (start..=end).rev().find(|&ix| values[ix].is_some())?;
        let rate = regression(&values[..=at], minutes)?;
        let before = (at > 0)
            .then(|| regression(&values[..at], minutes))
            .flatten();
        let change = before
            .filter(|before| before.abs() > 0.000_001)
            .map(|before| (rate - before) / before.abs() * 100.0);
        Some(Self { at, rate, change })
    }

    /// 加速、降溫或平穩。
    pub fn momentum(&self) -> Ordering {
        match self.change {
            Some(change) if change > 5.0 => Ordering::Greater,
            Some(change) if change < -5.0 => Ordering::Less,
            _ => Ordering::Equal,
        }
    }
}

fn regression(values: &[Option<f64>], minutes: u32) -> Option<f64> {
    let points = values.iter().enumerate().rev();
    let mut points: Vec<(f64, f64)> = points
        .filter_map(|(ix, value)| Some((ix as f64 * f64::from(minutes) / 60.0, (*value)?)))
        .take(PERIODS)
        .collect();
    points.reverse();
    if points.len() < 2 {
        return None;
    }
    let count = points.len() as f64;
    let origin = points[0].0;
    let mean_x = points.iter().map(|point| point.0 - origin).sum::<f64>() / count;
    let mean_y = points.iter().map(|point| point.1).sum::<f64>() / count;
    let (mut up, mut down) = (0.0, 0.0);
    for (x, y) in points {
        let x = x - origin - mean_x;
        up += x * (y - mean_y);
        down += x * x;
    }
    (down > 0.0).then_some(up / down)
}

/// 縱軸的下限與上限，只看畫面上的部分。
pub fn range(candles: &[Candle], values: &[Option<f64>], view: View) -> (f64, f64) {
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for ix in view.start..=view.end {
        let candle = &candles[ix];
        if candle.future {
            continue;
        }
        let ends = [Some(candle.open as f64), Some(candle.close as f64)];
        for value in ends.into_iter().chain([values[ix]]).flatten() {
            low = low.min(value);
            high = high.max(value);
        }
    }
    if low > high {
        return (0.0, 1.0);
    }
    let pad = ((high - low) * 0.12).max(high * 0.015).max(1.0);
    let bottom = if low <= pad { 0.0 } else { low - pad };
    (bottom, (high + pad).max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: NaiveDate = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();

    fn used(minute: u32, total: u64) -> Use {
        Use {
            cost: total as f64 / 1000.0,
            ..Use::split(minute, total, 0, 0, total)
        }
    }

    #[test]
    fn parts_never_exceed_the_total() {
        // 輸入已經包含快取。
        let part = Use::split(0, 100, 10, 80, 110);
        assert_eq!((part.input, part.output, part.cache), (20, 10, 80));
        // 沒有回報總量。
        let part = Use::split(0, 5, 10, 80, 0);
        assert_eq!((part.input, part.output, part.cache), (0, 10, 80));
        assert_eq!(Use::split(0, 0, 50, 9, 20).total(), 20);
    }

    /// 期望值是用同樣的輸入執行原版 `chart-utils.js` 的結果。
    #[test]
    fn candles_match_the_page() {
        let uses = [
            used(5, 100),
            used(70, 300),
            used(75, 50),
            used(200, 350),
            used(430, 90),
        ];
        let now = time::at(DAY, 600);
        let all = candles(&uses, 60, DAY, now);
        assert_eq!(all.len(), 24);
        let ends: Vec<_> = all.iter().map(|candle| candle.close).collect();
        assert_eq!(ends[..8], [100, 450, 450, 800, 800, 800, 800, 890]);
        assert_eq!(
            (all[1].trend, all[3].trend),
            (Ordering::Greater, Ordering::Equal)
        );
        assert_eq!((all[7].change.unwrap() * 100.0).round(), -7429.0);
        assert_eq!(
            (all[7].active, all[10].future, all[11].future),
            (3, false, true)
        );

        let values = averages(&all);
        assert_eq!(values[1], Some(275.0));
        assert_eq!(values[7], Some(818.0));
        assert_eq!(values[8], None);
        let slope = Slope::new(&values, 60, 0, 23).unwrap();
        assert_eq!((slope.at, slope.rate.round()), (7, 95.0));
        assert_eq!(slope.momentum(), Ordering::Less);
    }

    #[test]
    fn the_view_stops_at_the_present() {
        let now = time::at(DAY, 600);
        let all = candles(&[used(5, 100)], 15, DAY, now);
        let view = View::new(&all, None);
        assert_eq!((view.start, view.end, view.last), (17, 40, 17));
        assert_eq!(View::new(&all, Some(99)), view);
        assert_eq!(View::new(&all, Some(0)).end, 23);
        // 今天才剛開始：全部看得到，不能平移。
        let all = candles(&[], 15, DAY, time::at(DAY, 20));
        assert_eq!(View::new(&all, None).last, 0);
        assert_eq!(
            range(&all, &averages(&all), View::new(&all, None)),
            (0.0, 1.0)
        );
    }
}
