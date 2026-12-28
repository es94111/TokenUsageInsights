//! 各 Agent 的用量分佈：佔比條、圖例與表格。

use super::{
    Panel,
    cards::{card, heading, pill},
    notice::prose,
    table::{self, Columns, Cost, cell_label, frame, head_label, text_width, widest},
};
use crate::{
    agents,
    calc::format,
    i18n::{self, k, m, t},
    select,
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
        let numbers = |usage: &AgentBreakdown| {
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
                let (cost, estimated) = (usage.total_cost_usd, usage.estimated_cost_usd);
                let cost = Cost::new(cost, estimated, usage.unpriced_tokens, cx);
                (*id, *usage, numbers(usage), cost)
            })
            .collect();
        // 標示放在右邊的空格，欄位才不會被撐寬。
        let (cost, estimated) = (all.total_cost_usd, all.estimated_cost_usd);
        let total_cost = Cost::new(cost, estimated, all.unpriced_tokens, cx);
        let (total_cost, total_notes) = total_cost.split(cx);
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
        let titles = keys.map(|key| t(key, cx));
        let wide = |text| head_label(text, colors.secondary).width(window, cx);
        let bodies: Vec<_> = (0..keys.len())
            .map(|ix| match ix {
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
                    .map(|cost| cost.plain_width(window, cx))
                    .fold(0.0, f32::max),
                _ => 104.0,
            })
            .collect();
        let need = |text: &dyn Fn(&'static str) -> f32| -> Vec<f32> {
            let widths = titles.iter().zip(&bodies);
            widths
                .map(|(title, body)| text(title).max(*body) + PAD * 2.0)
                .collect()
        };
        // 一行放不下時，標題在括號或空白的地方折行。
        let narrowest = |text| {
            let words = fold(text, |_| false).into_iter();
            words.map(wide).fold(0.0, f32::max)
        };
        let columns = Columns::between(need(&narrowest), need(&wide), room, 760.0);
        let titles: Vec<_> = (titles.iter().enumerate())
            .map(|(ix, title)| {
                let room = columns.width(ix) - PAD * 2.0 + 0.5;
                fold(title, |text| wide(text) <= room)
            })
            .collect();
        let tall = titles.iter().map(Vec::len).max().unwrap_or(1);
        let place = |ix: usize| {
            let cell = columns.cell(ix, PAD);
            if is_number(ix) {
                cell.justify_end()
            } else {
                cell
            }
        };
        let heads = titles.iter().enumerate().map(|(ix, lines)| {
            if tall == 1 {
                let title = head_label(lines[0], colors.secondary);
                return place(ix).child(title).into_any_element();
            }
            let lines = lines.iter();
            let lines = lines.map(|text| head_label(text, colors.secondary).height(table::LINE));
            place(ix)
                .items_end()
                .pb(px(9.0))
                .child(
                    ui::column()
                        .when(is_number(ix), |lines| lines.items_end())
                        .children(lines),
                )
                .into_any_element()
        });
        let mut body = vec![table::tall_head(tall, heads, cx)];
        let top = table::top(tall);
        let inner = columns.width(7) - PAD * 2.0 + 0.5;
        // 金額下方有兩行標示時，那一列要高一點，文字才不會碰到格線。
        let mut lower = 0.0;
        for (ix, (id, usage, numbers, cost)) in lines.iter().enumerate() {
            let extra = 8.0 * (cost.note_lines(inner, window, cx) - 1) as f32;
            let id = SharedString::from((*id).clone());
            let hot = Hot::row(("share", ix), 160, &id, window, cx);
            let open = id.clone();
            let name = agents::name(&id);
            let mut cells = vec![
                place(0)
                    .gap(px(14.0))
                    // 原版的標誌與名稱比數字高 2。
                    .pb(px(4.0))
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
            let cost_cell = cost.within(("share-cost", ix), inner, window, cx);
            cells.push(place(7).child(cost_cell));
            cells.push(place(8).child(meter(&id, usage.total_cost_usd, all.total_cost_usd, cx)));
            body.push(
                hot.bind_row(div())
                    .role(Role::Button)
                    .aria_label(format!(
                        "{} · {} · {}",
                        m::agent_share_open(i18n::lang(cx), &name),
                        numbers[4],
                        cost.spoken()
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !select::was_dragged(window) {
                            this.show_agent(&open, cx);
                        }
                    }))
                    .relative()
                    .top(px(-hot.jump()))
                    .h(px(slot(top + lower, 41.406, ix) + extra))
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
                    // 整列都能點，但和原版一樣只框住名稱。
                    .children(hot.focused.then(|| {
                        ui::ring(6.0, cx)
                            .right_auto()
                            .bottom_auto()
                            .top(px(1.5))
                            // 左邊那條線和原版一樣，被表格的外框裁掉。
                            .left(px(0.0))
                            .w(px(text_width(&name) + 50.0))
                            .h(px(34.0))
                    }))
                    .into_any_element(),
            );
            lower += extra;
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
        cells.push(place(7).child(total_cost.at_end(("share-cost", lines.len()), cx)));
        let inner = columns.width(8) - PAD * 2.0 + 0.5;
        let tall = table::notes_width(&total_notes, window, cx) > inner;
        cells.push(place(8).child(table::stacked_notes(total_notes, tall, false)));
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

/// 表頭折行，只能在空白或全形括號之前。每一行盡量放到 `fits` 不允許為止。
fn fold(text: &'static str, fits: impl Fn(&'static str) -> bool) -> Vec<&'static str> {
    let breaks = text.char_indices().skip(1);
    let breaks = breaks.filter(|(_, c)| matches!(c, ' ' | '（'));
    let mut lines = Vec::new();
    let (mut start, mut end) = (0, 0);
    for next in breaks.map(|(at, _)| at).chain([text.len()]) {
        let line = text[start..end].trim();
        if !line.is_empty() && !fits(text[start..next].trim()) {
            lines.push(line);
            start = end;
        }
        end = next;
    }
    lines.push(text[start..].trim());
    lines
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
