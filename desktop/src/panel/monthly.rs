//! 月報的內容：指標卡、Agent 分佈、兩張圖與三個表格。

use super::{
    Panel,
    table::{
        self, Columns, Cost, badge, badge_width, cell_label, frame, head, head_label, text_width,
        widest,
    },
};
use crate::{
    agents,
    calc::format,
    chart::stacked::Metric,
    i18n::{self, Key, k, m, t, t_agent},
    report::{Page, is_all},
    theme::{MONO, SANS, color, mix, palette},
    ui::{self, Hot, framed_logo, icon, label, logo, mono, slot},
};
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, TestSupportExt as _, TextRun, Window, div, prelude::FluentBuilder as _, px,
};
use std::cmp::Reverse;
use token_usage_insights::handlers::{MonthlyDailyBreakdown, MonthlyDetailsResponse};

/// 內容到卡片邊緣的距離（含框線），以及表格外框再往內的 1px。
const CARD_INSET: f32 = 25.0;
pub(super) const TABLE_INSET: f32 = (CARD_INSET + 1.0) * 2.0;

pub(super) fn day_labels(days: &[MonthlyDailyBreakdown]) -> Vec<SharedString> {
    days.iter()
        .map(|day| day.date.get(5..).unwrap_or(&day.date).to_string().into())
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum By {
    Date,
    Input,
    Output,
    Reasoning,
    Cache,
    Total,
    Cost,
}

#[derive(Clone, Copy)]
pub(super) struct Sort {
    by: By,
    rising: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            by: By::Date,
            rising: false,
        }
    }
}

impl Sort {
    fn pick(&mut self, by: By) {
        self.rising = self.by == by && !self.rising;
        self.by = by;
    }

    fn apply(self, days: &mut [&MonthlyDailyBreakdown]) {
        let value = |day: &MonthlyDailyBreakdown| match self.by {
            By::Date => 0.0,
            By::Input => day.total_input_tokens as f64,
            By::Output => day.total_output_tokens as f64,
            By::Reasoning => day.total_reasoning_tokens as f64,
            By::Cache => day.total_cache_read_tokens as f64,
            By::Total => day.total_tokens as f64,
            By::Cost => day.cost_usd,
        };
        days.sort_by(|a, b| {
            let order = value(a).total_cmp(&value(b)).then(a.date.cmp(&b.date));
            if self.rising { order } else { order.reverse() }
        });
    }
}

