//! 表格的共用外觀：外框、表頭、欄寬、資料列與徽章。

use super::{GUTTER, scrollbar};
use crate::{
    calc::format,
    chart::kline,
    i18n::{Key, k, m, t},
    select,
    theme::{color, mix, palette},
    ui::{self, Hot, Label, icon, label, mono, slot},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};

/// 可以排序的表頭在文字後面多出的寬度：一個空白、4 的間隔與 16 寬的箭頭區。
pub const ARROW: f32 = HEAD_SIZE * 0.6 + 0.4608 + 4.0 + 16.0;

/// 原版表頭的高度，資料列從這裡開始算。
pub const TOP: f32 = 32.891;
const HEAD: f32 = 33.0;
/// 表頭每多一行文字增加的高度。
pub const LINE: f32 = 14.4;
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

    /// 每欄有最窄（文字折行）與最寬的寬度。放不下最寬的時候，依兩者的差距分配。
    pub fn between(narrow: Vec<f32>, wide: Vec<f32>, room: f32, least: f32) -> Self {
        let total = room.max(least);
        let (short, long) = (narrow.iter().sum::<f32>(), wide.iter().sum::<f32>());
        if long <= total + 0.5 {
            return Self::new(wide, room, least);
        }
        let part = ((total - short) / (long - short)).max(0.0);
        let widths = narrow.iter().zip(&wide);
        Self::fixed(widths.map(|(a, b)| a + (b - a) * part).collect())
    }

    /// 每一欄的寬度已經決定，放不下就捲動。
    pub fn fixed(widths: Vec<f32>) -> Self {
        let total = widths.iter().sum();
        Self { widths, total }
    }

    pub fn width(&self, ix: usize) -> f32 {
        self.widths[ix]
    }

    /// 一格。最後一欄吃下對齊像素時剩下的零頭。
    pub fn cell(&self, ix: usize, pad: f32) -> Div {
        let cell = ui::row().h_full().px(px(pad)).child(select::cell(ix));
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

/// 表頭有 `lines` 行文字時的高度。
pub fn top(lines: usize) -> f32 {
    TOP + LINE * lines.saturating_sub(1) as f32
}

/// 文字可以折行的表頭。
pub fn tall_head(
    lines: usize,
    cells: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> AnyElement {
    head_of(slot(0.0, top(lines), 0), cells, cx)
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

/// 滑鼠停留時顯示 `hint`。
pub fn hinted(id: impl Into<ElementId>, element: Div, hint: Option<SharedString>) -> AnyElement {
    match hint {
        Some(hint) => (element.id(id).tooltip(ui::hint(hint))).into_any_element(),
        None => element.into_any_element(),
    }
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
    if cost <= 0.0 && unpriced > 0 {
        return (t(k::UNPRICED, cx).to_string(), None);
    }
    (format::cost(cost), kline::missing(cost, unpriced, cx))
}

/// 費用卡與說明裡的「推估 $1.23」。
pub fn estimated(cost: f64, cx: &App) -> String {
    let cost = match cost {
        // 不到一分錢時顯示更多位數，否則看起來像沒有費用。
        cost if cost < 0.01 => format::chart_cost(cost),
        cost => format::cost(cost),
    };
    m::estimated_note(crate::i18n::lang(cx), cost)
}

#[derive(Debug)]
pub struct Cost {
    text: String,
    /// 跟在金額後面的「推估」或「含推估」。
    guess: Option<&'static str>,
    note: Option<String>,
    /// 完全沒有價格，`text` 是「未計價」。
    missing: bool,
    /// 沒有價格的用量，以及只能推估的金額。
    hint: Option<SharedString>,
    color: Hsla,
}

impl Cost {
    pub fn new(cost: f64, estimate: f64, unpriced: u64, cx: &App) -> Self {
        let (text, note) = cost_text(cost, unpriced, cx);
        let guess = kline::guess(cost, estimate, cx);
        let mut hints = Vec::new();
        if unpriced > 0 {
            let tokens = format::token(unpriced as f64);
            hints.push(m::unpriced_hint(crate::i18n::lang(cx), tokens));
        }
        if guess.is_some() {
            hints.push(estimated(estimate, cx));
            hints.push(t(k::COST_NOTE_HINT, cx).into());
        }
        let hint = (!hints.is_empty()).then(|| hints.join("\n").into());
        Self {
            text,
            guess,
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

    /// 金額與標示放在同一行，`folds` 時放不下的標示折到下一行。
    pub fn line(
        &self,
        id: impl Into<ElementId>,
        text: Label,
        size: f32,
        folds: bool,
        cx: &App,
    ) -> AnyElement {
        let colors = palette(cx);
        let mark = |text: String, tint| label(text, size, ui::SEMIBOLD, tint).cut();
        let guess = self.guess.map(|text| mark(text.into(), colors.muted));
        let note = self.note.clone().map(|text| mark(text, colors.gold));
        ui::row()
            .id(id)
            .test_support()
            .role(Role::Label)
            .aria_label(self.spoken())
            .gap_x(px(5.0))
            .map(|line| {
                if folds {
                    line.min_w_0().flex_wrap()
                } else {
                    line.flex_none()
                }
            })
            .when_some(self.hint.clone(), |cost, hint| cost.tooltip(ui::hint(hint)))
            .child(text)
            .children(guess)
            .children(note)
            .into_any_element()
    }

    pub fn text(&self) -> String {
        self.text.clone()
    }

    /// 給螢幕報讀軟體的文字，和畫面相同。
    pub fn spoken(&self) -> String {
        let mut spoken = self.text.clone();
        for note in self.guess.into_iter().chain(self.note.as_deref()) {
            spoken.push(' ');
            spoken.push_str(note);
        }
        spoken
    }

    pub fn width(&self, window: &gpui_kit::Window, cx: &App) -> f32 {
        let (text, notes) = self.labels(cx);
        text.width(window, cx).max(notes_width(&notes, window, cx))
    }

    /// 把標示拆出來放在別的地方。
    pub fn split(mut self, cx: &App) -> (Self, Vec<Label>) {
        let (_, notes) = self.labels(cx);
        (self.guess, self.note) = (None, None);
        (self, notes)
    }

    /// 只看金額的寬度。表格要和沒有標示時一樣寬，標示改用 [`Cost::within`] 排。
    pub fn plain_width(&self, window: &gpui_kit::Window, cx: &App) -> f32 {
        self.labels(cx).0.width(window, cx)
    }

    /// 標示在 `room` 裡要排成幾行。
    pub fn note_lines(&self, room: f32, window: &Window, cx: &App) -> usize {
        let (_, notes) = self.labels(cx);
        if notes_width(&notes, window, cx) > room {
            notes.len()
        } else {
            1
        }
    }

    /// 欄位不夠寬時，兩個標示排成兩行。
    pub fn within(
        &self,
        id: (&'static str, usize),
        room: f32,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let (text, notes) = self.labels(cx);
        let tall = notes_width(&notes, window, cx) > room;
        let notes = (!notes.is_empty()).then(|| stacked_notes(notes, tall, true));
        ui::column()
            .id(id)
            .flex_none()
            .items_end()
            .when_some(self.hint.clone(), |cost, hint| cost.tooltip(ui::hint(hint)))
            .child(text)
            .children(notes)
    }

    fn labels(&self, cx: &App) -> (Label, Vec<Label>) {
        let colors = palette(cx);
        let small = |text: String, tint| mono(text, 10.0, ui::SEMIBOLD, tint).height(12.0);
        let guess = self.guess.map(|text| small(text.into(), colors.muted));
        let note = self.note.clone().map(|text| small(text, colors.gold));
        let tint = if self.missing {
            colors.gold
        } else {
            self.color
        };
        (
            cell_label(self.text.clone(), ui::BOLD, tint),
            guess.into_iter().chain(note).collect(),
        )
    }

    /// 標示放在金額下方，金額才能上下對齊。
    pub fn element(&self, id: (&'static str, usize), cx: &App) -> impl IntoElement + use<> {
        self.aligned(id, false, cx)
    }

    /// 金額靠右的表格。
    pub fn at_end(&self, id: (&'static str, usize), cx: &App) -> impl IntoElement + use<> {
        self.aligned(id, true, cx)
    }

    fn aligned(&self, id: (&'static str, usize), end: bool, cx: &App) -> impl IntoElement + use<> {
        let (text, notes) = self.labels(cx);
        let notes = (!notes.is_empty()).then(|| ui::row().gap(px(4.0)).children(notes));
        ui::column()
            .id(id)
            .flex_none()
            .when(end, |cost| cost.items_end())
            .when_some(self.hint.clone(), |cost, hint| cost.tooltip(ui::hint(hint)))
            .child(text)
            .children(notes)
    }
}

pub fn notes_width(notes: &[Label], window: &Window, cx: &App) -> f32 {
    let gaps = 4.0 * notes.len().saturating_sub(1) as f32;
    let notes: f32 = notes.iter().map(|note| note.width(window, cx)).sum();
    notes + gaps
}

pub fn stacked_notes(notes: Vec<Label>, tall: bool, end: bool) -> Div {
    if tall {
        ui::column()
            .when(end, |notes| notes.items_end())
            .children(notes)
    } else {
        ui::row().gap(px(4.0)).children(notes)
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
        .top(px(-hot.jump()))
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
    placeholder_in(text, palette(cx).muted, cx)
}

pub(super) fn placeholder_in(text: &'static str, tint: Hsla, _: &App) -> AnyElement {
    ui::row()
        .h(px(64.0))
        .justify_center()
        .child(label(text, 13.12, ui::REGULAR, tint))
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

    /// 原版韓文分佈表量到的欄寬：900 寬時折行，並把剩下的空間分給折行的欄。
    #[test]
    fn folded_columns_share_what_is_left() {
        let narrow = vec![166.1, 67.6, 63.2, 63.2, 63.2, 63.2, 120.0, 63.2, 120.0];
        let mut wide = narrow.clone();
        (wide[1], wide[7]) = (85.4, 109.3);
        let columns = Columns::between(narrow.clone(), wide.clone(), 800.0, 760.0);
        assert!((columns.total - 800.0).abs() < 0.1);
        for (ours, theirs) in [(1, 70.4), (7, 70.5)] {
            let ours = columns.widths[ours];
            assert!((ours - theirs).abs() < 0.3, "{ours} {theirs}");
        }
        // 連最窄的寬度都放不下時就捲動。
        let columns = Columns::between(narrow, wide, 684.0, 760.0);
        assert!((columns.total - 789.7).abs() < 0.1);
    }
}
