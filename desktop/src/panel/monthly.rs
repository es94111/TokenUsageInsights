//! 月報與年報的內容：指標卡、Agent 分佈、兩張圖與三個表格。

use super::{
    Panel,
    cards::{self, Stat, TABLE_INSET, card, heading, pill},
    models,
    table::{
        self, Columns, Cost, badge, badge_width, cell_label, frame, head, head_label, placeholder,
        plain_head, plain_row, sort_head, text_width, widest,
    },
};
use crate::{
    calc::format,
    chart::stacked::Metric,
    i18n::{self, Key, k, m, t},
    report::{Overview, Page, Part, is_all},
    select,
    theme::{mix, palette},
    ui::{self, Hot, label, mono, slot},
};
use gpui_kit::{
    App, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use std::cmp::Reverse;
use token_usage_insights::reporting::DaySummary;

/// 圖表的標籤：月報是 `12-23`，年報是 `2026-12`。
pub(super) fn labels(report: &Overview) -> Vec<SharedString> {
    let label = |part: &Part| {
        let short = part.period.get(5..).filter(|_| !report.yearly);
        short.unwrap_or(part.period).to_string().into()
    };
    report.parts.iter().map(label).collect()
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

    fn apply(self, parts: &mut [&Part]) {
        let value = |part: &Part| match self.by {
            By::Date => 0.0,
            By::Input => part.input as f64,
            By::Output => part.output as f64,
            By::Reasoning => part.reasoning as f64,
            By::Cache => part.cache as f64,
            By::Total => part.tokens as f64,
            By::Cost => part.cost,
        };
        parts.sort_by(|a, b| {
            let order = value(a).total_cmp(&value(b)).then(a.period.cmp(b.period));
            if self.rising { order } else { order.reverse() }
        });
    }
}

impl Panel {
    pub(super) fn overview(
        &self,
        page: &Page,
        report: &Overview,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let gap = |height: f32| div().h(px(height)).flex_none();
        let all = is_all(&page.query.agent);
        let stats = if report.yearly {
            year_stats(report.summary, cx)
        } else {
            month_stats(report, cx)
        };
        let stats = cards::stats(stats, room, window, cx);
        let mut parts = vec![stats.into_any_element()];
        if all {
            parts.push(gap(28.0).into_any_element());
            let agents = (report.summary, report.agents);
            let share = self.share(agents, room - TABLE_INSET, window, cx);
            parts.push(share.into_any_element());
            parts.push(gap(16.0).into_any_element());
            parts.push(self.stacked_card(report, window, cx).into_any_element());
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

    fn stacked_card(&self, report: &Overview, window: &mut Window, cx: &mut Context<Self>) -> Div {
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
                .children(hot.outer_ring(6.0, cx))
        });
        card(cx)
            .gap(px(16.0))
            .child(
                ui::row()
                    .h(px(36.0))
                    .justify_between()
                    .gap(px(16.0))
                    .child(heading(
                        t(
                            if report.yearly {
                                k::AGENT_TREND_TITLE_YEARLY
                            } else {
                                k::AGENT_TREND_TITLE_MONTHLY
                            },
                            cx,
                        ),
                        cx,
                    ))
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

    fn trend_card(&self, report: &Overview, cx: &App) -> Div {
        let colors = palette(cx);
        if report.yearly {
            // 年報的會話數在上方的卡片裡。
            return card(cx)
                .gap(px(16.0))
                .child(heading(t(k::CHART_YEARLY_TITLE, cx), cx))
                .child(self.months.clone());
        }
        let sessions = format::number(report.summary.total_sessions as u64);
        let (title, count) = if report.ranged {
            (k::CHART_RANGE_TITLE, k::RANGE_SESSIONS_LABEL)
        } else {
            (k::CHART_MONTHLY_TITLE, k::MONTHLY_SESSIONS_LABEL)
        };
        card(cx)
            .gap(px(16.0))
            .child(
                ui::row()
                    .h(px(33.0))
                    .justify_between()
                    .gap(px(16.0))
                    .child(heading(t(title, cx), cx))
                    .child(
                        pill(cx)
                            .h(px(33.0))
                            .gap(px(8.0))
                            // 原版兩段文字的基線對齊。
                            .child(div().mt(px(2.0)).child(label(
                                t(count, cx),
                                11.52,
                                ui::BOLD,
                                colors.secondary,
                            )))
                            .child(mono(sessions, 14.4, ui::BOLD, colors.text).natural()),
                    ),
            )
            .child(self.trend.clone())
    }

    fn days(
        &self,
        report: &Overview,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const PAD: f32 = 10.0;
        let colors = palette(cx);
        let mut days: Vec<_> = report.parts.iter().collect();
        self.days.apply(&mut days);
        let lines: Vec<_> = days
            .iter()
            .map(|day| {
                let texts = [
                    day.period.to_string(),
                    format::token(day.input as f64),
                    format::token(day.output as f64),
                    format::token(day.reasoning as f64),
                    format::token(day.cache as f64),
                    format::token(day.tokens as f64),
                ];
                (texts, Cost::new(day.cost, day.estimated, day.unpriced, cx))
            })
            .collect();
        let heads = [
            (
                By::Date,
                if report.yearly {
                    k::COL_MONTH
                } else {
                    k::COL_DATE
                },
            ),
            (By::Input, k::COL_INPUT),
            (By::Output, k::COL_OUTPUT),
            (By::Reasoning, k::COL_REASONING),
            (By::Cache, k::COL_CACHE),
            (By::Total, k::COL_TOTAL),
            (By::Cost, k::COL_COST),
        ];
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
                (title + table::ARROW).max(body) + PAD * 2.0
            })
            .collect();
        let columns = Columns::new(content, room, 940.0);
        let sort = self.days;
        let titles: Vec<_> = heads
            .into_iter()
            .enumerate()
            .map(|(ix, (by, name))| {
                let sorted = (sort.by == by).then_some(sort.rising);
                let click = cx.listener(move |this, _, _, cx| {
                    this.days.pick(by);
                    cx.notify();
                });
                sort_head(("sort", ix), &columns, name, sorted, click, window, cx)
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
            let hot = Hot::row(("day", ix), 160, &texts[0], window, cx);
            let date = texts[0].clone();
            let row = plain_row(
                &hot,
                slot(table::TOP, 35.406, ix),
                ix + 1 == lines.len(),
                cx,
            )
            .role(Role::Row)
            .aria_label(format!("{date} · {} · {}", texts[5], cost.spoken()))
            // 其他欄位放在說明裡，報讀時才不會每一列都很長。
            .aria_description(
                heads[1..5]
                    .iter()
                    .zip(&texts[1..5])
                    .map(|((_, name), text)| format!("{} {text}", t(*name, cx)))
                    .collect::<Vec<_>>()
                    .join(" · "),
            )
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                if !select::was_dragged(window) {
                    this.open_part(&date, cx);
                }
            }))
            .children(cells)
            .child(
                columns
                    .cell(6, PAD)
                    .child(cost.element(("day-cost", ix), cx)),
            );
            body.push(row.into_any_element());
        }
        let name = t(
            if report.yearly {
                k::YEARLY_MONTHLY_SUMMARY_TITLE
            } else if report.ranged {
                k::RANGE_DAILY_SUMMARY_TITLE
            } else {
                k::MONTHLY_DAILY_SUMMARY_TITLE
            },
            cx,
        );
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
        report: &Overview,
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
                    Cost::new(
                        project.cost_usd,
                        project.estimated_cost_usd,
                        project.unpriced_tokens,
                        cx,
                    ),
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
                    .role(Role::Row)
                    .aria_label(format!(
                        "{path} · {sessions} · {tokens} · {}",
                        cost.spoken()
                    ))
                    .child(columns.cell(0, PAD).justify_center().child(badge(
                        rank.clone(),
                        ix < 3,
                        cx,
                    )))
                    .child(
                        columns
                            .cell(1, PAD)
                            .id(("project-path", ix))
                            .tooltip(ui::hint(path.clone()))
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
                    .child(
                        columns
                            .cell(4, PAD)
                            .child(cost.element(("project-cost", ix), cx)),
                    )
                    .into_any_element(),
            );
        }
        if lines.is_empty() {
            rows.push(placeholder(t(k::PLACEHOLDER_NO_PROJECTS, cx), cx));
        }
        let name = t(
            if report.yearly {
                k::YEARLY_PROJECTS_TITLE
            } else {
                k::MONTHLY_PROJECTS_TITLE
            },
            cx,
        );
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
        report: &Overview,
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
            .child(heading(t(models::title(&page.query.period), cx), cx))
            .child(table)
    }
}

