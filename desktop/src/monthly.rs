//! 月報：總計、各 Agent 每日堆疊圖、Agent 分佈與模型明細。

use crate::{
    agents,
    calc::format,
    chart::agents::{Agent, AgentTrend, Metric},
    i18n::{self, k, m, t},
    lane::Lane,
    theme,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, FontFeatures, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    actions,
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
        button::{Button, ButtonGroup},
        h_flex,
        table::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::{cmp::Reverse, rc::Rc, sync::Arc};
use token_usage_insights::{
    handlers::MonthlyDetailsResponse, reader::Connection, reports, sync::DeviceScope,
};

actions!(monthly, [OlderMonth, NewerMonth, Reload]);

pub const CONTEXT: &str = "Monthly";
const ALL_AGENTS: &str = "all";

/// 一次查詢的完整結果。月份跟著內容走，畫面不會把舊資料標成新月份。
pub struct Page {
    /// 有資料的月份，由新到舊。
    pub months: Vec<String>,
    pub month: Option<String>,
    pub report: Option<MonthlyDetailsResponse>,
}

/// `month` 為 `None` 時顯示最近一個有資料的月份。
pub fn load(conn: &Connection, month: Option<String>) -> Result<Page, String> {
    let months = reports::months(conn, ALL_AGENTS, &DeviceScope::All)?;
    let month = month.or_else(|| months.first().cloned());
    let report = match &month {
        Some(month) => reports::monthly(conn, month, ALL_AGENTS, &DeviceScope::All)?,
        None => None,
    };
    Ok(Page {
        months,
        month,
        report,
    })
}

type Load = Arc<dyn Fn(&Connection, Option<String>) -> Result<Page, String> + Send + Sync>;

pub struct Monthly {
    lane: Rc<Lane>,
    load: Load,
    /// 查詢新月份時保留舊畫面，不會閃成空白。
    page: Option<Page>,
    error: Option<SharedString>,
    metric: Metric,
    trend: Option<Entity<AgentTrend>>,
    /// 換掉它就會停止舊的查詢。
    query: Option<Task<()>>,
    focus: FocusHandle,
    _language: Subscription,
}

impl Monthly {
    pub fn new(lane: Rc<Lane>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_loader(lane, Arc::new(load), window, cx)
    }

    pub fn with_loader(
        lane: Rc<Lane>,
        load: Load,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            lane,
            load,
            page: None,
            error: None,
            metric: Metric::Cost,
            trend: None,
            query: None,
            focus,
            _language: i18n::observe(cx, |_, cx| cx.notify()),
        };
        this.show(None, cx);
        this
    }

    pub fn month(&self) -> Option<&str> {
        self.page.as_ref()?.month.as_deref()
    }

    pub fn is_loading(&self) -> bool {
        self.query.is_some()
    }

    fn show(&mut self, month: Option<String>, cx: &mut Context<Self>) {
        // 讀取執行緒一次只做一件事，先停掉舊的查詢才不用排在它後面。
        self.query = None;
        self.error = None;
        let load = self.load.clone();
        let pending = self.lane.read(move |conn| load(conn, month));
        self.query = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |this, cx| {
                this.query = None;
                match result {
                    Ok(page) => {
                        this.page = Some(page);
                        this.rebuild_trend(cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 往前（舊）或往後（新）一個有資料的月份。
    fn neighbour(&self, older: bool) -> Option<String> {
        let page = self.page.as_ref()?;
        let current = page.month.as_ref()?;
        let at = page.months.iter().position(|month| month == current)?;
        let next = if older { at + 1 } else { at.checked_sub(1)? };
        page.months.get(next).cloned()
    }

    fn step(&mut self, older: bool, cx: &mut Context<Self>) {
        if let Some(month) = self.neighbour(older) {
            self.show(Some(month), cx);
        }
    }

    fn rebuild_trend(&mut self, cx: &mut Context<Self>) {
        let report = self.page.as_ref().and_then(|page| page.report.as_ref());
        self.trend = report.map(|report| {
            let days = &report.daily_breakdown;
            let labels = days
                .iter()
                .map(|day| day.date.get(5..).unwrap_or(&day.date).to_string().into())
                .collect();
            let stacks = report.agent_breakdown.keys().map(|id| Agent {
                id: id.clone().into(),
                name: agents::name(id).into(),
                color: agents::color(id),
                values: days
                    .iter()
                    .map(|day| match (day.agents.get(id), self.metric) {
                        (None, _) => 0.0,
                        (Some(usage), Metric::Cost) => usage.cost_usd,
                        (Some(usage), Metric::Tokens) => usage.total_tokens as f64,
                    })
                    .collect(),
            });
            let (stacks, metric) = (stacks.collect(), self.metric);
            cx.new(|cx| AgentTrend::new(labels, stacks, metric, cx))
        });
    }

    fn set_metric(&mut self, metric: Metric, cx: &mut Context<Self>) {
        if self.metric != metric {
            self.metric = metric;
            self.rebuild_trend(cx);
            cx.notify();
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title: SharedString = self.month().unwrap_or("—").to_string().into();
        let step = |id: &'static str, label: &'static str, name, older: bool| {
            Button::new(id)
                .label(label)
                .accessibility_label(name)
                .tooltip(name)
                .disabled(self.neighbour(older).is_none())
                .on_click(cx.listener(move |this, _, _, cx| this.step(older, cx)))
        };
        let status: SharedString = match &self.error {
            Some(error) => format!("{} · {error}", t(k::MONTHLY_LOAD_FAILED, cx)).into(),
            None if self.is_loading() => t(k::LOADING, cx).into(),
            None => "".into(),
        };
        let failed = self.error.is_some();
        h_flex()
            .gap_3()
            .items_center()
            .child(
                div()
                    .id("month")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(title.clone())
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .child(step("older", "‹", t(k::PREV_MONTH_BTN, cx), true))
            .child(step("newer", "›", t(k::NEXT_MONTH_BTN, cx), false))
            .child(
                div()
                    .id("status")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(status.clone())
                    .text_sm()
                    .text_color(if failed {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(status),
            )
    }

    fn cards(&self, report: &MonthlyDetailsResponse, cx: &App) -> impl IntoElement {
        let sum = &report.summary;
        let share = |part: u64| {
            let percent = format::percent(part as f64, sum.total_tokens as f64);
            format!("{}: {percent}", t(k::RATIO_LABEL, cx))
        };
        let tokens = |count: u64| format::token(count as f64);
        let language = i18n::lang(cx);
        let mut notes = Vec::new();
        if sum.unpriced_tokens > 0 {
            notes.push(m::unpriced_note(language, tokens(sum.unpriced_tokens)));
        }
        if sum.estimated_cost_usd > 0.0 {
            notes.push(m::estimated_note(
                language,
                format::cost(sum.estimated_cost_usd),
            ));
        }
        h_flex().gap_3().items_stretch().children(
            [
                (
                    "card-total",
                    k::MONTHLY_TOKENS_LABEL,
                    tokens(sum.total_tokens),
                    String::new(),
                ),
                (
                    "card-input",
                    k::MONTHLY_INPUT_LABEL,
                    tokens(sum.total_input_tokens),
                    share(sum.total_input_tokens),
                ),
                (
                    "card-cache",
                    k::MONTHLY_CACHE_INPUT_LABEL,
                    tokens(sum.total_cache_read_tokens),
                    share(sum.total_cache_read_tokens),
                ),
                (
                    "card-output",
                    k::MONTHLY_OUTPUT_LABEL,
                    tokens(sum.total_output_tokens),
                    share(sum.total_output_tokens),
                ),
                (
                    "card-cost",
                    k::ESTIMATED_COST_LABEL,
                    format::cost(sum.total_cost_usd),
                    notes.join(" · "),
                ),
            ]
            .map(|(id, label, value, note)| {
                let label = t(label, cx);
                panel(cx)
                    .id(id)
                    .role(Role::Group)
                    .test_support()
                    .aria_label(format!("{label} {value} {note}").trim_end().to_string())
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(muted(label, cx))
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .font_features(tabular())
                            .child(value),
                    )
                    .when(!note.is_empty(), |card| card.child(muted(note, cx)))
            }),
        )
    }

    fn trend_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = |id: &'static str, label, metric: Metric| {
            Button::new(id)
                .label(t(label, cx))
                .selected(self.metric == metric)
                .on_click(cx.listener(move |this, _, _, cx| this.set_metric(metric, cx)))
        };
        panel(cx)
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(heading(t(k::AGENT_TREND_TITLE_MONTHLY, cx)))
                    .child(
                        ButtonGroup::new("metric")
                            .small()
                            .child(choice(
                                "metric-cost",
                                k::AGENT_TREND_METRIC_COST,
                                Metric::Cost,
                            ))
                            .child(choice(
                                "metric-tokens",
                                k::AGENT_TREND_METRIC_TOKENS,
                                Metric::Tokens,
                            )),
                    ),
            )
            .children(self.trend.clone())
    }

    fn agent_table(&self, report: &MonthlyDetailsResponse, cx: &App) -> impl IntoElement {
        let mut rows: Vec<_> = report.agent_breakdown.iter().collect();
        rows.sort_by(|(left_id, left), (right_id, right)| {
            (right.total_cost_usd.total_cmp(&left.total_cost_usd))
                .then(right.total_tokens.cmp(&left.total_tokens))
                .then(left_id.cmp(right_id))
        });
        let all = &report.summary;
        let body = rows.into_iter().map(|(id, usage)| {
            let name = h_flex()
                .gap_2()
                .child(
                    div()
                        .size_2p5()
                        .flex_none()
                        .rounded_full()
                        .bg(agents::color(id)),
                )
                .child(agents::name(id));
            TableRow::new()
                .child(TableCell::new().w(px(220.)).flex_none().child(name))
                .children(numbers([
                    format::number(usage.total_sessions as u64),
                    format::token(usage.total_input_tokens as f64),
                    format::token(usage.total_output_tokens as f64),
                    format::token(usage.total_cache_read_tokens as f64),
                    format::token(usage.total_tokens as f64),
                    format::share_percent(usage.total_tokens as f64, all.total_tokens as f64),
                ]))
                .child(cost_cell(usage.total_cost_usd, usage.unpriced_tokens, cx))
        });
        let columns = [
            k::COL_SESSIONS_COUNT,
            k::COL_INPUT,
            k::COL_OUTPUT,
            k::COL_CACHE,
            k::COL_TOTAL,
            k::AGENT_SHARE_TOKEN_COL,
            k::COL_COST,
        ];
        panel(cx)
            .gap_3()
            .child(heading(t(k::AGENT_SHARE_TITLE, cx)))
            .child(table(
                "agents",
                t(k::AGENT_SHARE_TITLE, cx),
                (t(k::COL_ASSISTANT, cx), px(220.)),
                columns.map(|column| t(column, cx)),
                body,
            ))
    }

    fn model_table(&self, report: &MonthlyDetailsResponse, cx: &App) -> impl IntoElement {
        let mut models: Vec<_> = report.models.iter().collect();
        models.sort_by_key(|model| Reverse(model.total_tokens));
        let body = models.into_iter().map(|model| {
            let name = match &model.mode {
                Some(mode) => format!("{} · {mode}", model.model),
                None => model.model.clone(),
            };
            TableRow::new()
                .child(
                    TableCell::new()
                        .w(px(320.))
                        .flex_none()
                        .child(div().truncate().child(one_line(&name))),
                )
                .children(numbers([
                    format::number(model.sessions_count as u64),
                    format::token(model.total_input_tokens as f64),
                    format::token(model.total_output_tokens as f64),
                    format::token(model.total_cache_read_tokens as f64),
                    format::token(model.total_tokens as f64),
                ]))
                .child(cost_cell(model.cost_usd, model.unpriced_tokens, cx))
        });
        let columns = [
            k::COL_SESSIONS_COUNT,
            k::COL_INPUT,
            k::COL_OUTPUT,
            k::COL_CACHE,
            k::COL_TOTAL,
            k::COL_COST,
        ];
        panel(cx)
            .gap_3()
            .child(heading(t(k::MONTHLY_MODELS_TITLE, cx)))
            .child(table(
                "models",
                t(k::MONTHLY_MODELS_TITLE, cx),
                (t(k::COL_MODEL, cx), px(320.)),
                columns.map(|column| t(column, cx)),
                body,
            ))
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = &self.page else {
            return div().into_any_element();
        };
        let Some(report) = &page.report else {
            return muted(t(k::AGENT_SHARE_EMPTY, cx), cx).into_any_element();
        };
        v_flex()
            .gap_4()
            .child(self.cards(report, cx))
            .child(self.trend_panel(cx))
            .child(self.agent_table(report, cx))
            .child(self.model_table(report, cx))
            .into_any_element()
    }
}

impl Render for Monthly {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("monthly")
            .size_full()
            .overflow_y_scroll()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OlderMonth, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &NewerMonth, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Reload, _, cx| {
                this.show(this.month().map(str::to_string), cx)
            }))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                v_flex()
                    .gap_4()
                    .p_6()
                    .child(self.header(cx))
                    .child(self.body(cx)),
            )
    }
}

fn panel(cx: &App) -> Div {
    v_flex()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().group_box)
}

