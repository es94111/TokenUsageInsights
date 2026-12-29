//! 座標軸：刻度、格線、日期與軸標題。每條規則都對應 Chart.js 4.6 的同名函式。

use super::{Align, Type};
use crate::theme::{Palette, color};
use gpui_kit::{
    App, Bounds, Hsla, PathBuilder, Pixels, Point, SharedString, Window, fill, point, px, size,
};
use std::f32::consts::{FRAC_PI_2, PI};

/// 刻度線的長度，以及刻度文字兩側的留白。
const TICK: f32 = 8.0;
const PAD: f32 = 3.0;
const LINE: f32 = 1.2;

pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub ticks: Vec<f64>,
}

/// `niceNum`：向上取到 1、2、5、10 乘以 10 的次方。
fn nice(range: f64) -> f64 {
    let rounded = range.round();
    let range = if (range - rounded).abs() < range / 1000.0 {
        rounded
    } else {
        range
    };
    let power = 10f64.powf(range.log10().floor());
    let step = [1.0, 2.0, 5.0]
        .into_iter()
        .find(|step| range / power <= *step)
        .unwrap_or(10.0);
    step * power
}

/// 第 `n` 個刻度。直接相乘會得到 0.30000000000000004 這種數字。
fn tick(n: f64, step: f64) -> f64 {
    let factor = 10f64.powf((-step.log10().floor()).max(0.0));
    let exact = n * step;
    if factor > 1.0 && factor < 1e15 {
        (exact * factor).round() / factor
    } else {
        exact
    }
}

impl Scale {
    /// 上限是間距的整數倍，最多 10 格。
    pub fn nice(highest: f64) -> Self {
        let highest = if highest > 0.0 { highest } else { 1.0 };
        let mut step = nice(highest / 10.0);
        let count = (highest / step).ceil();
        if count > 10.0 {
            step = nice(count * step / 10.0);
        }
        let count = (highest / step).ceil() as usize;
        Self {
            min: 0.0,
            max: tick(count as f64, step),
            ticks: (0..=count).map(|n| tick(n as f64, step)).collect(),
        }
    }

    /// 上下限已經決定，兩端一定有刻度。離兩端太近的整數刻度會讓位。
    pub fn between(min: f64, max: f64, height: f32, text: f32) -> Self {
        let range = max - min;
        let near = range / f64::from(height / (text * LINE) + 1.0);
        let mut step = nice(range / 10.0);
        let count = (max / step).ceil() - (min / step).floor();
        if count > 10.0 {
            step = nice(count * step / 10.0);
        }
        let first = (min / step).floor() as i64;
        let last = (max / step).ceil() as i64;
        let inner = (first..=last)
            .map(|n| tick(n as f64, step))
            .filter(|tick| tick - min >= near && max - tick >= near);
        let ticks = std::iter::once(min).chain(inner).chain([max]).collect();
        Self { min, max, ticks }
    }

    /// 會話數：上限就是最大值，刻度是整數，放不下時每隔幾個才留一個。
    pub fn counts(highest: u64, height: f32, room: f32, text: f32) -> Self {
        Self::steps(highest.max(1), height, room, text)
    }

    /// Turn 數：上方留一點空間給費用文字。
    pub fn turns(highest: u64, height: f32, room: f32, text: f32) -> Self {
        let highest = (highest.max(1) as f64 * 1.22).ceil() * 1.08;
        Self::steps(highest.ceil() as u64, height, room, text)
    }

    fn steps(max: u64, height: f32, room: f32, text: f32) -> Self {
        let each = text * LINE + PAD;
        let limit = (height / each + 1.0).min(room / each).floor().max(1.0);
        let every = ((max + 1) as f64 / f64::from(limit)).ceil().max(1.0) as usize;
        Self {
            min: 0.0,
            max: max as f64,
            ticks: (0..=max).step_by(every).map(|n| n as f64).collect(),
        }
    }