/// 卡片的標題、數量與佔總量的比例。
fn share(
    (id, icon, name): (&'static str, &'static str, Key),
    part: u64,
    sum: &DaySummary,
    cx: &App,
) -> Stat {
    let percent = format::percent(part as f64, sum.total_tokens as f64);
    Stat::new(id, icon, t(name, cx), format::token(part as f64))
        .note(format!("{}: {percent}", t(k::RATIO_LABEL, cx)))
}

fn year_stats(sum: &DaySummary, cx: &App) -> [Stat; 5] {
    let tokens = |count: u64| format::token(count as f64);
    let cache = sum.total_cache_read_tokens;
    let percent = format::percent(cache as f64, sum.total_tokens as f64);
    let requests = format::number(sum.total_requests);
    [
        Stat::new(
            "card-total",
            "calendar",
            t(k::YEARLY_TOKENS_LABEL, cx),
            tokens(sum.total_tokens),
        )
        .note(format!(
            "{}: {} ({percent})",
            t(k::CACHE_READ_LABEL, cx),
            tokens(cache)
        )),
        share(
            ("card-input", "input", k::YEARLY_INPUT_LABEL),
            sum.total_input_tokens,
            sum,
            cx,
        ),
        share(
            ("card-output", "output", k::YEARLY_OUTPUT_LABEL),
            sum.total_output_tokens,
            sum,
            cx,
        ),
        Stat::new(
            "card-sessions",
            "sessions",
            t(k::YEARLY_SESSIONS_LABEL, cx),
            sum.total_sessions.to_string(),
        )
        .note(m::yearly_requests_count(i18n::lang(cx), requests)),
        Stat::cost(sum, cx),
    ]
}

fn month_stats(report: &Overview, cx: &App) -> [Stat; 5] {
    let sum = report.summary;
    let [total, input, cache, output] = if report.ranged {
        [
            k::RANGE_TOKENS_LABEL,
            k::RANGE_INPUT_LABEL,
            k::RANGE_CACHE_INPUT_LABEL,
            k::RANGE_OUTPUT_LABEL,
        ]
    } else {
        [
            k::MONTHLY_TOKENS_LABEL,
            k::MONTHLY_INPUT_LABEL,
            k::MONTHLY_CACHE_INPUT_LABEL,
            k::MONTHLY_OUTPUT_LABEL,
        ]
    };
    [
        Stat::new(
            "card-total",
            "calendar",
            t(total, cx),
            format::token(sum.total_tokens as f64),
        ),
        share(
            ("card-input", "input", input),
            sum.total_input_tokens,
            sum,
            cx,
        ),
        share(
            ("card-cache", "cache", cache),
            sum.total_cache_read_tokens,
            sum,
            cx,
        ),
        share(
            ("card-output", "output", output),
            sum.total_output_tokens,
            sum,
            cx,
        ),
        Stat::cost(sum, cx),
    ]
}
