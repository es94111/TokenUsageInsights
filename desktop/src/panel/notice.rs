//! 沒有資料或讀取失敗時的整頁說明。

use super::{Panel, cards::card};
use crate::{
    agents,
    i18n::{self, k, m, t, t_agent},
    report::{Page, Period, is_all},
    select,
    text::spans::Spans,
    theme::{MONO, SANS, mix, palette},
    ui::{self, Hot, icon, label, logo},
};
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, TestSupportExt as _, TextLayout, TextRun, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};

impl Panel {
    /// 這段期間沒有資料，或這個 Agent 從來沒有資料。
    pub(super) fn no_data(&self, page: &Page, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let agent = &page.query.agent;
        let never = page.known.is_empty();
        let language = i18n::lang(cx);
        let period = page.query.period.text().unwrap_or_default();
        let (title, text) = if never {
            (
                t_agent(k::EMPTY_TITLE, agent, cx).to_string(),
                k::EMPTY_DESC,
            )
        } else {
            let name = whole_name(agent, cx);
            match page.query.period {
                Period::Day(_) => (
                    m::no_data_for_date(language, name, period),
                    k::NO_DATA_FOR_DATE_DESC,
                ),
                Period::Month(_) | Period::Range(..) => (
                    m::no_data_for_month(language, name, period),
                    k::NO_DATA_FOR_MONTH_DESC,
                ),
                Period::Year(_) => (
                    m::no_data_for_year(language, name, period),
                    k::NO_DATA_FOR_YEAR_DESC,
                ),
            }
        };
        let text = t_agent(text, agent, cx);
        let side = if never { 40 } else { 56 };
        let picture = div()
            .size(px(46.0))
            .mb(px(if never { 12.0 } else { 16.0 }))
            .flex()
            .items_center()
            .justify_center()
            .child(logo(agent, side, cx))
            .into_any_element();
        self.notice(
            picture,
            title,
            text,
            never,
            t_agent(k::BTN_EMPTY_SETUP, agent, cx).into(),
            window,
            cx,
        )
    }

