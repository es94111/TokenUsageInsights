//! 重現原版 Chart.js 圖表的版面、顏色與互動。座標以圖表左上角為原點，單位是 px。

mod frame;
pub mod kline;
mod legend;
mod pointer;
pub mod stacked;
mod tip;
pub mod trend;

use crate::{assets, i18n, theme::MONO};
use gpui_kit::{
    App, Bounds, FontWeight, Hsla, Pixels, Point, SharedString, TextRun, TransformationMatrix,
    Window, actions, point, px, radians, size,
};
use std::{
    cell::RefCell,
    collections::HashSet,
    rc::Rc,
    time::{Duration, Instant},
};

actions!(chart, [Earlier, Later, First, Last, Reset]);

const CONTEXT: &str = "Chart";
/// Chart.js 的預設字型。只有圖例使用網頁的字型。
const FONT: &str = if cfg!(target_os = "macos") {
    "Helvetica Neue"
} else {
    "Arial"
};

pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        gpui_kit::KeyBinding::new("left", Earlier, context),
        gpui_kit::KeyBinding::new("right", Later, context),
        gpui_kit::KeyBinding::new("home", First, context),
        gpui_kit::KeyBinding::new("end", Last, context),
        gpui_kit::KeyBinding::new("escape", Reset, context),
    ]);
}