    pub fn share(&self, value: f64) -> f32 {
        ((value - self.min) / (self.max - self.min)) as f32
    }
}

/// 日期標籤的大小、旋轉角度，以及每隔幾個顯示一個。
struct Dates {
    font: Type,
    widest: f32,
    turn: f32,
    every: usize,
}

impl Dates {
    fn new(font: Type, widest: f32, count: usize, width: f32, chart: f32) -> Self {
        let line = font.size * LINE;
        let slots = count.max(1) as f32;
        let mut turn = 0.0;
        if count > 1 && widest + 6.0 > width / slots {
            let slot = (chart - widest).min(width) / (slots - 0.5);
            turn = ((line + 6.0) / slot).min(1.0).asin().min(50.0 * PI / 180.0);
        }
        let (sin, cos) = turn.sin_cos();
        let (w, h) = (widest + PAD, line + PAD);
        let each = if h * cos > w * sin { w / cos } else { h / sin };
        let limit = (width / each).floor().max(1.0);
        Self {
            font,
            widest,
            turn,
            every: (slots / limit).ceil().max(1.0) as usize,
        }
    }

    /// 不旋轉，放不下就略過；最多顯示 `most` 個。
    fn flat(font: Type, widest: f32, count: usize, width: f32, most: usize) -> Self {
        let limit = ((width / (widest + PAD)).floor() as usize).clamp(1, most);
        Self {
            font,
            widest,
            turn: 0.0,
            every: count.div_ceil(limit).max(1),
        }
    }

    /// 轉斜的第一個標籤會超出左邊，需要多少空間。
    fn overhang(&self, first: f32, count: usize, width: f32) -> f32 {
        if self.turn == 0.0 {
            return 0.0;
        }
        let half = width / count as f32 / 2.0;
        (self.turn.cos() * first - half + PAD) * width / (width - half)
    }

    fn height(&self) -> f32 {
        let (sin, cos) = self.turn.sin_cos();
        TICK + sin * self.widest + cos * self.font.size * LINE + PAD * 2.0
    }
}

pub struct Side {
    pub ticks: Vec<(f32, String)>,
    pub title: SharedString,
}

pub struct Fonts {
    pub value: f32,
    pub date: f32,
}

/// 整張圖的大小，以及繪圖區上方（包含圖例）與右側的留白。
#[derive(Clone, Copy)]
pub struct Room {
    pub width: f32,
    pub height: f32,
    pub top: f32,
    pub right: f32,
}

pub struct Frame {
    pub width: f32,
    pub height: f32,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    /// 左右兩個軸標題所在的外緣。
    outer: (f32, f32),
    value: f32,
    dates: Dates,
    count: usize,
}

fn side_width(side: &Side, font: f32, window: &Window, cx: &App) -> f32 {
    let widest = side
        .ticks
        .iter()
        .map(|tick| plain(font).width(&tick.1, window, cx))
        .fold(0.0, f32::max);
    TICK + (font * LINE + 8.0) + widest + PAD * 2.0
}

fn plain(size: f32) -> Type {
    Type::new(size, Hsla::default())
}

impl Frame {
    pub fn new(
        room: Room,
        fonts: Fonts,
        left: &Side,
        right: Option<&Side>,
        labels: &[SharedString],
        window: &Window,
        cx: &App,
    ) -> Self {
        let date = plain(fonts.date);
        let side = |side: &Side| side_width(side, fonts.value, window, cx);
        let axis = side(left);
        let edge = room.width - room.right;
        let end = edge - right.map_or(0.0, side);
        let width = |text: &SharedString| date.width(text, window, cx);
        let widest = labels.iter().map(width).fold(0.0, f32::max);
        let count = labels.len();
        let mut dates = Dates::new(date, widest, count, end - axis, room.width);
        let over = labels
            .first()
            .map_or(0.0, |text| dates.overhang(width(text), count, end - axis));
        let start = axis.max(over);
        if start > axis {
            dates = Dates::new(date, widest, count, end - start, room.width);
        }
        Self {
            width: room.width,
            height: room.height,
            left: start,
            right: end,
            top: room.top,
            bottom: room.height - dates.height(),
            outer: (start - axis, edge),
            value: fonts.value,
            dates,
            count,
        }
    }

