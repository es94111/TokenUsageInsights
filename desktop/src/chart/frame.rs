//! 座標軸：刻度、格線、日期與軸標題。每條規則都對應 Chart.js 4.6 的同名函式。

use super::{Align, Type};
use crate::theme::{Palette, color};
use gpui_kit::{App, Bounds, Hsla, Pixels, Point, SharedString, Window, fill, point, px, size};
use std::f32::consts::{FRAC_PI_2, PI};

/// 刻度線的長度，以及刻度文字兩側的留白。
const TICK: f32 = 8.0;
const PAD: f32 = 3.0;
const LINE: f32 = 1.2;

pub struct Scale {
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
            max: step * count as f64,
            ticks: (0..=count).map(|n| n as f64 * step).collect(),
        }
    }

    /// 會話數：上限就是最大值，刻度是整數，放不下時每隔幾個才留一個。
    pub fn counts(highest: u64, height: f32, room: f32, text: f32) -> Self {
        let highest = highest.max(1);
        let each = text * LINE + PAD;
        let limit = (height / each + 1.0).min(room / each).floor().max(1.0);
        let every = ((highest + 1) as f64 / f64::from(limit)).ceil().max(1.0) as usize;
        Self {
            max: highest as f64,
            ticks: (0..=highest).step_by(every).map(|n| n as f64).collect(),
        }
    }

    pub fn share(&self, value: f64) -> f32 {
        (value / self.max) as f32
    }
}

/// 日期標籤的大小、旋轉角度，以及每隔幾個顯示一個。
struct Dates {
    font: f32,
    widest: f32,
    turn: f32,
    every: usize,
}

impl Dates {
    fn new(font: f32, widest: f32, count: usize, width: f32, chart: f32) -> Self {
        let line = font * LINE;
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

    fn height(&self) -> f32 {
        let (sin, cos) = self.turn.sin_cos();
        TICK + sin * self.widest + cos * self.font * LINE + PAD * 2.0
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

pub struct Frame {
    /// 整張圖的大小，包含圖例。
    pub width: f32,
    pub height: f32,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    fonts: Fonts,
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
    Type {
        size,
        bold: false,
        color: Hsla::default(),
    }
}

impl Frame {
    pub fn new(
        (width, height, top): (f32, f32, f32),
        fonts: Fonts,
        left: &Side,
        right: Option<&Side>,
        labels: &[SharedString],
        window: &Window,
        cx: &App,
    ) -> Self {
        let start = side_width(left, fonts.value, window, cx);
        let end = width - right.map_or(0.0, |side| side_width(side, fonts.value, window, cx));
        let widest = labels
            .iter()
            .map(|text| plain(fonts.date).width(text, window, cx))
            .fold(0.0, f32::max);
        let dates = Dates::new(fonts.date, widest, labels.len(), end - start, width);
        Self {
            width,
            height,
            left: start,
            right: end,
            top,
            bottom: height - dates.height(),
            fonts,
            dates,
            count: labels.len(),
        }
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

        let value = Type {
            size: self.fonts.value,
            bold: false,
            color: colors.chart_muted,
        };
        let title = Type {
            color: colors.chart_text,
            ..value
        };
        let middle = (self.top + self.bottom) / 2.0;
        let inset = self.fonts.value * LINE / 2.0 + 4.0;
        for (share, text) in &left.ticks {
            let at = at(self.left - TICK - PAD, self.y(*share));
            value.paint(text, at, Align::Right, window, cx);
        }
        title.paint_turned(&left.title, at(inset, middle), -FRAC_PI_2, window, cx);
        if let Some(right) = right {
            line(snap(self.right), self.top, 1.0, height, edge, window);
            for (share, text) in &right.ticks {
                let y = snap(self.y(*share));
                line(self.right, y, TICK, 1.0, colors.chart_grid, window);
                let at = at(self.right + TICK + PAD, self.y(*share));
                value.paint(text, at, Align::Left, window, cx);
            }
            let at = at(self.width - inset, middle);
            title.paint_turned(&right.title, at, FRAC_PI_2, window, cx);
        }

        let date = Type {
            size: self.dates.font,
            ..value
        };
        let half = self.dates.font * LINE / 2.0;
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
            let dates = Dates::new(font, widest * font, 30, width, 1026.0);
            assert!((dates.turn * 180.0 / PI - degrees).abs() < 0.02);
            assert!((dates.height() - height).abs() < 0.02, "{}", dates.height());
            assert_eq!(dates.every, 1);
        }
        let few = Dates::new(11.0, widest * 11.0, 5, 966.0, 1026.0);
        assert_eq!((few.turn, few.every), (0.0, 1));
        // 一年：轉到上限 50 度，每個佔 (13.2 + 3) / sin 50° = 21.1，放得下 45 個。
        let year = Dates::new(11.0, widest * 11.0, 366, 966.0, 1026.0);
        assert_eq!(year.every, 9);
    }
}