fn card(cx: &App) -> Div {
    let colors = palette(cx);
    ui::column()
        .p(px(24.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_1)
}

fn heading(text: &'static str, cx: &App) -> ui::Label {
    label(text, 15.68, ui::BOLD, palette(cx).text).height(22.0)
}

fn pill(cx: &App) -> Div {
    let colors = palette(cx);
    ui::row()
        .flex_none()
        .px(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_2)
}

struct Stat {
    id: &'static str,
    icon: &'static str,
    label: Key,
    value: String,
    notes: Vec<String>,
}

impl Panel {
    pub(super) fn monthly(
        &self,
        page: &Page,
        report: &MonthlyDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let gap = |height: f32| div().h(px(height)).flex_none();
        let all = is_all(&page.query.agent);
        let mut parts = vec![self.stats(report, room, window, cx).into_any_element()];
        if all {
            parts.push(gap(28.0).into_any_element());
            let share = self.share(report, room - TABLE_INSET, window, cx);
            parts.push(share.into_any_element());
            parts.push(gap(16.0).into_any_element());
            parts.push(self.stacked_card(window, cx).into_any_element());
            parts.push(gap(27.5).into_any_element());
        } else {
            parts.push(gap(42.0).into_any_element());
        }
        parts.push(self.trend_card(report, cx).into_any_element());
        parts.push(gap(52.5).into_any_element());
        parts.push(
            self.days(report, room - TABLE_INSET, window, cx)
                .into_any_element(),
        );
        parts.push(gap(13.5).into_any_element());
        parts.push(
            self.projects(report, room - TABLE_INSET, window, cx)
                .into_any_element(),
        );
        parts.push(gap(20.5).into_any_element());
        parts.push(
            self.model_card(page, report, room - TABLE_INSET, window, cx)
                .into_any_element(),
        );
        ui::column().w_full().children(parts)
    }

    fn stats(
        &self,
        report: &MonthlyDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let sum = &report.summary;
        let language = i18n::lang(cx);
        let tokens = |count: u64| format::token(count as f64);
        let share = |part: u64| {
            let percent = format::percent(part as f64, sum.total_tokens as f64);
            vec![format!("{}: {percent}", t(k::RATIO_LABEL, cx))]
        };
        let mut notes = Vec::new();
        if sum.unpriced_tokens > 0 {
            notes.push(m::unpriced_note(language, tokens(sum.unpriced_tokens)));
        }
        if sum.estimated_cost_usd > 0.0 {
            let cost = format::cost(sum.estimated_cost_usd);
            notes.push(m::estimated_note(language, cost));
        }
        let stat = |id, icon, label, value, notes| Stat {
            id,
            icon,
            label,
            value,
            notes,
        };
        let stats = [
            stat(
                "card-total",
                "calendar",
                k::MONTHLY_TOKENS_LABEL,
                tokens(sum.total_tokens),
                Vec::new(),
            ),
            stat(
                "card-input",
                "input",
                k::MONTHLY_INPUT_LABEL,
                tokens(sum.total_input_tokens),
                share(sum.total_input_tokens),
            ),
            stat(
                "card-cache",
                "cache",
                k::MONTHLY_CACHE_INPUT_LABEL,
                tokens(sum.total_cache_read_tokens),
                share(sum.total_cache_read_tokens),
            ),
            stat(
                "card-output",
                "output",
                k::MONTHLY_OUTPUT_LABEL,
                tokens(sum.total_output_tokens),
                share(sum.total_output_tokens),
            ),
            stat(
                "card-cost",
                "cost",
                k::ESTIMATED_COST_LABEL,
                format::cost(sum.total_cost_usd),
                notes,
            ),
        ];
        // 視窗夠寬時固定一列五張，否則每張至少 240。
        let columns = if f32::from(window.viewport_size().width) > 1180.0 {
            5.0
        } else {
            ((room + 12.0) / 252.0).floor().clamp(1.0, 5.0)
        };
        let width = (room - 12.0 * (columns - 1.0)) / columns;
        // 一列時由版面平分，各自取整數會讓後面的卡片越來越偏。
        let width = (columns < 5.0).then_some(width.floor());
        let cards = stats.map(|stat| stat_card(stat, width, window, cx).into_any_element());
        let row = div().flex().gap(px(12.0)).children(cards);
        if width.is_some() {
            row.flex_wrap()
        } else {
            row
        }
    }

    fn share(
        &self,
        report: &MonthlyDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let mut rows: Vec<_> = report.agent_breakdown.iter().collect();
        rows.sort_by(|(left_id, left), (right_id, right)| {
            (right.total_cost_usd.total_cmp(&left.total_cost_usd))
                .then(right.total_tokens.cmp(&left.total_tokens))
                .then(left_id.cmp(right_id))
        });
        let count = m::agent_share_count(i18n::lang(cx), rows.len() as u64);
        card(cx)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .gap(px(16.0))
                    .mb(px(16.0))
                    .child(
                        ui::column()
                            .min_w_0()
                            .gap(px(4.0))
                            .child(heading(t(k::AGENT_SHARE_TITLE, cx), cx))
                            .child(
                                div()
                                    .text_size(px(12.48))
                                    .line_height(px(18.0))
                                    .child(prose(t(k::AGENT_SHARE_CAPTION, cx), colors.muted, cx)),
                            ),
                    )
                    .child(pill(cx).h(px(30.0)).child(label(
                        count,
                        11.52,
                        ui::BOLD,
                        colors.secondary,
                    ))),
            )
            .child(self.strip_of(report, &rows, cx))
            .child(self.share_table(report, &rows, room, window, cx))
    }

    /// 佔比條與圖例。費用都是 0 時改用 Token。
    fn strip_of(&self, report: &MonthlyDetailsResponse, rows: &[Row<'_>], cx: &App) -> Div {
        let colors = palette(cx);
        let sum = &report.summary;
        let by_cost = sum.total_cost_usd > 0.0;
        let (total, name) = if by_cost {
            (sum.total_cost_usd, k::AGENT_SHARE_COST_COL)
        } else {
            (sum.total_tokens as f64, k::AGENT_SHARE_TOKEN_COL)
        };
        let parts: Vec<_> = rows
            .iter()
            .map(|(id, usage)| {
                let value = if by_cost {
                    usage.total_cost_usd
                } else {
                    usage.total_tokens as f64
                };
                (*id, value)
            })
            .filter(|part| part.1 > 0.0)
            .collect();
        let last = parts.len().saturating_sub(1);
        let segments = parts.iter().enumerate().map(|(ix, (id, value))| {
            // 兩端跟著軌道的圓角。最後一段可能比圓角還窄，所以畫寬一點再裁掉。
            let paint = div()
                .absolute()
                .top_0()
                .right_0()
                .h_full()
                .w_full()
                .min_w(px(12.0))
                .bg(agents::color(id).alpha(0.82))
                .when(ix == 0, |part| part.rounded_l(px(6.0)))
                .when(ix == last, |part| part.rounded_r(px(6.0)));
            div()
                .relative()
                .h_full()
                .overflow_hidden()
                .flex_grow((value / total * 100.0) as f32)
                .flex_basis(px(0.0))
                .min_w(px(3.0))
                .child(paint)
        });
        let legend = parts.iter().map(|(id, value)| {
            ui::row()
                .gap(px(6.0))
                .child(div().size(px(8.0)).rounded_full().bg(agents::color(id)))
                .child(label(
                    agents::short_name(id),
                    12.0,
                    ui::REGULAR,
                    colors.secondary,
                ))
                .child(mono(
                    format::share_percent(*value, total),
                    12.0,
                    ui::SEMIBOLD,
                    colors.text,
                ))
        });
        ui::column()
            .mb(px(16.5))
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .h(px(12.0))
                    .gap(px(2.0))
                    .rounded(px(6.0))
                    .bg(colors.surface_2)
                    .children(segments),
            )
            .child(
                ui::row()
                    .flex_wrap()
                    .min_h(px(17.0))
                    .gap_x(px(16.0))
                    .gap_y(px(8.0))
                    .child(label(t(name, cx), 12.0, ui::BOLD, colors.muted))
                    .children(legend),
            )
    }

    fn share_table(
        &self,
        report: &MonthlyDetailsResponse,
        rows: &[Row<'_>],
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        const PAD: f32 = 8.0;
        let colors = palette(cx);
        let all = &report.summary;
        let numbers = |usage: &token_usage_insights::reporting::AgentBreakdown| {
            [
                format::number(usage.total_sessions as u64),
                format::token(usage.total_input_tokens as f64),
                format::token(usage.total_output_tokens as f64),
                format::token(usage.total_cache_read_tokens as f64),
                format::token(usage.total_tokens as f64),
            ]
        };
        let totals = [
            format::number(all.total_sessions as u64),
            format::token(all.total_input_tokens as f64),
            format::token(all.total_output_tokens as f64),
            format::token(all.total_cache_read_tokens as f64),
            format::token(all.total_tokens as f64),
        ];
        let lines: Vec<_> = rows
            .iter()
            .map(|(id, usage)| {
                let cost = Cost::new(usage.total_cost_usd, usage.unpriced_tokens, cx);
                (*id, *usage, numbers(usage), cost)
            })
            .collect();
        let total_cost = Cost::new(all.total_cost_usd, all.unpriced_tokens, cx);
        let keys = [
            k::COL_ASSISTANT,
            k::COL_SESSIONS_COUNT,
            k::COL_INPUT,
            k::COL_OUTPUT,
            k::COL_CACHE,
            k::COL_TOTAL,
            k::AGENT_SHARE_TOKEN_COL,
            k::COL_COST,
            k::AGENT_SHARE_COST_COL,
        ];
        let is_number = |ix: usize| (1..=5).contains(&ix) || ix == 7;
        let content = (0..keys.len())
            .map(|ix| {
                let title = head_label(t(keys[ix], cx), colors.secondary).width(window, cx);
                let body = match ix {
                    0 => lines
                        .iter()
                        .map(|line| text_width(&agents::name(line.0)) + 32.0)
                        .fold(0.0, f32::max),
                    1..=5 => widest(
                        lines
                            .iter()
                            .map(|line| line.2[ix - 1].as_str())
                            .chain([totals[ix - 1].as_str()]),
                    ),
                    7 => lines
                        .iter()
                        .map(|line| &line.3)
                        .chain([&total_cost])
                        .map(|cost| cost.width(window, cx))
                        .fold(0.0, f32::max),
                    _ => 104.0,
                };
                title.max(body) + PAD * 2.0
            })
            .collect();
        let columns = Columns::new(content, room, 760.0);
        let place = |ix: usize| {
            let cell = columns.cell(ix, PAD);
            if is_number(ix) {
                cell.justify_end()
            } else {
                cell
            }
        };
        let titles = (0..keys.len()).map(|ix| {
            place(ix)
                .child(head_label(t(keys[ix], cx), colors.secondary))
                .into_any_element()
        });
        let mut body = vec![head(titles, cx)];
        for (ix, (id, usage, numbers, cost)) in lines.iter().enumerate() {
            let id = SharedString::from((*id).clone());
            let hot = Hot::new(("share", ix), 160, window, cx);
            let open = id.clone();
            let name = agents::name(&id);
            let mut cells = vec![
                place(0)
                    .gap(px(14.0))
                    .child(framed_logo(&id, 18, cx))
                    .child(cell_label(
                        name.clone(),
                        ui::SEMIBOLD,
                        if hot.on { colors.accent } else { colors.text },
                    )),
            ];
            cells.extend(numbers.iter().enumerate().map(|(ix, text)| {
                let weight = if ix == 4 { ui::BOLD } else { ui::MEDIUM };
                place(ix + 1).child(cell_label(text.clone(), weight, colors.text))
            }));
            cells.push(place(6).child(meter(
                &id,
                usage.total_tokens as f64,
                all.total_tokens as f64,
                cx,
            )));
            cells.push(place(7).child(cost.element(cx)));
            cells.push(place(8).child(meter(&id, usage.total_cost_usd, all.total_cost_usd, cx)));
            body.push(
                hot.bind(div())
                    .role(Role::Button)
                    .aria_label(m::agent_share_open(i18n::lang(cx), &name))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_agent(&open, cx)))
                    .relative()
                    .top(px(if hot.on { -1.0 } else { 0.0 }))
                    .h(px(slot(table::TOP, 41.406, ix)))
                    .flex()
                    .pt(px(1.0))
                    .border_b_1()
                    .border_color(if ix + 1 == lines.len() {
                        gpui_kit::transparent_black()
                    } else {
                        colors.border
                    })
                    .bg(colors.surface_selected.opacity(hot.t))
                    .children(cells)
                    .children(hot.ring(2.0, cx))
                    .into_any_element(),
            );
        }
        let mut cells = vec![
            place(0).child(
                mono(
                    t(k::AGENT_SHARE_TOTAL_ROW, cx),
                    12.48,
                    ui::BOLD,
                    colors.text,
                )
                .spacing(0.5),
            ),
        ];
        cells.extend(totals.iter().enumerate().map(|(ix, text)| {
            place(ix + 1).child(cell_label(text.clone(), ui::BOLD, colors.text))
        }));
        cells.push(place(6));
        cells.push(place(7).child(total_cost.element(cx)));
        cells.push(place(8));
        body.push(
            div()
                .flex()
                .h(px(35.5))
                .pb(px(1.0))
                .rounded_b(px(5.0))
                .border_t_1()
                .border_color(colors.border_strong)
                .bg(colors.surface_2)
                .children(cells)
                .into_any_element(),
        );
        let name = t(k::AGENT_SHARE_TITLE, cx);
        frame(
            "agents",
            name,
            (&columns, room),
            &self.table_scroll[0],
            body,
            cx,
        )
    }

    fn stacked_card(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let chosen = self.settings.metric();
        let choices = [
            ("metric-cost", k::AGENT_TREND_METRIC_COST, Metric::Cost),
            (
                "metric-tokens",
                k::AGENT_TREND_METRIC_TOKENS,
                Metric::Tokens,
            ),
        ];
        let buttons = choices.map(|(id, name, metric)| {
            let on = metric == chosen;
            let hot = Hot::new(id, 180, window, cx);
            let name = t(name, cx);
            let (ground, edge, tint) = if on {
                (
                    colors.surface_selected,
                    colors.accent.alpha(0.38),
                    colors.accent,
                )
            } else {
                (
                    colors.surface_2.opacity(hot.t),
                    gpui_kit::transparent_black(),
                    mix(colors.muted, colors.text, hot.t),
                )
            };
            hot.bind(div())
                .role(Role::Button)
                .aria_label(name)
                .aria_toggled(on.into())
                .on_click(cx.listener(move |this, _, _, cx| this.set_metric(metric, cx)))
                .relative()
                .min_w(px(52.0))
                .h(px(28.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(edge)
                .bg(ground)
                .child(label(name, 11.52, ui::SEMIBOLD, tint))
                .children(hot.ring(6.0, cx))
        });
        card(cx)
            .gap(px(16.0))
            .child(
                ui::row()
                    .h(px(36.0))
                    .justify_between()
                    .gap(px(16.0))
                    .child(heading(t(k::AGENT_TREND_TITLE_MONTHLY, cx), cx))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .p(px(3.0))
                            .gap(px(2.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.surface_2)
                            .children(buttons),
                    ),
            )
            .children(self.stacked.clone())
    }

    fn trend_card(&self, report: &MonthlyDetailsResponse, cx: &App) -> Div {
        let colors = palette(cx);
        let sessions = format::number(report.summary.total_sessions as u64);
        card(cx)
            .gap(px(16.0))
            .child(
                ui::row()
                    .h(px(33.0))
                    .justify_between()
                    .gap(px(16.0))
                    .child(heading(t(k::CHART_MONTHLY_TITLE, cx), cx))
                    .child(
                        pill(cx)
                            .h(px(33.0))
                            .gap(px(8.0))
                            .child(label(
                                t(k::MONTHLY_SESSIONS_LABEL, cx),
                                11.52,
                                ui::BOLD,
                                colors.secondary,
                            ))
                            .child(mono(sessions, 14.4, ui::BOLD, colors.text).natural()),
                    ),
            )
            .child(self.trend.clone())
    }

    fn days(
        &self,
        report: &MonthlyDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const PAD: f32 = 10.0;
        let colors = palette(cx);
        let mut days: Vec<_> = report.daily_breakdown.iter().collect();
        self.daily.apply(&mut days);
        let lines: Vec<_> = days
            .iter()
            .map(|day| {
                let texts = [
                    day.date.clone(),
                    format::token(day.total_input_tokens as f64),
                    format::token(day.total_output_tokens as f64),
                    format::token(day.total_reasoning_tokens as f64),
                    format::token(day.total_cache_read_tokens as f64),
                    format::token(day.total_tokens as f64),
                ];
                (texts, Cost::new(day.cost_usd, day.unpriced_tokens, cx))
            })
            .collect();
        let heads = [
            (By::Date, k::COL_DATE),
            (By::Input, k::COL_INPUT),
            (By::Output, k::COL_OUTPUT),
            (By::Reasoning, k::COL_REASONING),
            (By::Cache, k::COL_CACHE),
            (By::Total, k::COL_TOTAL),
            (By::Cost, k::COL_COST),
        ];
        // 文字後面是一個空白、4 的間隔與 16 寬的箭頭區。
        let arrow = table::HEAD_SIZE * 0.6 + 0.4608 + 4.0 + 16.0;
        let content = (0..heads.len())
            .map(|ix| {
                let title = head_label(t(heads[ix].1, cx), colors.secondary).width(window, cx);
                let body = if ix == 6 {
                    lines
                        .iter()
                        .map(|line| line.1.width(window, cx))
                        .fold(0.0, f32::max)
                } else {
                    widest(lines.iter().map(|line| line.0[ix].as_str()))
                };
                (title + arrow).max(body) + PAD * 2.0
            })
            .collect();
        let columns = Columns::new(content, room, 940.0);
        let sort = self.daily;
        let titles: Vec<_> = heads
            .into_iter()
            .enumerate()
            .map(|(ix, (by, name))| {
                let on = sort.by == by;
                let hot = Hot::new(("sort", ix), 200, window, cx);
                let lit = if on { 1.0 } else { hot.t };
                let ground = mix(colors.surface_2, colors.accent, 0.08);
                let faint = color(if colors.dark { 0xffffff } else { 0x000000 }, 1.0)
                    .alpha((0.15 + 0.2 * hot.t) * 0.38);
                let name = t(name, cx);
                let arrows = if on {
                    let glyph = if sort.rising {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    };
                    let shift = if sort.rising { -1.0 } else { 1.0 };
                    let glyph = icon(glyph, 11.2, colors.accent);
                    ui::row().child(glyph.relative().top(px(shift)))
                } else {
                    ui::column()
                        .items_center()
                        .child(icon("chevron-up", 8.6, faint).mb(px(-4.0)))
                        .child(icon("chevron-down", 8.6, faint))
                };
                hot.bind(columns.cell(ix, PAD))
                    .role(Role::ColumnHeader)
                    .aria_label(name)
                    .aria_selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.daily.pick(by);
                        cx.notify();
                    }))
                    .relative()
                    .when(ix == 0, |cell| cell.rounded_tl(px(5.0)))
                    .when(ix == 6, |cell| cell.rounded_tr(px(5.0)))
                    .bg(ground.opacity(lit))
                    .child(head_label(name, mix(colors.secondary, colors.accent, lit)))
                    .child(arrows.ml(px(arrow - 16.0)).w(px(16.0)).justify_center())
                    .children(hot.ring(2.0, cx))
                    .into_any_element()
            })
            .collect();
        let tints = [
            colors.accent,
            colors.secondary,
            colors.secondary,
            colors.reasoning,
            colors.cache,
            colors.total,
        ];
        let mut body = vec![head(titles, cx)];
        for (ix, (texts, cost)) in lines.iter().enumerate() {
            let cells = texts.iter().enumerate().map(|(column, text)| {
                let weight = [
                    ui::SEMIBOLD,
                    ui::MEDIUM,
                    ui::MEDIUM,
                    ui::MEDIUM,
                    ui::MEDIUM,
                    ui::BOLD,
                ];
                let text = cell_label(text.clone(), weight[column], tints[column]);
                columns.cell(column, PAD).child(text)
            });
            let hot = Hot::new(("day", ix), 160, window, cx);
            let row = plain_row(
                &hot,
                slot(table::TOP, 35.406, ix),
                ix + 1 == lines.len(),
                cx,
            )
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.not_ready(cx)))
            .children(cells)
            .child(columns.cell(6, PAD).child(cost.element(cx)));
            body.push(row.into_any_element());
        }
        let name = t(k::MONTHLY_DAILY_SUMMARY_TITLE, cx);
        card(cx).gap(px(18.0)).child(heading(name, cx)).child(frame(
            "days",
            name,
            (&columns, room),
            &self.table_scroll[1],
            body,
            cx,
        ))
    }

    fn projects(
        &self,
        report: &MonthlyDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const PAD: f32 = 10.0;
        let colors = palette(cx);
        let lines: Vec<_> = report
            .projects
            .iter()
            .take(15)
            .enumerate()
            .map(|(ix, project)| {
                (
                    (ix + 1).to_string(),
                    SharedString::from(ui::one_line(&project.cwd)),
                    format!("{} Sessions", project.sessions_count),
                    format::token(project.total_tokens as f64),
                    Cost::new(project.cost_usd, project.unpriced_tokens, cx),
                )
            })
            .collect();
        let keys = [
            k::COL_RANK,
            k::COL_PROJECT_CWD,
            k::COL_SESSIONS_COUNT,
            k::COL_TOTAL,
            k::COL_COST,
        ];
        let most = |width: &dyn Fn(&Line) -> f32| lines.iter().map(width).fold(0.0, f32::max);
        type Line = (String, SharedString, String, String, Cost);
        let body = [
            most(&|line| badge_width(&line.0)),
            // 路徑欄最多 250（含左右內距），放不下就截短。
            most(&|line| line.1.chars().count() as f32 * 6.6).min(230.0),
            most(&|line| badge_width(&line.2)),
            most(&|line| text_width(&line.3)),
            most(&|line| line.4.width(window, cx)),
        ];
        let content = (0..keys.len())
            .map(|ix| {
                let title = head_label(t(keys[ix], cx), colors.secondary).width(window, cx);
                title.max(body[ix]) + PAD * 2.0
            })
            .collect();
        let columns = Columns::new(content, room, 0.0);
        let mut rows = vec![plain_head(&columns, &keys, cx)];
        for (ix, (rank, path, sessions, tokens, cost)) in lines.iter().enumerate() {
            let hot = Hot::new(("project", ix), 160, window, cx);
            rows.push(
                plain_row(&hot, slot(table::TOP, 42.75, ix), ix + 1 == lines.len(), cx)
                    .tooltip(ui::hint(path.clone()))
                    .child(columns.cell(0, PAD).justify_center().child(badge(
                        rank.clone(),
                        ix < 3,
                        cx,
                    )))
                    .child(
                        columns
                            .cell(1, PAD)
                            .child(mono(path.clone(), 11.0, ui::MEDIUM, colors.secondary).cut()),
                    )
                    .child(
                        columns
                            .cell(2, PAD)
                            .child(badge(sessions.clone(), false, cx)),
                    )
                    .child(columns.cell(3, PAD).child(cell_label(
                        tokens.clone(),
                        ui::BOLD,
                        colors.accent,
                    )))
                    .child(columns.cell(4, PAD).child(cost.element(cx)))
                    .into_any_element(),
            );
        }
        if lines.is_empty() {
            rows.push(placeholder(t(k::PLACEHOLDER_NO_PROJECTS, cx), cx));
        }
        let name = t(k::MONTHLY_PROJECTS_TITLE, cx);
        card(cx).gap(px(18.0)).child(heading(name, cx)).child(frame(
            "projects",
            name,
            (&columns, room),
            &self.table_scroll[2],
            rows,
            cx,
        ))
    }

    fn model_card(
        &self,
        page: &Page,
        report: &MonthlyDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut models: Vec<_> = report.models.iter().collect();
        models.sort_by_key(|model| Reverse(model.total_tokens));
        let table = self
            .model_table(page, &models, room, window, cx)
            .into_any_element();
        card(cx)
            .gap(px(18.0))
            .child(heading(t(k::MONTHLY_MODELS_TITLE, cx), cx))
            .child(table)
    }

    /// 這個月沒有資料，或這個 Agent 從來沒有資料。
    pub(super) fn no_data(&self, page: &Page, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let agent = &page.query.agent;
        let never = page.months.is_empty();
        let (title, text) = match &page.query.month {
            Some(month) if !never => (
                m::no_data_for_month(i18n::lang(cx), whole_name(agent, cx), month),
                t_agent(k::NO_DATA_FOR_MONTH_DESC, agent, cx),
            ),
            _ => (
                t_agent(k::EMPTY_TITLE, agent, cx).to_string(),
                t_agent(k::EMPTY_DESC, agent, cx),
            ),
        };
        let side = if never { 40 } else { 56 };
        let picture = div()
            .size(px(46.0))
            .mb(px(16.0))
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
        let title = t(k::MONTHLY_LOAD_FAILED, cx).to_string();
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
            big_button("guide", name, true, window, cx)
                .on_click(cx.listener(|this, _, _, cx| this.not_ready(cx)))
        });
        let again = big_button("again", t(k::BTN_EMPTY_REFRESH, cx), false, window, cx)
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
                    label(title, 28.0, FontWeight::EXTRA_BOLD, colors.text)
                        .height(40.0)
                        .cut(),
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

