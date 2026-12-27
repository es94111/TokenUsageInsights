//! 表格的共用外觀：外框、表頭、欄寬與徽章。

use super::{GUTTER, scrollbar};
use crate::{
    calc::format,
    i18n::{k, t},
    theme::{color, palette},
    ui::{self, Label, mono},
};
use gpui_kit::{
    AnyElement, App, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    div, prelude::FluentBuilder as _, px,
};

/// 原版表頭的高度，資料列從這裡開始算。
pub const TOP: f32 = 32.891;
const HEAD: f32 = 33.0;
/// 表頭與內文的字級。
pub const HEAD_SIZE: f32 = 11.52;
pub const SIZE: f32 = 13.12;
const EM: f32 = 0.6;

/// 欄寬照瀏覽器的規則：每欄先取內容需要的寬度，剩下的空間依比例分配。
pub struct Columns {
    widths: Vec<f32>,
    pub total: f32,
}

impl Columns {
    pub fn new(content: Vec<f32>, room: f32, least: f32) -> Self {
        let sum: f32 = content.iter().sum();
        let total = room.max(least).max(sum);
        Self {
            widths: content.iter().map(|width| width * total / sum).collect(),
            total,
        }
    }

    /// 一格。最後一欄吃下對齊像素時剩下的零頭。
    pub fn cell(&self, ix: usize, pad: f32) -> Div {
        let cell = ui::row().h_full().px(px(pad));
        if ix + 1 == self.widths.len() {
            cell.flex_1().min_w_0()
        } else {
            // 用左右邊緣相減，各欄取整數的誤差才不會累積。
            let edge = |ix: usize| {
                let left: f32 = self.widths[..ix].iter().sum();
                (left * 2.0).round() / 2.0
            };
            cell.w(px(edge(ix + 1) - edge(ix))).flex_none()
        }
    }
}

/// 內文文字的寬度；等寬字型每個字 0.6em。
pub fn text_width(text: &str) -> f32 {
    text.chars().count() as f32 * SIZE * EM
}

pub fn badge_width(text: &str) -> f32 {
    text.chars().count() as f32 * 11.0 * EM + 22.0
}

pub fn widest<'a>(texts: impl IntoIterator<Item = &'a str>) -> f32 {
    texts.into_iter().map(text_width).fold(0.0, f32::max)
}

pub fn head_label(text: &'static str, color: Hsla) -> Label {
    mono(text, HEAD_SIZE, ui::SEMIBOLD, color).spacing(0.4608)
}

pub fn cell_label(
    text: impl Into<SharedString>,
    weight: gpui_kit::FontWeight,
    color: Hsla,
) -> Label {
    mono(text, SIZE, weight, color)
}

/// 表頭那一列。GPUI 只能裁成矩形，所以自己做圓角才不會蓋到外框。
pub fn head(cells: impl IntoIterator<Item = AnyElement>, cx: &App) -> AnyElement {
    let colors = palette(cx);
    div()
        .flex()
        .h(px(HEAD))
        .pt(px(0.5))
        .rounded_t(px(5.0))
        .border_b_1()
        .border_color(colors.border)
        .bg(colors.surface_2)
        .children(cells)
        .into_any_element()
}

/// 圓角外框；放不下時在框內橫向捲動。
pub fn frame(
    id: &'static str,
    name: &'static str,
    (columns, room): (&Columns, f32),
    scroll: &ScrollHandle,
    rows: Vec<AnyElement>,
    cx: &App,
) -> impl IntoElement + use<> {
    let colors = palette(cx);
    let wide = columns.total > room + 0.5;
    div()
        .id(id)
        .test_support()
        .role(Role::Table)
        .aria_label(name)
        .relative()
        .rounded(px(6.0))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_1)
        .pb(px(0.5))
        .child(
            div()
                .id("rows")
                .w_full()
                .when(wide, |area| {
                    area.overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .track_scroll(scroll)
                        .pb(px(GUTTER))
                })
                .child(ui::column().w(px(columns.total)).children(rows)),
        )
        .when(wide, |frame| {
            frame.child(scrollbar("rows-bar", scroll, false, cx))
        })
}

pub fn badge(text: impl Into<SharedString>, strong: bool, cx: &App) -> Div {
    let colors = palette(cx);
    let (ground, edge, tint) = if strong {
        (
            color(0x9b51e0, 0.1),
            color(0x9b51e0, 0.2),
            colors.badge_text,
        )
    } else {
        (
            colors.is(color(0xffffff, 0.05), color(0x0f172a, 0.05)),
            colors.border,
            colors.text,
        )
    };
    tinted(ground, edge).child(mono(text, 11.0, ui::MEDIUM, tint))
}

pub fn tinted(ground: Hsla, edge: Hsla) -> Div {
    ui::row()
        .h(px(24.0))
        .flex_none()
        .px(px(10.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(edge)
        .bg(ground)
}

/// 沒有官方價格的用量不可以看起來像免費。第二個值是跟在金額後面的標示。
pub fn cost_text(cost: f64, unpriced: u64, cx: &App) -> (String, Option<String>) {
    match (cost > 0.0, unpriced > 0) {
        (false, true) => (t(k::UNPRICED, cx).to_string(), None),
        (true, true) => (format::cost(cost), Some(format!("+{}", t(k::UNPRICED, cx)))),
        _ => (format::cost(cost), None),
    }
}

pub struct Cost {
    text: String,
    note: Option<String>,
}

impl Cost {
    pub fn new(cost: f64, unpriced: u64, cx: &App) -> Self {
        let (text, note) = cost_text(cost, unpriced, cx);
        Self { text, note }
    }

    pub fn width(&self, window: &gpui_kit::Window, cx: &App) -> f32 {
        let (text, note) = self.labels(cx);
        text.width(window, cx) + note.map_or(0.0, |note| note.width(window, cx) + 6.0)
    }

    fn labels(&self, cx: &App) -> (Label, Option<Label>) {
        let gold = palette(cx).gold;
        let note = self.note.clone();
        (
            cell_label(self.text.clone(), ui::BOLD, gold),
            note.map(|note| mono(note, 11.52, ui::SEMIBOLD, gold)),
        )
    }

    pub fn element(&self, cx: &App) -> Div {
        let (text, note) = self.labels(cx);
        ui::row().gap(px(6.0)).child(text).children(note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 原版 1440 寬時每日彙總表量到的欄寬。
    #[test]
    fn columns_share_the_room_like_a_browser_table() {
        let content = vec![98.734, 71.344, 71.344, 71.344, 71.344, 71.344, 141.39];
        let columns = Columns::new(content.clone(), 1024.0, 940.0);
        for (ours, theirs) in columns.widths.iter().zip([169.39, 122.39]) {
            assert!((ours - theirs).abs() < 0.1, "{ours} {theirs}");
        }
        assert!((columns.widths[6] - 242.656).abs() < 0.1);
        assert_eq!(Columns::new(content, 700.0, 940.0).total, 940.0);
    }
}
