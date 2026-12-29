//! 圖表的提示框，位置規則和 Chart.js 相同。

use super::{Align, Type, frame::Frame};
use crate::theme::{Palette, color};
use gpui_kit::{
    App, BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, SharedString, Window, fill, point,
    px, quad, size,
};

const PADDING: f32 = 12.0;
const CARET: f32 = 5.0;
/// 箭頭加上它和資料點之間的 2。
const REACH: f32 = 7.0;
const LINE: f32 = 1.2;

pub struct Row {
    pub fill: Hsla,
    pub stroke: Hsla,
    /// 色塊的框線寬度。
    pub edge: f32,
    pub text: String,
}

pub struct Tip {
    pub title: SharedString,
    pub rows: Vec<Row>,
    /// 接在後面、沒有色塊的說明。
    pub notes: Vec<String>,
    pub total: Option<String>,
    pub title_size: f32,
    pub size: f32,
    pub radius: f32,
    /// 箭頭指的位置。
    pub at: Point<f32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Start,
    Middle,
    End,
}

/// 左上角，以及箭頭在哪一側。
fn place(at: Point<f32>, (w, h): (f32, f32), radius: f32, frame: &Frame) -> (f32, f32, Side, Side) {
    let vertical = if at.y < h / 2.0 {
        Side::Start
    } else if at.y > frame.height - h / 2.0 {
        Side::End
    } else {
        Side::Middle
    };
    let mut across = if vertical == Side::Middle {
        // 正中間的項目算左半邊，留一點誤差。
        if at.x <= (frame.left + frame.right) / 2.0 + 0.01 {
            Side::Start
        } else {
            Side::End
        }
    } else if at.x <= w / 2.0 {
        Side::Start
    } else if at.x >= frame.width - w / 2.0 {
        Side::End
    } else {
        Side::Middle
    };
    if across == Side::Start && at.x + w + REACH > frame.width
        || across == Side::End && at.x - w - REACH < 0.0
    {
        across = Side::Middle;
    }
    let y = match vertical {
        Side::Start => at.y + REACH,
        Side::Middle => at.y - h / 2.0,
        Side::End => at.y - h - REACH,
    };
    let x = match (vertical, across) {
        (Side::Middle, Side::Start) => at.x + REACH,
        (Side::Middle, Side::End) => at.x - w - REACH,
        (_, Side::Start) => at.x - radius - CARET,
        (_, Side::End) => at.x - w + radius + CARET,
        (_, Side::Middle) => at.x - w / 2.0,
    };
    let limit = |v: f32, max: f32| v.min(max).max(0.0);
    (
        limit(x, frame.width - w),
        limit(y, frame.height - h),
        across,
        vertical,
    )
}

impl Tip {
    /// 每日與每個項目的圖表共用的大小。
    pub fn new(title: SharedString, rows: Vec<Row>, at: Point<f32>) -> Self {
        Self {
            title,
            rows,
            notes: Vec::new(),
            total: None,
            title_size: 12.0,
            size: 12.0,
            radius: 6.0,
            at,
        }
    }

    /// 給螢幕報讀軟體的一句話，內容和畫面相同。
    pub fn spoken(&self) -> SharedString {
        let rows = self.rows.iter().map(|row| &row.text);
        let parts = rows.chain(&self.notes).chain(&self.total);
        let parts: Vec<_> = parts.map(String::as_str).collect();
        format!("{} · {}", self.title, parts.join(" · ")).into()
    }

    fn fonts(&self, colors: &Palette, fade: f32) -> (Type, Type, Type) {
        let title = Type::new(self.title_size, color(0x2fb8c5, fade)).bold();
        let body = Type::new(self.size, colors.chart_text.opacity(fade));
        // 原版的合計固定用白字，淺色主題是白底，看不到。
        let white = colors.is(color(0xffffff, 1.0), colors.chart_text);
        let total = body.bold().color(white.opacity(fade));
        (title, body, total)
    }

    fn measure(&self, colors: &Palette, window: &Window, cx: &App) -> (f32, f32) {
        let (title, body, total) = self.fonts(colors, 1.0);
        let mut width = title.width(&self.title, window, cx);
        for row in &self.rows {
            width = width.max(body.width(&row.text, window, cx) + self.size + 2.0);
        }
        for text in &self.notes {
            width = width.max(body.width(text, window, cx));
        }
        if let Some(text) = &self.total {
            width = width.max(total.width(text, window, cx));
        }
        let rows = (self.rows.len() + self.notes.len()) as f32;
        let mut height = PADDING * 2.0 + self.title_size * LINE + 6.0;
        height += rows * self.size * LINE + (rows - 1.0).max(0.0) * 2.0;
        if self.total.is_some() {
            height += 6.0 + self.size * LINE;
        }
        (width + PADDING * 2.0, height)
    }

