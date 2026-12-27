//! 重現原版 Chart.js 圖表的版面、顏色與互動。座標以圖表左上角為原點，單位是 px。

mod frame;
mod legend;
mod pointer;
pub mod stacked;
mod tip;
pub mod trend;

use crate::{assets, i18n};
use gpui_kit::{
    App, Bounds, FontWeight, Hsla, Pixels, Point, SharedString, TextRun, TransformationMatrix,
    Window, actions, point, px, radians, size,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

actions!(chart, [Earlier, Later, Reset]);

const CONTEXT: &str = "Chart";
/// Chart.js 的預設字型。只有圖例使用網頁的字型。
const FONT: &str = if cfg!(target_os = "macos") {
    "Helvetica Neue"
} else {
    "Arial"
};
/// 畫布的 `middle` 對齊：基線在中線下方這麼多個 em。
const MIDDLE: f32 = 0.36;

pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        gpui_kit::KeyBinding::new("left", Earlier, context),
        gpui_kit::KeyBinding::new("right", Later, context),
        gpui_kit::KeyBinding::new("escape", Reset, context),
    ]);
}

/// 第一次畫 SVG 文字要掃描系統字型，約需數百毫秒。先在背景做完，畫面才不會停頓。
pub fn warm_up(cx: &App) {
    let renderer = cx.svg_renderer();
    let text = turned_svg("0", 11.0, 10.0, cx);
    cx.background_executor()
        .spawn(async move {
            let _ = renderer.parse_svg(text.as_bytes());
        })
        .detach();
}

/// 點了第幾個項目。
pub type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// 上次畫在視窗的哪裡，滑鼠座標要靠它換算。
type Drawn = Rc<RefCell<Option<(Point<Pixels>, frame::Frame)>>>;

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy)]
pub struct Type {
    pub size: f32,
    pub bold: bool,
    pub color: Hsla,
}

impl Type {
    fn run(self, len: usize, cx: &App) -> TextRun {
        let weight = if self.bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        TextRun {
            len,
            font: i18n::font(FONT, weight, cx),
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    pub fn width(self, text: &str, window: &Window, cx: &App) -> f32 {
        let run = self.run(text.len(), cx);
        let text = SharedString::from(text.to_owned());
        let line = window
            .text_system()
            .shape_line(text, px(self.size), &[run], None);
        line.width.into()
    }

    /// `at.y` 是文字的中線。
    pub fn paint(
        self,
        text: &str,
        at: Point<Pixels>,
        align: Align,
        window: &mut Window,
        cx: &mut App,
    ) {
        let run = self.run(text.len(), cx);
        let text = SharedString::from(text.to_owned());
        let line = window
            .text_system()
            .shape_line(text, px(self.size), &[run], None);
        let shift = match align {
            Align::Left => px(0.0),
            Align::Center => line.width / 2.0,
            Align::Right => line.width,
        };
        let baseline = at + point(-shift, px(self.size * MIDDLE));
        window.paint_layer(|window| {
            for run in &line.runs {
                for glyph in run.glyphs.iter() {
                    let _ = window.paint_glyph(
                        baseline + glyph.position,
                        run.font_id,
                        glyph.id,
                        px(self.size),
                        self.color,
                    );
                }
            }
        });
    }

    /// 旋轉的文字。GPUI 的文字只能水平，所以畫成向量圖再轉。
    /// 圖形以文字與大小快取，調整視窗時角度一直變也不必重畫。
    pub fn paint_turned(
        self,
        text: &str,
        center: Point<Pixels>,
        turn: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = self.width(text, window, cx);
        let area = size(px((width + 4.0).ceil()), px((self.size * 1.6).ceil()));
        let bounds = Bounds {
            origin: center - point(area.width / 2.0, area.height / 2.0),
            size: area,
        };
        let scale = window.scale_factor();
        // GPUI 會先把外框對齊到像素，要繞著對齊後的中心轉。
        let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
        let origin = point(snap(bounds.origin.x), snap(bounds.origin.y));
        let middle = origin + point(area.width / 2.0, area.height / 2.0);
        let shift = (center - middle).scale(scale);
        let pivot = middle.scale(scale);
        let matrix = TransformationMatrix::unit()
            .translate(pivot + shift)
            .rotate(radians(turn))
            .translate(point(-pivot.x, -pivot.y));
        let data = turned_svg(text, self.size, width, cx);
        let key = format!(
            "{}text/{}/{}/{text}",
            assets::PREFIX,
            self.size,
            i18n::lang(cx).tag()
        );
        let bounds = Bounds { origin, size: area };
        let _ = window.paint_svg(
            bounds,
            key.into(),
            Some(data.as_bytes()),
            matrix,
            self.color,
            cx,
        );
    }
}

fn turned_svg(text: &str, size: f32, width: f32, cx: &App) -> String {
    let (w, h) = ((width + 4.0).ceil(), (size * 1.6).ceil());
    let (x, y) = ((w - width) / 2.0, h / 2.0 + size * MIDDLE);
    let han = i18n::han_font(cx);
    // 系統畫小字時會加粗一點，向量圖不會，補上才會和旁邊的文字一樣重。
    let edge = 0.3;
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><text x="{x}" y="{y}" font-family="'{FONT}', '{han}', sans-serif" font-size="{size}" stroke="black" stroke-width="{edge}">{text}</text></svg>"#
    )
}

/// Chart.js 預設的 `easeOutQuart`。
pub fn ease_out_quart(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(4)
}

/// 從某個時間點開始的一段動畫。
#[derive(Clone, Copy)]
pub struct Tween {
    start: Instant,
    length: Duration,
}

impl Tween {
    pub fn new(ms: u64, cx: &App) -> Self {
        let length = if cx.reduce_motion() { 0 } else { ms };
        Self {
            start: cx.background_executor().now(),
            length: Duration::from_millis(length),
        }
    }

    /// 0 到 1，還沒結束時會要求再畫一次。
    pub fn at(self, window: &Window, cx: &App) -> f32 {
        let passed = cx.background_executor().now() - self.start;
        if passed >= self.length {
            return 1.0;
        }
        window.request_animation_frame();
        passed.as_secs_f32() / self.length.as_secs_f32()
    }
}

/// Chart.js 的 `getHoverColor`：飽和度乘 1.5，亮度乘 0.9。
pub fn hover_color(color: Hsla) -> Hsla {
    Hsla {
        s: (color.s * 1.5).min(1.0),
        l: color.l * 0.9,
        ..color
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::rgb;

    #[test]
    fn hover_colours_match_the_page() {
        for (plain, hovered) in [
            (0x10b981, 0x00b579),
            (0x7aa7cf, 0x4999df),
            (0x818cf8, 0x5465ff),
            (0xb92b27, 0xc80903),
            (0xa78bfa, 0x875fff),
        ] {
            let ours = hover_color(rgb(plain).into()).to_rgb();
            let theirs = rgb(hovered);
            for (a, b) in [(ours.r, theirs.r), (ours.g, theirs.g), (ours.b, theirs.b)] {
                assert!((a - b).abs() < 1.6 / 255.0, "{plain:06x}: {ours:?}");
            }
        }
    }
}