    /// K 線：標籤是等寬字，不會旋轉。
    pub fn flat(
        room: Room,
        left: &Side,
        labels: &[SharedString],
        window: &Window,
        cx: &App,
    ) -> Self {
        const MOST: usize = 12;
        let value = 12.0;
        let font = Type::mono(10.0, gpui_kit::FontWeight::NORMAL, Hsla::default());
        let start = side_width(left, value, window, cx);
        let end = room.width - room.right;
        let widest = labels
            .iter()
            .map(|text| font.width(text, window, cx))
            .fold(0.0, f32::max);
        let count = labels.len();
        let dates = Dates::flat(font, widest, count, end - start, MOST);
        Self {
            width: room.width,
            height: room.height,
            left: start,
            right: end,
            top: room.top,
            bottom: Self::flat_bottom(room),
            outer: (0.0, end),
            value,
            dates,
            count,
        }
    }

    /// 不旋轉時繪圖區的下緣，刻度的數量要先知道高度。
    pub fn flat_bottom(room: Room) -> f32 {
        room.height - (TICK + 10.0 * LINE + PAD * 2.0)
    }

    pub fn slot(&self) -> f32 {
        (self.right - self.left) / self.count.max(1) as f32
    }

    pub fn x(&self, ix: usize) -> f32 {
        self.left + self.slot() * (ix as f32 + 0.5)
    }

    /// `share` 是佔上限的比例。
    pub fn y(&self, share: f32) -> f32 {
        self.bottom - share * (self.bottom - self.top)
    }

    /// 繪圖區在視窗上的範圍。
    pub fn plot(&self, origin: Point<Pixels>) -> Bounds<Pixels> {
        Bounds {
            origin: origin + point(px(self.left), px(self.top)),
            size: size(px(self.right - self.left), px(self.bottom - self.top)),
        }
    }

    /// 滑鼠在繪圖區內時，指到第幾天。
    pub fn slot_at(&self, at: Point<f32>) -> Option<usize> {
        let inside = (self.left..=self.right).contains(&at.x)
            && (self.top..=self.bottom).contains(&at.y)
            && self.count > 0;
        inside.then(|| (((at.x - self.left) / self.slot()) as usize).min(self.count - 1))
    }