    /// 第一次讀取就失敗，沒有舊畫面可以留著。
    pub(super) fn failed(
        &self,
        error: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let picture = div()
            .mb(px(16.0))
            .child(icon("alert", 40.0, palette(cx).red))
            .into_any_element();
        let title = t(self.failure(), cx).to_string();
        self.notice(picture, title, &error, false, None, window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn notice(
        &self,
        picture: AnyElement,
        title: String,
        text: &str,
        left: bool,
        guide: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let guide = guide.map(|name| {
            big_button("guide", name, true, true, window, cx)
                .on_click(cx.listener(|this, _, window, cx| this.open_guide(window, cx)))
        });
        let again = big_button(
            "again",
            t(k::BTN_EMPTY_REFRESH, cx),
            false,
            true,
            window,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.fetch(cx)));
        let spoken = SharedString::from(format!("{title}。{text}"));
        div().flex().justify_center().pt(px(40.0)).child(
            card(cx)
                .id("notice")
                .test_support()
                .role(Role::Status)
                .aria_label(spoken)
                .w_full()
                .max_w(px(760.0))
                .p(px(52.0))
                .when(!left, |card| card.items_center())
                .child(picture)
                .child(
                    div()
                        .text_size(px(28.0))
                        .line_height(px(37.0))
                        .when(!left, |title| title.text_center())
                        .child(heading(&title, colors.text, cx)),
                )
                .child(
                    div()
                        .mt(px(12.0))
                        .mb(px(32.0))
                        .max_w(px(if left { 558.0 } else { 654.0 }))
                        .text_size(px(15.0))
                        .line_height(px(24.0))
                        .when(!left, |text| text.text_center())
                        .child(prose(text, colors.secondary, cx)),
                )
                .child(
                    ui::row()
                        .w_full()
                        .justify_center()
                        .gap(px(16.0))
                        .children(guide)
                        .child(again),
                ),
        )
    }
}

fn whole_name(agent: &str, cx: &App) -> String {
    if is_all(agent) {
        t(k::ALL_AGENTS_LABEL, cx).to_string()
    } else {
        agents::name(agent)
    }
}

/// 可以折行的標題。
fn heading(text: &str, color: gpui_kit::Hsla, cx: &App) -> Div {
    let run = TextRun {
        len: text.len(),
        font: i18n::font(SANS, FontWeight::EXTRA_BOLD, cx),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    lines(text.to_string().into(), vec![run])
}

/// 可以換行的文字，`` ` `` 之間是等寬字。
pub(super) fn prose(text: &str, color: gpui_kit::Hsla, cx: &App) -> Div {
    let mut runs = Vec::new();
    for (ix, part) in text.split('`').enumerate() {
        if !part.is_empty() {
            let family = if ix % 2 == 1 { MONO } else { SANS };
            runs.push(TextRun {
                len: part.len(),
                font: i18n::font(family, ui::REGULAR, cx),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    }
    lines(text.replace('`', "").into(), runs)
}

fn lines(text: SharedString, runs: Vec<TextRun>) -> Div {
    let shown = StyledText::new(text.clone()).with_runs(runs);
    let layout = shown.layout().clone();
    let marks = canvas(
        |_, _, _| {},
        move |_, _, window, cx| note_lines(&text, &layout, window, cx),
    );
    let marks = marks.absolute().inset_0();
    div().relative().child(marks).child(shown)
}

/// 把折好的每一行交給選取。
fn note_lines(text: &SharedString, layout: &TextLayout, window: &mut Window, cx: &App) {
    let height = layout.line_height();
    let ends = text.char_indices().map(|(ix, _)| ix).chain([text.len()]);
    let mut rows: Vec<Vec<(usize, gpui_kit::Point<gpui_kit::Pixels>)>> = Vec::new();
    for ix in ends {
        let Some(at) = layout.position_for_index(ix) else {
            continue;
        };
        match rows.last_mut().filter(|row| row[0].1.y == at.y) {
            Some(row) => row.push((ix, at)),
            None => rows.push(vec![(ix, at)]),
        }
    }
    let count = rows.len();
    for (row, stops) in rows.iter().enumerate() {
        let (start, origin) = stops[0];
        let end = rows.get(row + 1).map_or(text.len(), |next| next[0].0);
        let stops: Vec<_> = (stops.iter())
            .map(|(ix, at)| (ix - start, f32::from(at.x - origin.x)))
            .collect();
        let width = stops.last().map_or(0.0, |stop| stop.1);
        // 折行的地方，最後一個字的右緣看不出來，用半個字高估計。
        let last = row + 1 == count;
        let width = if last {
            width
        } else {
            width + f32::from(height) * 0.6
        };
        let place = gpui_kit::Bounds {
            origin,
            size: gpui_kit::size(px(width), height),
        };
        let part = SharedString::from(text[start..end].to_string());
        // 結尾那一個不是字，只用來量寬度。
        let stops = stops.into_iter().filter(|stop| stop.0 < part.len());
        let stops: Vec<_> = stops.collect();
        let length = part.len();
        let letters = move || -> select::Letters {
            std::rc::Rc::new(move || Spans::forward(stops.clone(), width, length))
        };
        select::note(&part, place, !last, letters, window, cx);
    }
}

pub(super) fn big_button(
    id: &'static str,
    name: &'static str,
    primary: bool,
    enabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<Div>> {
    let colors = palette(cx);
    let hot = Hot::new(id, 180, window, cx);
    let (ground, edge, tint, weight) = if primary && !enabled {
        // 整個按鈕疊上 45% 的不透明度；分開算顏色，文字與框線才不會各自變淡。
        let faint = |color| mix(colors.surface_1, color, 0.45);
        let ground = faint(colors.accent);
        (ground, ground, faint(colors.app), ui::BOLD)
    } else if primary {
        (colors.accent, colors.accent, colors.app, ui::BOLD)
    } else {
        (
            mix(colors.surface_1, colors.surface_hover, hot.t),
            mix(colors.border, colors.accent, hot.t),
            mix(colors.secondary, colors.accent, hot.t),
            ui::SEMIBOLD,
        )
    };
    hot.bind(ui::row())
        .role(Role::Button)
        .aria_label(name)
        .relative()
        .top(px(if enabled { -hot.lift() } else { 0.0 }))
        .when(!enabled, |button| button.cursor_not_allowed())
        .px(px(28.0))
        // 高度跟著文字：上下內距 12 加框線。
        .h(px(label(name, 14.0, weight, tint).tall(cx) + 26.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(edge)
        .bg(ground)
        .active(|style| style.top(px(0.0)))
        .child(label(name, 14.0, weight, tint))
        .children(hot.outer_ring(8.0, cx))
}