/// 第一次畫 SVG 文字要掃描系統字型，約需數百毫秒。先在背景做完，畫面才不會停頓。
pub fn warm_up(cx: &App) {
    let renderer = cx.svg_renderer();
    let text = Type::new(11.0, Hsla::default()).svg("0", 10.0, 0.0, cx);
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

/// 瀏覽器模擬斜體時推斜 20 度，也就是每高 1 往右 0.36；系統的中文字是 14 度。
const SLANT: f32 = 0.25;

#[derive(Clone, Copy)]
pub struct Type {
    family: &'static str,
    weight: FontWeight,
    pub size: f32,
    pub color: Hsla,
}

impl Type {
    pub fn new(size: f32, color: Hsla) -> Self {
        Self {
            family: FONT,
            weight: FontWeight::NORMAL,
            size,
            color,
        }
    }

    pub fn mono(size: f32, weight: FontWeight, color: Hsla) -> Self {
        Self {
            family: MONO,
            weight,
            size,
            color,
        }
    }

    pub fn sans(size: f32, weight: FontWeight, color: Hsla) -> Self {
        Self {
            weight,
            ..Self::new(size, color)
        }
    }

    pub fn bold(self) -> Self {
        let weight = FontWeight::BOLD;
        Self { weight, ..self }
    }

    pub fn color(self, color: Hsla) -> Self {
        Self { color, ..self }
    }

    /// 畫布的 `middle` 對齊：基線在中線下方這麼多。
    fn middle(self) -> f32 {
        self.size * if self.family == MONO { 0.375 } else { 0.36 }
    }

    fn line(self, text: &str, window: &Window, cx: &App) -> gpui_kit::ShapedLine {
        let run = TextRun {
            len: text.len(),
            font: i18n::font(self.family, self.weight, cx),
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = SharedString::from(text.to_owned());
        window
            .text_system()
            .shape_line(text, px(self.size), &[run], None)
    }

    pub fn width(self, text: &str, window: &Window, cx: &App) -> f32 {
        self.line(text, window, cx).width.into()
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
        let line = self.line(text, window, cx);
        let shift = match align {
            Align::Left => px(0.0),
            Align::Center => line.width / 2.0,
            Align::Right => line.width,
        };
        let baseline = at + point(-shift, px(self.middle()));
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
    pub fn paint_turned(
        self,
        text: &str,
        center: Point<Pixels>,
        turn: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_svg(text, center, turn, 0.0, window, cx);
    }

    /// 文字外圍 `edge / 2` 寬的描邊，疊在圖上的字才看得清楚。
    pub fn paint_halo(
        self,
        text: &str,
        center: Point<Pixels>,
        turn: f32,
        edge: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_svg(text, center, turn, edge, window, cx);
    }

    /// 往右推斜的一段文字，`base` 是基線的左端。中文與英文用不同的字型，要各自放在排好的位置。
    pub fn paint_slanted(
        self,
        line: &gpui_kit::ShapedLine,
        base: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = f32::from(line.width);
        let (above, below) = (self.size * 1.2, self.size * 0.5);
        // 推斜後右上角會超出原本的寬度。
        let extra = (above * SLANT).ceil();
        let (w, h) = ((width + extra * 2.0).ceil(), (above + below).ceil());
        let (family, size, weight) = (self.family, self.size, self.weight.0);
        let (han, hangul) = (i18n::han_font(cx), i18n::hangul_font());
        let x = extra + SLANT * above;
        let mut parts = String::new();
        let glyphs = || line.runs.iter().flat_map(|run| run.glyphs.iter());
        let drawn: HashSet<usize> = glyphs()
            .filter(|glyph| glyph.is_emoji)
            .map(|glyph| glyph.index)
            .collect();
        for (from, part, kind) in scripts(&line.text, |ix| drawn.contains(&ix)) {
            let left = f32::from(line.x_for_index(from));
            let wide = f32::from(line.x_for_index(from + part.len())) - left;
            // 只有空白時沒有東西可以畫；表情符號是彩色的，另外畫。
            if part.trim().is_empty() || wide <= 0.0 || kind == Script::Emoji {
                continue;
            }
            // 韓文的字型寬度和漢字不同，用錯會擠在一起。
            let font = if kind == Script::Hangul {
                &hangul
            } else {
                &han
            };
            parts.push_str(&format!(
                r#"<text x="{left}" y="{above}" textLength="{wide}" lengthAdjust="spacingAndGlyphs">{}</text>"#,
                by_script(part, font)
            ));
        }
        for run in &line.runs {
            for glyph in run.glyphs.iter().filter(|glyph| glyph.is_emoji) {
                let at = base + glyph.position;
                let _ = window.paint_emoji(at, run.font_id, glyph.id, px(size));
            }
        }
        let slant = -SLANT;
        let data = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><g transform="matrix(1 0 {slant} 1 {x} 0)" xml:space="preserve" font-family="'{family}', '{han}', sans-serif" font-size="{size}" font-weight="{weight}" stroke="black" stroke-width="0.3" stroke-linejoin="round">{parts}</g></svg>"#,
        );
        let key = format!(
            "{}slant/{family}/{size}/{weight}/{width}/{}/{}",
            assets::PREFIX,
            i18n::lang(cx).tag(),
            line.text
        );
        let bounds = Bounds {
            origin: base - point(px(extra), px(above)),
            size: gpui_kit::size(px(w), px(h)),
        };
        let _ = window.paint_svg(
            bounds,
            key.into(),
            Some(data.as_bytes()),
            TransformationMatrix::unit(),
            self.color,
            cx,
        );
    }

    /// 圖形以文字與大小快取，調整視窗時角度一直變也不必重畫。
    fn paint_svg(
        self,
        text: &str,
        center: Point<Pixels>,
        turn: f32,
        edge: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = self.width(text, window, cx);
        let area = self.area(width, edge);
        let area = size(px(area.0), px(area.1));
        let corner = center - point(area.width / 2.0, area.height / 2.0);
        let scale = window.scale_factor();
        // GPUI 會先把外框對齊到像素，要繞著對齊後的中心轉。
        let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
        let origin = point(snap(corner.x), snap(corner.y));
        let middle = origin + point(area.width / 2.0, area.height / 2.0);
        let shift = (center - middle).scale(scale);
        let pivot = middle.scale(scale);
        let matrix = TransformationMatrix::unit()
            .translate(pivot + shift)
            .rotate(radians(turn))
            .translate(point(-pivot.x, -pivot.y));
        let data = self.svg(text, width, edge, cx);
        let key = format!(
            "{}text/{}/{}/{edge}/{}/{text}",
            assets::PREFIX,
            self.family,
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

    /// 向量圖找到的字型可能比畫面上的寬，兩側多留一點才不會被切掉。
    fn area(self, width: f32, edge: f32) -> (f32, f32) {
        let height = self.size * 1.6 + edge;
        ((width * 1.1 + self.size + edge).ceil(), height.ceil())
    }

    fn svg(self, text: &str, width: f32, edge: f32, cx: &App) -> String {
        let (w, h) = self.area(width, edge);
        let (x, y) = (w / 2.0, h / 2.0 + self.middle());
        let (family, size, weight) = (self.family, self.size, self.weight.0);
        let han = i18n::han_font(cx);
        // 系統畫小字時會加粗一點，向量圖不會，補上才會和旁邊的文字一樣重。
        let edge = if edge > 0.0 { edge } else { 0.3 };
        let text = by_script(text, &han);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><text x="{x}" y="{y}" text-anchor="middle" xml:space="preserve" font-family="'{family}', '{han}', sans-serif" font-size="{size}" font-weight="{weight}" stroke="black" stroke-width="{edge}" stroke-linejoin="round">{text}</text></svg>"#
        )
    }
}

/// 一個字要用哪一種字型。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Script {
    /// 內附的字型。
    Latin,
    /// 注音、假名、漢字與全形標點。
    Han,
    Hangul,
    Emoji,
}

fn script(c: char) -> Script {
    match c {
        '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7ff}' => {
            Script::Hangul
        }
        '\u{2e80}'..='\u{d7ff}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe4f}'
        | '\u{ff00}'..='\u{ffef}'
        | '\u{20000}'..='\u{3ffff}' => Script::Han,
        _ => Script::Latin,
    }
}

/// 在換字型的地方切開，附上每一段的位置。`emoji` 是用彩色字形畫的字。
fn scripts(text: &str, emoji: impl Fn(usize) -> bool) -> Vec<(usize, &str, Script)> {
    let mut parts = Vec::new();
    let (mut start, mut before) = (0, None);
    for (ix, c) in text.char_indices() {
        let kind = match before {
            _ if emoji(ix) => Script::Emoji,
            // 空白與組合用的字元跟著前面的字。
            Some(before) if matches!(c, ' ' | '\u{200d}' | '\u{fe0f}') => before,
            _ => script(c),
        };
        if let Some(before) = before.filter(|before| *before != kind) {
            parts.push((start, &text[start..ix], before));
            start = ix;
        }
        before = Some(kind);
    }
    if let Some(kind) = before {
        parts.push((start, &text[start..], kind));
    }
    parts
}

/// 沒有的字，向量圖會隨便找一個字型，寬度就和畫面上的不同，所以直接指定。
fn by_script(text: &str, han: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in text.chars() {
        let wide = script(c) != Script::Latin;
        if wide != inside {
            if wide {
                out.push_str(&format!("<tspan font-family=\"'{han}'\">"));
            } else {
                out.push_str("</tspan>");
            }
            inside = wide;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    if inside {
        out.push_str("</tspan>");
    }
    out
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
    fn each_script_names_its_font() {
        assert_eq!(
            by_script("22:05 <幫我> a", "H"),
            r#"22:05 &lt;<tspan font-family="'H'">幫我</tspan>&gt; a"#
        );
        assert_eq!(
            by_script("합계", "H"),
            r#"<tspan font-family="'H'">합계</tspan>"#
        );
    }

    #[test]
    fn mixed_text_is_split_where_the_font_changes() {
        use Script::*;
        let split = |text| scripts(text, |ix| text[ix..].starts_with(['😀', '✅']));
        assert_eq!(
            split("斜體 with 中文 end"),
            [
                (0, "斜體 ", Han),
                (7, "with ", Latin),
                (12, "中文 ", Han),
                (19, "end", Latin)
            ]
        );
        assert_eq!(
            split("가 나 與 a😀b"),
            [
                (0, "가 나 ", Hangul),
                (8, "與 ", Han),
                (12, "a", Latin),
                (13, "😀", Emoji),
                (17, "b", Latin)
            ]
        );
        assert_eq!(split("only"), [(0, "only", Latin)]);
        assert_eq!(split(""), []);
    }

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
