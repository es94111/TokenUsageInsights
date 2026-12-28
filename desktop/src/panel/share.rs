//! 各 Agent 的用量分佈：佔比條、圖例與表格。

use super::{
    Panel,
    cards::{card, heading, pill},
    notice::prose,
    table::{self, Columns, Cost, cell_label, frame, head, head_label, text_width, widest},
};
use crate::{
    agents,
    calc::format,
    i18n::{self, k, m, t},
    theme::palette,
    ui::{self, Hot, framed_logo, label, mono, slot},
};
use gpui_kit::{
    App, Context, Div, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use std::collections::BTreeMap;
use token_usage_insights::reporting::{AgentBreakdown, DaySummary};

type Agents<'a> = (&'a DaySummary, &'a BTreeMap<String, AgentBreakdown>);
type Row<'a> = (&'a String, &'a AgentBreakdown);

impl Panel {
    pub(super) fn share(
        &self,
        (sum, agents): Agents<'_>,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let mut rows: Vec<_> = agents.iter().collect();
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
            .child(strip(sum, &rows, cx))
            .child(self.share_table(sum, &rows, room, window, cx))
    }

    fn share_table(
        &self,
        sum: &DaySummary,
        rows: &[Row<'_>],
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        const PAD: f32 = 8.0;
        let colors = palette(cx);
        let all = sum;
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
            cells.push(place(7).child(cost.element(("share-cost", ix), cx)));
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
        cells.push(place(7).child(total_cost.element(("share-cost", lines.len()), cx)));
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
}

/// 佔比條與圖例。費用都是 0 時改用 Token。
fn strip(sum: &DaySummary, rows: &[Row<'_>], cx: &App) -> Div {
    let colors = palette(cx);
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