fn heading(text: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text)
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// 每個數字一樣寬，上下列才會對齊。
fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".to_string(), 1)]))
}

fn numbers<const N: usize>(values: [String; N]) -> [TableCell; N] {
    values.map(|value| {
        TableCell::new()
            .text_right()
            .font_features(tabular())
            .child(value)
    })
}

/// 沒有官方價格的用量不可以看起來像免費。
fn cost_cell(cost: f64, unpriced_tokens: u64, cx: &App) -> TableCell {
    let text = match (cost > 0.0, unpriced_tokens > 0) {
        (false, true) => t(k::UNPRICED, cx).to_string(),
        (true, true) => format!("{} +{}", format::cost(cost), t(k::UNPRICED, cx)),
        _ => format::cost(cost),
    };
    TableCell::new()
        .text_right()
        .font_features(tabular())
        .text_color(theme::gold(cx))
        .child(text)
}

/// 名稱來自記錄檔。換行會讓文字排版出錯，過長則拖慢畫面。
fn one_line(text: &str) -> String {
    text.chars()
        .take(200)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn table<const N: usize>(
    id: &'static str,
    name: &'static str,
    (first, width): (&'static str, gpui_kit::Pixels),
    columns: [&'static str; N],
    body: impl IntoIterator<Item = TableRow>,
) -> Table {
    Table::new()
        .id(id)
        .accessibility_label(name)
        .small()
        .child(
            TableHeader::new().child(
                TableRow::new()
                    // 不固定寬度時會被數字欄擠到只剩幾個字，看不出是哪個模型。
                    .child(TableHead::new().w(width).flex_none().child(first))
                    .children(columns.map(|column| TableHead::new().text_right().child(column))),
            ),
        )
        .child(TableBody::new().children(body))
}
