//! 卡片、標題與上方的五張指標卡。

use crate::{
    calc::format,
    i18n::{self, k, m, t},
    select,
    theme::{color, mix, palette},
    ui::{self, Hot, icon, label},
};
use gpui_kit::{
    App, Div, IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use token_usage_insights::reporting::DaySummary;

/// 內容到卡片邊緣的距離（含框線），以及表格外框再往內的 1px。
const INSET: f32 = 25.0;
pub(super) const TABLE_INSET: f32 = (INSET + 1.0) * 2.0;

pub(super) fn card(cx: &App) -> Div {
    let colors = palette(cx);
    ui::column()
        .p(px(24.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_1)
        .child(select::block())
}

pub(super) fn heading(text: &'static str, cx: &App) -> ui::Label {
    label(text, 15.68, ui::BOLD, palette(cx).text)
}

pub(super) fn pill(cx: &App) -> Div {
    let colors = palette(cx);
    ui::row()
        .flex_none()
        .px(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_2)
}

pub(super) struct Stat {
    pub id: &'static str,
    pub icon: &'static str,
    pub label: String,
    pub value: String,
    pub notes: Vec<String>,
    /// 滑鼠停留時的說明。
    pub hint: Option<String>,
}

impl Stat {
    pub fn new(
        id: &'static str,
        icon: &'static str,
        label: impl Into<String>,
        value: String,
    ) -> Self {
        Self {
            id,
            icon,
            label: label.into(),
            value,
            notes: Vec::new(),
            hint: None,
        }
    }

    pub fn note(mut self, note: String) -> Self {
        self.notes.push(note);
        self
    }

    pub fn hint(self, hint: String) -> Self {
        let hint = Some(hint);
        Self { hint, ..self }
    }

    /// 費用那一張。只能推估或沒有價格的部分要寫出來。
    pub fn cost(sum: &DaySummary, cx: &App) -> Self {
        let language = i18n::lang(cx);
        let value = format::cost(sum.total_cost_usd);
        let mut stat = Self::new("card-cost", "cost", t(k::ESTIMATED_COST_LABEL, cx), value);
        if sum.unpriced_tokens > 0 {
            let tokens = format::token(sum.unpriced_tokens as f64);
            stat = stat.note(m::unpriced_note(language, tokens));
        }
        if sum.estimated_cost_usd > 0.0 {
            stat = stat.note(super::table::estimated(sum.estimated_cost_usd, cx));
        }
        if !stat.notes.is_empty() {
            stat = stat.hint(t(k::COST_NOTE_HINT, cx).into());
        }
        stat
    }
}

/// 視窗夠寬時固定一列五張，否則每張至少 240。
pub(super) fn stats(stats: [Stat; 5], room: f32, window: &mut Window, cx: &mut App) -> Div {
    let columns = if f32::from(window.viewport_size().width) > 1180.0 {
        5.0
    } else {
        ((room + 12.0) / 252.0).floor().clamp(1.0, 5.0)
    };
    let columns = columns as usize;
    // 視窗不夠寬時，圖示那一格比較大。
    let side = if f32::from(window.viewport_size().width) > 1180.0 {
        34.0
    } else {
        46.0
    };
    let mut stats = stats.into_iter().peekable();
    let mut rows = Vec::new();
    while stats.peek().is_some() {
        let row: Vec<_> = stats.by_ref().take(columns).collect();
        // 同一列都和說明最高的那一張一樣高。
        let notes = row.iter().flat_map(|stat| &stat.notes);
        let note = notes.map(|note| note_label(note.clone(), cx).tall(cx));
        let extra = note.map(|tall| tall + 4.0).fold(0.0, f32::max);
        // 空位的內距和框線要和卡片相同，平分後才會一樣寬。
        let empty = (row.len()..columns).map(|_| div().flex_1().min_w_0().px(px(17.0)));
        let cards: Vec<_> = row
            .into_iter()
            .map(|stat| stat_card(stat, extra, side, window, cx).into_any_element())
            .collect();
        // 由版面平分，各自取整數會讓後面的卡片越來越偏。
        rows.push(div().flex().gap(px(12.0)).children(cards).children(empty));
    }
    ui::column().gap(px(12.0)).children(rows)
}

fn note_label(note: String, cx: &App) -> ui::Label {
    label(note, 11.0, ui::REGULAR, palette(cx).muted)
}

fn stat_card(
    stat: Stat,
    extra: f32,
    side: f32,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let colors = palette(cx);
    let hot = Hot::new(stat.id, 180, window, cx);
    let (ground, edge) = match stat.id {
        "card-total" => (colors.surface_selected, color(0x00d2e0, 0.32)),
        "card-cost" => (
            colors.surface_selected,
            colors.is(color(0xf6be4f, 0.45), color(0xd97706, 0.15)),
        ),
        _ => (
            mix(colors.surface_1, colors.surface_2, hot.t),
            mix(colors.border, colors.border_strong, hot.t),
        ),
    };
    let size = (f32::from(window.viewport_size().width) * 0.02).clamp(20.0, 28.0);
    let name = SharedString::from(stat.label);
    let spoken = format!("{name} {} {}", stat.value, stat.notes.join(" · "));
    // 兩行說明要放進同樣高度的卡片，所以行距小一點。
    let many = stat.notes.len() > 1;
    let gap = [0.0, 4.0, 2.0][stat.notes.len().min(2)];
    let notes = stat.notes.into_iter().map(|note| {
        let note = note_label(note, cx);
        if many { note.height(14.0) } else { note }.cut()
    });
    hot.watch(ui::row())
        .when_some(stat.hint, |card, hint| card.tooltip(ui::hint(hint.into())))
        .role(Role::Group)
        .aria_label(spoken.trim_end().to_string())
        .relative()
        .top(px(-hot.lift()))
        .flex_1()
        .min_w_0()
        .h(px((12.65 + 3.0 + size * 1.05 + extra).max(side) + 30.0))
        .px(px(16.0))
        .gap(px(6.0))
        .rounded(px(14.0))
        .border_1()
        .border_color(edge)
        .bg(ground)
        .child(select::block())
        .child(
            div()
                .size(px(side))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .child(icon(stat.icon, 18.4, colors.accent)),
        )
        .child(
            ui::column()
                .flex_1()
                .min_w_0()
                .child(
                    label(name, 11.0, ui::MEDIUM, colors.secondary)
                        .height(12.65)
                        .cut(),
                )
                .child(
                    div()
                        .mt(px(3.0))
                        .mb(px(gap))
                        .child(label(stat.value, size, ui::BOLD, colors.text).height(size * 1.05)),
                )
                .children(notes),
        )
}