    /// 還沒開始移動時的左上角，供動畫使用。
    pub fn origin(&self, frame: &Frame, colors: &Palette, window: &Window, cx: &App) -> Point<f32> {
        let (x, y, ..) = place(
            self.at,
            self.measure(colors, window, cx),
            self.radius,
            frame,
        );
        point(x, y)
    }

    /// `shift` 是移動動畫還差多少，`fade` 是透明度。
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        frame: &Frame,
        (shift, fade): (Point<f32>, f32),
        colors: &Palette,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (w, h) = self.measure(colors, window, cx);
        let (x, y, across, vertical) = place(self.at, (w, h), self.radius, frame);
        let origin = origin + point(px(shift.x), px(shift.y));
        let at = |x: f32, y: f32| origin + point(px(x), px(y));
        let faded = |color: Hsla| color.opacity(fade);
        {
            let area = Bounds {
                origin: at(x, y),
                size: size(px(w), px(h)),
            };
            window.paint_quad(quad(
                area,
                px(self.radius),
                faded(colors.tip),
                px(1.0),
                faded(colors.tip_border),
                BorderStyle::Solid,
            ));
            self.caret(&at, (x, y, w, h), across, vertical, (colors, fade), window);

            let (title, body, total) = self.fonts(colors, fade);
            let left = x + PADDING;
            let mut top = y + PADDING;
            let mut line = |kind: Type, text: &str, indent: f32, gap: f32, window: &mut Window| {
                let height = kind.size * LINE;
                let place = at(left + indent, top + height / 2.0);
                kind.paint(text, place, Align::Left, window, cx);
                let start = top;
                top += height + gap;
                start
            };
            line(title, &self.title, 0.0, 6.0, window);
            for row in &self.rows {
                let start = line(body, &row.text, self.size + 2.0, 2.0, window);
                let side = self.size + row.edge;
                let area = Bounds {
                    origin: at(
                        left - row.edge / 2.0,
                        start + (self.size * LINE - side) / 2.0,
                    ),
                    size: size(px(side), px(side)),
                };
                window.paint_quad(quad(
                    area,
                    px(0.0),
                    faded(color(0xffffff, 1.0)),
                    px(row.edge),
                    faded(row.stroke),
                    BorderStyle::Solid,
                ));
                // 框線和填色之間會露出半個像素的白底。
                let inner = area.inset(px(1.0 + row.edge / 2.0));
                window.paint_quad(fill(inner, faded(row.fill)));
            }
            for text in &self.notes {
                line(body, text, 0.0, 2.0, window);
            }
            if let Some(text) = &self.total {
                let height = self.size * LINE;
                let place = at(left, y + h - PADDING - height / 2.0);
                total.paint(text, place, Align::Left, window, cx);
            }
        }
    }

    fn caret(
        &self,
        at: &impl Fn(f32, f32) -> Point<Pixels>,
        (x, y, w, h): (f32, f32, f32, f32),
        across: Side,
        vertical: Side,
        (colors, fade): (&Palette, f32),
        window: &mut Window,
    ) {
        // 三角形的底邊蓋住外框的線，箭頭才會和提示框連在一起。
        let (base, tip) = if vertical == Side::Middle {
            let (edge, out) = match across {
                Side::Start => (x + 1.0, -1.0),
                Side::End => (x + w - 1.0, 1.0),
                Side::Middle => return,
            };
            let y = self.at.y.clamp(y + CARET, y + h - CARET);
            (
                [at(edge, y - CARET), at(edge, y + CARET)],
                at(edge + out * (CARET + 1.0), y),
            )
        } else {
            let (edge, out) = if vertical == Side::Start {
                (y + 1.0, -1.0)
            } else {
                (y + h - 1.0, 1.0)
            };
            let inset = self.radius + CARET;
            let x = self.at.x.clamp(x + inset, x + w - inset);
            (
                [at(x - CARET, edge), at(x + CARET, edge)],
                at(x, edge + out * (CARET + 1.0)),
            )
        };
        let shape = |mut path: PathBuilder| {
            path.move_to(base[0]);
            path.line_to(tip);
            path.line_to(base[1]);
            path.build().ok()
        };
        if let Some(path) = shape(PathBuilder::fill()) {
            window.paint_path(path, colors.tip.alpha(fade));
        }
        if let Some(path) = shape(PathBuilder::stroke(px(1.0))) {
            window.paint_path(path, colors.tip_border.opacity(fade));
        }
    }
}