/// 可以換行的文字，`` ` `` 之間是等寬字。
fn prose(text: &str, color: gpui_kit::Hsla, cx: &App) -> StyledText {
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
    StyledText::new(text.replace('`', "")).with_runs(runs)
}

type Row<'a> = (
    &'a String,
    &'a token_usage_insights::reporting::AgentBreakdown,
);

fn stat_card(
    stat: Stat,
    width: Option<f32>,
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
    let name = t(stat.label, cx);
    let spoken = format!("{name} {} {}", stat.value, stat.notes.join(" · "));
    // 兩行說明要放進同樣高度的卡片，所以行距小一點。
    let many = stat.notes.len() > 1;
    let gap = [0.0, 4.0, 2.0][stat.notes.len().min(2)];
    let notes = stat.notes.into_iter().map(|note| {
        let note = label(note, 11.0, ui::REGULAR, colors.muted);
        note.height(if many { 14.0 } else { 16.0 }).cut()
    });
    hot.watch(ui::row())
        .role(Role::Group)
        .aria_label(spoken.trim_end().to_string())
        .relative()
        .top(px(-hot.t))
        .map(|card| match width {
            Some(width) => card.w(px(width)),
            None => card.flex_1().min_w_0(),
        })
        .h(px(12.65 + 3.0 + size * 1.05 + 20.0 + 30.0))
        .px(px(16.0))
        .gap(px(6.0))
        .rounded(px(14.0))
        .border_1()
        .border_color(edge)
        .bg(ground)
        .child(
            div()
                .size(px(34.0))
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

/// 48 寬的軌道加上百分比。
fn meter(agent: &str, part: f64, total: f64, cx: &App) -> Div {
    let colors = palette(cx);
    let share = if total > 0.0 { part / total } else { 0.0 } as f32;
    let least = if part > 0.0 { 0.5 } else { 0.0 };
    let width = (48.0 * share.clamp(0.0, 1.0)).max(least);
    ui::row()
        .w(px(104.0))
        .gap(px(6.0))
        .child(
            div()
                .w(px(48.0))
                .h(px(6.0))
                .flex_none()
                .rounded(px(3.0))
                .bg(colors.surface_3)
                .child(
                    // 很短時只露出圓頭的一小段，和軌道的圓角一致。
                    div().h_full().w(px(width)).overflow_hidden().child(
                        div()
                            .h_full()
                            .w(px(if width < 3.0 { 6.0 } else { width }))
                            .rounded(px(3.0))
                            .bg(agents::color(agent)),
                    ),
                ),
        )
        .child(div().flex().w(px(50.0)).justify_end().child(mono(
            format::share_percent(part, total),
            12.0,
            ui::MEDIUM,
            colors.secondary,
        )))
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

fn big_button(
    id: &'static str,
    name: &'static str,
    primary: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<Div>> {
    let colors = palette(cx);
    let hot = Hot::new(id, 180, window, cx);
    let (ground, edge, tint, weight) = if primary {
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
        .top(px(-hot.t))
        .h(px(46.0))
        .px(px(28.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(edge)
        .bg(ground)
        .active(|style| style.top(px(0.0)))
        .child(label(name, 14.0, weight, tint))
        .children(hot.ring(8.0, cx))
}