    pub fn paint(
        &self,
        origin: Point<Pixels>,
        // `columns` 決定要不要畫直格線。
        (labels, columns): (&[SharedString], bool),
        (left, right): (&Side, Option<&Side>),
        colors: &Palette,
        window: &mut Window,
        cx: &mut App,
    ) {
        let at = |x: f32, y: f32| origin + point(px(x), px(y));
        // `_alignPixel`：1px 的線要落在整數的裝置像素上。
        let scale = window.scale_factor();
        let snap = |v: f32| ((v - 0.5) * scale).round() / scale;
        let line = |x: f32, y: f32, w: f32, h: f32, color: Hsla, window: &mut Window| {
            let area = Bounds {
                origin: at(x, y),
                size: size(px(w), px(h)),
            };
            window.paint_quad(fill(area, color));
        };
        let every = self.dates.every;
        if columns {
            let bounds = (0..self.count)
                .step_by(every)
                .chain([self.count])
                .map(|ix| self.left + self.slot() * ix as f32);
            for x in bounds {
                let height = self.bottom + TICK - self.top;
                line(snap(x), self.top, 1.0, height, colors.chart_grid, window);
            }
        }
        for (share, _) in &left.ticks {
            let width = self.right - self.left + TICK;
            let y = snap(self.y(*share));
            line(self.left - TICK, y, width, 1.0, colors.chart_grid, window);
        }
        let edge = color(0x000000, 0.1);
        let height = self.bottom - self.top;
        line(snap(self.left), self.top, 1.0, height, edge, window);
        let width = self.right - self.left;
        line(self.left, snap(self.bottom), width, 1.0, edge, window);

        let value = Type::new(self.value, colors.chart_muted);
        let title = value.color(colors.chart_text);
        let middle = (self.top + self.bottom) / 2.0;
        let inset = self.value * LINE / 2.0 + 4.0;
        for (share, text) in &left.ticks {
            let at = at(self.left - TICK - PAD, self.y(*share));
            value.paint(text, at, Align::Right, window, cx);
        }
        let place = at(self.outer.0 + inset, middle);
        title.paint_turned(&left.title, place, -FRAC_PI_2, window, cx);
        if let Some(right) = right {
            line(snap(self.right), self.top, 1.0, height, edge, window);
            for (share, text) in &right.ticks {
                let y = snap(self.y(*share));
                line(self.right, y, TICK, 1.0, colors.chart_grid, window);
                let at = at(self.right + TICK + PAD, self.y(*share));
                value.paint(text, at, Align::Left, window, cx);
            }
            let at = at(self.outer.1 - inset, middle);
            title.paint_turned(&right.title, at, FRAC_PI_2, window, cx);
        }

        let date = self.dates.font.color(colors.chart_muted);
        let half = date.size * LINE / 2.0;
        let y = self.bottom + TICK + PAD;
        let (sin, cos) = self.dates.turn.sin_cos();
        for (ix, text) in labels.iter().enumerate().step_by(every) {
            let x = self.x(ix);
            if self.dates.turn == 0.0 {
                date.paint(text, at(x, y + half), Align::Center, window, cx);
            } else {
                let reach = date.width(text, window, cx) / 2.0;
                let center = at(x - cos * reach, y + sin * reach + cos * half);
                date.paint_turned(text, center, -self.dates.turn, window, cx);
            }
        }
    }
}

type Dot = (f32, f32);

/// `splineCurve`：每個點前後的控制點。在繪圖區內的不可以超出繪圖區。
pub fn bends(points: &[Dot], tension: f32, frame: &Frame) -> Vec<(Dot, Dot)> {
    let (across, down) = (frame.left..=frame.right, frame.top..=frame.bottom);
    let inside = |(x, y): Dot| across.contains(&x) && down.contains(&y);
    let limit = |(x, y): Dot| {
        (
            x.clamp(frame.left, frame.right),
            y.clamp(frame.top, frame.bottom),
        )
    };
    let far = |a: Dot, b: Dot| (a.0 - b.0).hypot(a.1 - b.1);
    (0..points.len())
        .map(|ix| {
            let now = points[ix];
            let before = points[ix.saturating_sub(1)];
            let after = points[(ix + 1).min(points.len() - 1)];
            let (back, ahead) = (far(before, now), far(now, after));
            let all = (back + ahead).max(f32::EPSILON);
            let (dx, dy) = (after.0 - before.0, after.1 - before.1);
            let (a, b) = (tension * back / all, tension * ahead / all);
            let keep = |other: Dot, bend: Dot| {
                if inside(now) && inside(other) {
                    limit(bend)
                } else {
                    bend
                }
            };
            (
                keep(before, (now.0 - a * dx, now.1 - a * dy)),
                keep(after, (now.0 + b * dx, now.1 + b * dy)),
            )
        })
        .collect()
}

