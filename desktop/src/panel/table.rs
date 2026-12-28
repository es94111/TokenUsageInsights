//! 表格的共用外觀：外框、表頭、欄寬、資料列與徽章。

use super::{GUTTER, scrollbar};
use crate::{
    calc::format,
    i18n::{Key, k, m, t},
    theme::{color, mix, palette},
    ui::{self, Hot, Label, icon, label, mono},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};

/// 可以排序的表頭在文字後面多出的寬度：一個空白、4 的間隔與 16 寬的箭頭區。
pub const ARROW: f32 = HEAD_SIZE * 0.6 + 0.4608 + 4.0 + 16.0;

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

    /// 每一欄的寬度已經決定，放不下就捲動。
    pub fn fixed(widths: Vec<f32>) -> Self {
        let total = widths.iter().sum();
        Self { widths, total }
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

/// 表頭折成兩行時的高度，以及比平常多出來的部分。
const TALL: f32 = 47.0;
pub const EXTRA: f32 = TALL - HEAD;

/// 文字可以折行的表頭。
pub fn tall_head(cells: impl IntoIterator<Item = AnyElement>, cx: &App) -> AnyElement {
    head_of(TALL, cells, cx)
}

pub fn head(cells: impl IntoIterator<Item = AnyElement>, cx: &App) -> AnyElement {
    head_of(HEAD, cells, cx)
}

/// 表頭那一列。GPUI 只能裁成矩形，所以自己做圓角才不會蓋到外框。
fn head_of(height: f32, cells: impl IntoIterator<Item = AnyElement>, cx: &App) -> AnyElement {
    let colors = palette(cx);
    div()
        .flex()
        .h(px(height))
        .pt(px(0.5))
        .rounded_t(px(5.0))
        .border_b_1()
        .border_color(colors.border)
        .bg(colors.surface_2)
        .children(cells)
        .into_any_element()
}

/// 點一下就排序的表頭。`sorted` 是目前的方向，沒有以這一欄排序時是 `None`。
pub fn sort_head(
    (group, ix): (&'static str, usize),
    columns: &Columns,
    name: Key,
    sorted: Option<bool>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    const PAD: f32 = 10.0;
    let colors = palette(cx);
    let hot = Hot::new((group, ix), 200, window, cx);
    let lit = if sorted.is_some() { 1.0 } else { hot.t };
    let ground = mix(colors.surface_2, colors.accent, 0.08);
    let faint = color(if colors.dark { 0xffffff } else { 0x000000 }, 1.0)
        .alpha((0.15 + 0.2 * hot.t) * 0.38);
    let name = t(name, cx);
    let arrows = match sorted {
        Some(rising) => {
            let (glyph, shift) = if rising {
                ("chevron-up", -1.0)
            } else {
                ("chevron-down", 1.0)
            };
            let glyph = icon(glyph, 11.2, colors.accent);
            ui::row().child(glyph.relative().top(px(shift)))
        }
        None => ui::column()
            .items_center()
            .child(icon("chevron-up", 8.6, faint).mb(px(-4.0)))
            .child(icon("chevron-down", 8.6, faint)),
    };
    hot.bind(columns.cell(ix, PAD))
        .role(Role::ColumnHeader)
        .aria_label(match sorted {
            Some(true) => format!("{name} ↑"),
            Some(false) => format!("{name} ↓"),
            None => name.to_string(),
        })
        .aria_selected(sorted.is_some())
        .on_click(click)
        .relative()
        .when(ix == 0, |cell| cell.rounded_tl(px(5.0)))
        .when(ix + 1 == columns.widths.len(), |cell| {
            cell.rounded_tr(px(5.0))
        })
        .bg(ground.opacity(lit))
        .child(head_label(name, mix(colors.secondary, colors.accent, lit)))
        .child(arrows.ml(px(ARROW - 16.0)).w(px(16.0)).justify_center())
        // 表頭貼著外框，畫在外面會被裁掉。
        .children(hot.focused.then(|| ui::inner_ring(4.0, cx)))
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
                // 不需要捲動時，捲動區域沒有大小，不可以拿來計算。
                .children(wide.then(|| ui::enter(ui::Area::Table(scroll.clone()))))
                .child(ui::column().w(px(columns.total)).children(rows))
                .children(wide.then(ui::leave)),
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
        (badge_ground(cx), colors.border, colors.text)
    };
    tinted(ground, edge).child(mono(text, 11.0, ui::MEDIUM, tint))
}

pub fn badge_ground(cx: &App) -> Hsla {
    palette(cx).is(color(0xffffff, 0.05), color(0x0f172a, 0.05))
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
    /// 完全沒有價格，`text` 是「未計價」。
    missing: bool,
    /// 沒有價格的用量。
    hint: Option<SharedString>,
    color: Hsla,
}

impl Cost {
    pub fn new(cost: f64, unpriced: u64, cx: &App) -> Self {
        let (text, note) = cost_text(cost, unpriced, cx);
        let hint = (unpriced > 0).then(|| {
            let tokens = format::token(unpriced as f64);
            m::unpriced_hint(crate::i18n::lang(cx), tokens).into()
        });
        Self {
            text,
            missing: note.is_none() && unpriced > 0,
            note,
            hint,
            color: palette(cx).gold,
        }
    }

    /// 金額的顏色；「未計價」固定是金色。
    pub fn color(self, color: Hsla) -> Self {
        Self { color, ..self }
    }

    /// 給螢幕報讀軟體的文字，和畫面相同。
    pub fn spoken(&self) -> String {
        match &self.note {
            Some(note) => format!("{} {note}", self.text),
            None => self.text.clone(),
        }
    }

    pub fn width(&self, window: &gpui_kit::Window, cx: &App) -> f32 {
        let (text, note) = self.labels(cx);
        text.width(window, cx) + note.map_or(0.0, |note| note.width(window, cx) + 6.0)
    }

    /// 把「+未計價」拆出來放在別的地方。
    pub fn split(mut self, cx: &App) -> (Self, Option<Label>) {
        let (_, note) = self.labels(cx);
        self.note = None;
        (self, note)
    }

    fn labels(&self, cx: &App) -> (Label, Option<Label>) {
        let gold = palette(cx).gold;
        let note = self.note.clone();
        (
            cell_label(
                self.text.clone(),
                ui::BOLD,
                if self.missing { gold } else { self.color },
            ),
            note.map(|note| mono(note, 11.52, ui::SEMIBOLD, gold)),
        )
    }

    pub fn element(&self, id: (&'static str, usize), cx: &App) -> impl IntoElement + use<> {
        let (text, note) = self.labels(cx);
        ui::row()
            .id(id)
            .gap(px(6.0))
            .when_some(self.hint.clone(), |cost, hint| cost.tooltip(ui::hint(hint)))
            .child(text)
            .children(note)
    }
}

pub(super) fn plain_head(columns: &Columns, keys: &[Key], cx: &App) -> AnyElement {
    let colors = palette(cx);
    let cells = keys.iter().enumerate().map(|(ix, key)| {
        columns
            .cell(ix, 10.0)
            .child(head_label(t(*key, cx), colors.secondary))
            .into_any_element()
    });
    head(cells, cx)
}

/// 滑過時上移 1 並變色的一列。
pub(super) fn plain_row(
    hot: &Hot,
    height: f32,
    last: bool,
    cx: &App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<Div>> {
    let colors = palette(cx);
    hot.watch(div())
        .relative()
        .top(px(if hot.on { -1.0 } else { 0.0 }))
        .h(px(height))
        .flex()
        // 和下框線一樣寬，內容才會在整列的正中間。
        .pt(px(1.0))
        .border_b_1()
        .border_color(if last {
            gpui_kit::transparent_black()
        } else {
            colors.border
        })
        .when(last, |row| row.rounded_b(px(5.0)))
        .bg(colors.surface_selected.opacity(hot.t))
}

pub(super) fn placeholder(text: &'static str, cx: &App) -> AnyElement {
    ui::row()
        .h(px(64.0))
        .justify_center()
        .child(label(text, 13.12, ui::REGULAR, palette(cx).muted))
        .into_any_element()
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