/// 經過每個點的平滑曲線。
pub fn curve(
    points: &[Dot],
    tension: f32,
    width: f32,
    (origin, frame): (Point<Pixels>, &Frame),
    color: Hsla,
    window: &mut Window,
) {
    if points.len() < 2 {
        return;
    }
    let at = |(x, y): Dot| origin + point(px(x), px(y));
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(at(points[0]));
    let bends = bends(points, tension, frame);
    for (ix, pair) in points.windows(2).enumerate() {
        path.cubic_bezier_to(at(pair[1]), at(bends[ix].1), at(bends[ix + 1].0));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_ticks_match_the_page() {
        let cost = Scale::nice(298.61);
        assert_eq!((cost.max, cost.ticks.len()), (300.0, 7));
        let tokens = Scale::nice(700_524_790.0);
        assert_eq!((tokens.max, tokens.ticks.len()), (8e8, 9));
        assert_eq!(Scale::nice(0.0).max, 1.0);
        let tenths = [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];
        assert_eq!(Scale::nice(0.0).ticks, tenths);
        assert_eq!(Scale::nice(10.0).ticks.len(), 11);
    }

    #[test]
    fn session_ticks_match_the_page() {
        for (highest, step) in [(138, 10.0), (74, 6.0)] {
            let scale = Scale::counts(highest, 228.928, 268.0, 12.0);
            assert_eq!((scale.max, scale.ticks[1]), (highest as f64, step));
        }
    }

    #[test]
    fn dates_turn_and_take_the_room_the_page_gives_them() {
        // 四個數字各 0.556em，加上 0.389em 的連字號。
        let widest = 2.613;
        for (font, width, degrees, height) in [
            (11.0, 966.336, 35.883, 41.542),
            (10.0, 902.932, 36.021, 39.072),
        ] {
            let dates = Dates::new(plain(font), widest * font, 30, width, 1026.0);
            assert!((dates.turn * 180.0 / PI - degrees).abs() < 0.02);
            assert!((dates.height() - height).abs() < 0.02, "{}", dates.height());
            assert_eq!(dates.every, 1);
        }
        let few = Dates::new(plain(11.0), widest * 11.0, 5, 966.0, 1026.0);
        assert_eq!((few.turn, few.every), (0.0, 1));
        // 一年：轉到上限 50 度，每個佔 (13.2 + 3) / sin 50° = 21.1，放得下 45 個。
        let year = Dates::new(plain(11.0), widest * 11.0, 366, 966.0, 1026.0);
        assert_eq!(year.every, 9);
    }
    /// 會話趨勢圖的長標籤：角度、高度與左邊讓出的空間都是原版量到的值。
    #[test]
    fn long_labels_push_the_plot_to_the_right() {
        let dates = Dates::new(plain(10.0), 141.32, 15, 904.94, 1026.0);
        assert!((dates.turn * 180.0 / PI - 17.1589).abs() < 0.002);
        assert!((dates.height() - 67.158).abs() < 0.01);
        assert!((dates.overhang(141.32, 15, 904.94) - 111.585).abs() < 0.02);
        assert_eq!(dates.every, 1);
    }

    /// 期望值是原版在四種刻度下畫出的刻度。
    #[test]
    fn candle_ticks_match_the_page() {
        let m = |values: &[f64]| values.iter().map(|v| v * 1e6).collect::<Vec<_>>();
        for (min, max, inner) in [
            (0.0, 14493017.28, m(&[2., 4., 6., 8., 10., 12.])),
            (
                12553392.09,
                13134296.91,
                m(&[12.6, 12.7, 12.8, 12.9, 13., 13.1]),
            ),
            (
                10342746.0,
                13218492.0,
                m(&[10.5, 11., 11.5, 12., 12.5, 13.]),
            ),
            (
                5699741.424,
                13715956.776,
                m(&[7., 8., 9., 10., 11., 12., 13.]),
            ),
        ] {
            let ticks = Scale::between(min, max, 263.0, 12.0).ticks;
            assert_eq!((ticks[0], ticks[ticks.len() - 1]), (min, max));
            for (ours, theirs) in ticks[1..].iter().zip(&inner) {
                assert!((ours - theirs).abs() < 1.0, "{ticks:?}");
            }
            assert_eq!(ticks.len(), inner.len() + 2, "{ticks:?}");
        }
        let turns = Scale::turns(11, 222.84, 290.0, 12.0);
        assert_eq!((turns.max, turns.ticks.len()), (16.0, 9));
    }
}
