//! 模型表格，以及展開後依日期分組的會話。

use super::{
    Panel,
    chat::Target,
    scrollbar,
    table::{
        self, Columns, Cost, badge, badge_width, cell_label, frame, head_label, placeholder,
        plain_head, plain_row, text_width, tinted,
    },
};
use crate::{
    agents,
    calc::{format, time},
    i18n::{self, k, m, t},
    report::{self, Page, Period, is_all},
    select,
    theme::{color, mix, palette},
    ui::{self, Hot, framed_logo, label, mono, slot},
};
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, InteractiveElement as _, IntoElement, ListAlignment,
    ListState, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, list, prelude::FluentBuilder as _, px,
};
use std::{collections::BTreeMap, rc::Rc};
use token_usage_insights::{handlers::ModelSessionDetail, reporting::MonthlyModelSummary};

const PAD: f32 = 10.0;
const MOST: f32 = 420.0;
/// 展開的明細在選取裡的名稱。
const DRILLED: &str = "drilled";

type Chosen = (String, Option<String>);

enum Sessions {
    Loading,
    Failed,
    Ready(Rc<Groups>, ListState),
}

/// 一次只展開一個模型。
#[derive(Default)]
pub(super) struct Drill {
    open: Option<(Chosen, Sessions)>,
    query: Option<Task<()>>,
    wheel: ui::Wheel,
}

enum Line {
    Summary,
    /// 日期、會話數、Token，以及是不是第一組。
    Date(Option<String>, u64, u64, bool),
    /// 第幾筆會話，以及是不是這一天的最後一筆。
    Session(usize, bool),
}

struct Groups {
    sessions: Vec<ModelSessionDetail>,
    lines: Vec<Line>,
    dates: usize,
    /// 內容改變時會不同。
    print: u64,
}

/// 一筆會話顯示的文字。
struct Detail {
    name: String,
    path: String,
    time: String,
    tokens: String,
}

impl Detail {
    fn new(session: &ModelSessionDetail, cx: &App) -> Self {
        let name = if session.session_name.is_empty() {
            &session.session_id
        } else {
            &session.session_name
        };
        Self {
            name: ui::one_line(name),
            path: if session.cwd.is_empty() {
                t(k::UNKNOWN_CWD, cx).to_string()
            } else {
                ui::one_line(&session.cwd)
            },
            time: time::local(&session.timestamp, "%H:%M:%S").unwrap_or("—".into()),
            tokens: format::token(session.total_tokens as f64),
        }
    }
}

impl Groups {
    fn new(sessions: Vec<ModelSessionDetail>) -> Self {
        let mut days: BTreeMap<Option<&str>, Vec<usize>> = BTreeMap::new();
        for (ix, session) in sessions.iter().enumerate() {
            days.entry(session.date.as_deref()).or_default().push(ix);
        }
        let mut lines = vec![Line::Summary];
        // 由新到舊；沒有日期的排最後，`None` 在 `BTreeMap` 裡本來就最小。
        for (at, (date, members)) in days.iter().rev().enumerate() {
            let tokens = members.iter().map(|&ix| sessions[ix].total_tokens).sum();
            let date = date.map(str::to_string);
            lines.push(Line::Date(date, members.len() as u64, tokens, at == 0));
            let last = members.len() - 1;
            lines.extend(
                members
                    .iter()
                    .enumerate()
                    .map(|(at, &ix)| Line::Session(ix, at == last)),
            );
        }
        let dates = days.len();
        let print = ui::print(&serde_json::to_string(&sessions).unwrap_or_default());
        Self {
            sessions,
            lines,
            dates,
            print,
        }
    }

    fn summary(&self, language: i18n::Lang) -> String {
        let sessions = self.sessions.len() as u64;
        m::model_sessions_summary(language, self.dates as u64, sessions)
    }

    fn height(&self) -> f32 {
        self.lines.iter().map(Line::height).sum::<f32>() + 16.0 + 2.0
    }

    /// 另一份清單的第 `ix` 列，在這一份的第幾列。
    fn find(&self, other: &Self, ix: usize) -> usize {
        let same = |line: &Line| match (line, other.lines.get(ix)) {
            (Line::Session(new, _), Some(Line::Session(old, _))) => {
                let key = |session: &ModelSessionDetail| {
                    let place = (session.source_kind.clone(), session.source_dir_key.clone());
                    let when = (session.date.clone(), session.assistant_type.clone());
                    (session.session_id.clone(), place, when)
                };
                key(&self.sessions[*new]) == key(&other.sessions[*old])
            }
            (Line::Date(new, ..), Some(Line::Date(old, ..))) => new == old,
            _ => false,
        };
        self.lines.iter().position(same).unwrap_or(ix)
    }
}

impl Line {
    fn height(&self) -> f32 {
        match self {
            Self::Summary => 12.0 + 15.0 + 12.0,
            Self::Date(.., true) => 23.0,
            Self::Date(.., false) => 25.0 + 23.0,
            Self::Session(_, last) => 55.5 + if *last { 0.0 } else { 2.0 },
        }
    }
}

/// 模型表格的標題。
pub(super) fn title(period: &Period) -> i18n::Key {
    match period {
        Period::Day(_) => k::DAILY_MODELS_TITLE,
        Period::Month(_) | Period::Range(..) => k::MONTHLY_MODELS_TITLE,
        Period::Year(_) => k::YEARLY_MODELS_TITLE,
    }
}

impl Drill {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

impl Panel {
    /// 報表重新讀取之後，同一個月份維持展開並更新內容。
    pub(super) fn refresh_sessions(&mut self, same: bool, cx: &mut Context<Self>) {
        if !same {
            self.models = Drill::default();
        } else if let Some((chosen, _)) = &self.models.open {
            let chosen = chosen.clone();
            self.read_sessions(chosen, cx);
        }
    }

    fn toggle_model(&mut self, chosen: Chosen, cx: &mut Context<Self>) {
        let close = (self.models.open.as_ref()).is_some_and(|(open, _)| *open == chosen);
        self.models = Drill::default();
        if !close {
            self.models.open = Some((chosen.clone(), Sessions::Loading));
            self.read_sessions(chosen, cx);
        }
        cx.notify();
    }

    fn read_sessions(&mut self, chosen: Chosen, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let (query, wanted) = (page.query.clone(), chosen.clone());
        let pending = self
            .lane
            .read(move |conn| report::sessions(conn, &query, &wanted.0, wanted.1.as_deref()));
        self.models.query = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |this, cx| {
                this.models.query = None;
                let shown = match result {
                    Ok(sessions) => {
                        let groups = Groups::new(sessions);
                        let count = groups.lines.len();
                        let state = ListState::new(count, ListAlignment::Top, px(200.0));
                        let state = state.measure_all();
                        // 重新整理後留在原本看到的會話，前面多了幾筆也一樣。
                        if let Some((open, Sessions::Ready(before, old))) = &this.models.open
                            && *open == chosen
                        {
                            let mut at = old.logical_scroll_top();
                            at.item_ix = groups.find(before, at.item_ix);
                            state.scroll_to(at);
                        }
                        Sessions::Ready(Rc::new(groups), state)
                    }
                    Err(_) => Sessions::Failed,
                };
                this.models.open = Some((chosen, shown));
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn model_table(
        &self,
        page: &Page,
        models: &[&MonthlyModelSummary],
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let lines: Vec<_> = models
            .iter()
            .enumerate()
            .map(|(ix, model)| {
                let mode = model.mode.as_deref().and_then(|mode| mode_badge(mode, cx));
                let cached = model.total_cache_read_tokens;
                (
                    (ix + 1).to_string(),
                    ui::one_line(&model.model),
                    mode,
                    format!("{} Sessions", model.sessions_count),
                    format::token(model.total_tokens as f64),
                    (cached > 0).then(|| {
                        let cached = format::token(cached as f64);
                        format!("{}{cached}", t(k::CACHE_PREFIX, cx))
                    }),
                    Cost::new(
                        model.cost_usd,
                        model.estimated_cost_usd,
                        model.unpriced_tokens,
                        cx,
                    ),
                )
            })
            .collect();
        let keys = [
            k::COL_RANK,
            k::COL_MODEL,
            k::COL_SESSIONS_COUNT,
            k::COL_TOTAL,
            k::COL_COST,
        ];
        // 展開鈕：左右內距 4、箭頭 10.56、間隔 8。
        let name_width = |name: &str, mode: &Option<Mode>| {
            let mode = mode.as_ref().map_or(0.0, |mode| mode.width() + 8.0);
            badge_width(name) + mode + 26.56
        };
        let note = |text: &str| mono(text.to_string(), 11.52, ui::REGULAR, colors.cache_note);
        let mut body = [0f32; 5];
        for (rank, name, mode, sessions, tokens, cached, cost) in &lines {
            let cached = cached
                .as_ref()
                .map_or(0.0, |text| note(text).width(window, cx));
            let widths = [
                badge_width(rank),
                name_width(name, mode).min(420.0),
                badge_width(sessions),
                text_width(tokens).max(cached),
                cost.width(window, cx),
            ];
            for (most, width) in body.iter_mut().zip(widths) {
                *most = most.max(width);
            }
        }
        let content = (0..keys.len())
            .map(|ix| {
                let title = head_label(t(keys[ix], cx), colors.secondary).width(window, cx);
                title.max(body[ix]) + PAD * 2.0
            })
            .collect();
        // 月報的表格可以縮得更窄，和原版相同。
        let least = if page.query.period.is_day() {
            940.0
        } else {
            0.0
        };
        let columns = Columns::new(content, room, least);
        let mut rows = vec![plain_head(&columns, &keys, cx)];
        let mut above = 0.0;
        for (ix, (rank, name, mode, sessions, tokens, cached, cost)) in
            lines.into_iter().enumerate()
        {
            let chosen: Chosen = (models[ix].model.clone(), models[ix].mode.clone());
            let open = (self.models.open.as_ref()).filter(|(open, _)| *open == chosen);
            let is_open = open.is_some();
            let hot = Hot::new(("model", ix), 160, window, cx);
            let toggle = Hot::row(("model-toggle", ix), 0, &chosen, window, cx);
            let turn = gpui_kit::base::Transition::new(std::time::Duration::from_millis(180))
                .ease(ui::quart);
            let goal = if is_open { 1.0 } else { 0.0 };
            let turn = gpui_kit::base::transition(
                ElementId::from(("model-turn", ix)),
                goal,
                turn,
                window,
                cx,
            );
            let edge = mix(color(0x9b51e0, 0.2), colors.accent.alpha(0.48), toggle.t);
            let button = toggle
                .bind_row(ui::row())
                .role(Role::Button)
                .aria_label(format!(
                    "{name} · {sessions} · {tokens} · {} · {}",
                    cost.spoken(),
                    t(k::MODEL_DRILLDOWN_HINT, cx)
                ))
                .aria_expanded(is_open)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !select::was_dragged(window) {
                        this.toggle_model(chosen.clone(), cx);
                    }
                }))
                .relative()
                .min_w_0()
                .gap(px(8.0))
                .px(px(4.0))
                .py(px(3.0))
                .rounded(px(6.0))
                // 箭頭是一個字，不要一起複製。
                .child(
                    div()
                        .flex()
                        .child(select::solid())
                        .child(chevron(turn, mix(colors.muted, colors.accent, turn))),
                )
                .child(
                    tinted(color(0x9b51e0, 0.1), edge)
                        .flex_shrink_1()
                        .min_w_0()
                        .child(mono(name, 11.0, ui::MEDIUM, colors.badge_text).cut()),
                )
                .children(mode.map(|mode| {
                    let hint = mode.hint(cx);
                    table::hinted(("mode", ix), mode.element(cx), hint)
                }))
                .children(toggle.ring(6.0, cx));
            let last = ix + 1 == models.len() && !is_open;
            // 沒有快取副行的列比較矮。
            let tall = if cached.is_some() { 52.797 } else { 48.797 };
            let height = slot(table::TOP + above, tall, 0);
            above += tall;
            rows.push(
                plain_row(&hot, height, last, cx)
                    .when(is_open, |row| {
                        row.bg(mix(colors.surface_2, colors.accent, 0.05))
                    })
                    .child(
                        columns
                            .cell(0, PAD)
                            .justify_center()
                            .child(badge(rank, ix < 3, cx)),
                    )
                    .child(columns.cell(1, PAD).child(button))
                    .child(columns.cell(2, PAD).child(badge(sessions, false, cx)))
                    .child(
                        columns.cell(3, PAD).child(
                            ui::column()
                                .gap(px(3.0))
                                .child(cell_label(tokens, ui::BOLD, colors.purple))
                                .children(cached.map(|text| note(&text))),
                        ),
                    )
                    .child(
                        columns
                            .cell(4, PAD)
                            .child(cost.element(("model-cost", ix), cx)),
                    )
                    .into_any_element(),
            );
            if let Some((_, sessions)) = open {
                let scope = is_all(&page.query.agent);
                rows.push(self.drill(sessions, scope, window, cx));
            }
        }
        let title = title(&page.query.period);
        let nothing = if page.query.period.is_day() {
            k::PLACEHOLDER_NO_DAILY_MODELS
        } else {
            k::PLACEHOLDER_NO_MODELS
        };
        if models.is_empty() {
            rows.push(placeholder(t(nothing, cx), cx));
        }
        frame(
            "models",
            t(title, cx),
            (&columns, room),
            &self.table_scroll[3],
            rows,
            cx,
        )
    }

    fn drill(
        &self,
        sessions: &Sessions,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let state = |text| {
            ui::row()
                .h(px(49.0))
                .justify_center()
                .gap(px(12.0))
                .bg(colors.surface_2)
                .border_b_1()
                .border_color(colors.border)
                .child(mono(text, 13.12, ui::MEDIUM, colors.muted))
        };
        match sessions {
            Sessions::Loading => state(t(k::MODEL_SESSIONS_LOADING, cx)).into_any_element(),
            Sessions::Failed => {
                let hot = Hot::new("sessions-again", 180, window, cx);
                let again = hot
                    .bind(ui::row())
                    .role(Role::Button)
                    .aria_label(t(k::MODEL_SESSIONS_RETRY, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_sessions(true, cx)))
                    .relative()
                    .h(px(32.0))
                    .px(px(12.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(mix(colors.border_strong, colors.accent.alpha(0.42), hot.t))
                    .bg(colors.surface_3)
                    .child(label(
                        t(k::MODEL_SESSIONS_RETRY, cx),
                        12.0,
                        ui::BOLD,
                        mix(colors.text, colors.accent, hot.t),
                    ))
                    .children(hot.outer_ring(6.0, cx));
                ui::row()
                    .h(px(64.0))
                    .justify_center()
                    .gap(px(12.0))
                    .bg(colors.surface_2)
                    .child(mono(
                        t(k::MODEL_SESSIONS_FAILED, cx),
                        13.12,
                        ui::MEDIUM,
                        colors.red,
                    ))
                    .child(again)
                    .into_any_element()
            }
            Sessions::Ready(groups, _) if groups.sessions.is_empty() => {
                state(t(k::MODEL_SESSIONS_UNAVAILABLE, cx)).into_any_element()
            }
            Sessions::Ready(groups, state) => {
                let height = groups.height().min(MOST);
                let count = groups.lines.len();
                let known = (i18n::lang(cx), all, self.devices_print());
                let print = ui::print(&(groups.print, known));
                let panel = cx.entity();
                let shown = groups.clone();
                let lines = list(state.clone(), move |ix, window, cx| {
                    panel.update(cx, |panel, cx| {
                        panel.session_line(&shown, ix, all, window, cx)
                    })
                });
                div()
                    .relative()
                    .h(px(height))
                    .border_y_1()
                    .border_color(colors.border)
                    .bg(colors.surface_2)
                    .child(ui::enter(ui::Area::List(state.clone())))
                    // 要放在清單前面，才會在清單處理完滾輪之後收到事件。
                    .child(ui::hold_wheel(state.clone(), self.models.wheel.clone()))
                    .child(select::rows(DRILLED, count, print))
                    .child(lines.size_full())
                    .child(select::row(count))
                    .child(ui::leave())
                    .child(scrollbar("sessions-bar", state, true, cx))
                    .into_any_element()
            }
        }
    }

    fn session_line(
        &self,
        groups: &Groups,
        ix: usize,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let language = i18n::lang(cx);
        let Some(line) = groups.lines.get(ix) else {
            return div().into_any_element();
        };
        let end = ix + 1 == groups.lines.len();
        let height = line.height() + if end { 16.0 } else { 0.0 };
        let area = div()
            .w_full()
            .h(px(height))
            .pl(px(16.0))
            .pr(px(24.0))
            .flex()
            .flex_col()
            .child(select::row(ix));
        match line {
            Line::Summary => area.pt(px(12.0)).child(mono(
                groups.summary(language),
                12.0,
                ui::BOLD,
                colors.secondary,
            )),
            Line::Date(date, count, tokens, first) => {
                let hot = Hot::new(("session-date", ix), 0, window, cx);
                let known = date.is_some();
                let text = date
                    .clone()
                    .unwrap_or_else(|| t(k::UNKNOWN_DATE, cx).into());
                let tint = if known { colors.accent } else { colors.muted };
                let cell = |column| div().flex().child(select::cell(column));
                let button = ui::row()
                    .h(px(19.0))
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .child(mono(text.clone(), 12.0, ui::BOLD, tint));
                let button = if let Some(date) = date.clone() {
                    hot.bind_row(button.relative().bg(colors.accent.alpha(0.1 * hot.t)))
                        .role(Role::Button)
                        .aria_label(format!("{text} · {}", t(k::VIEW_DATE, cx)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !select::was_dragged(window) {
                                this.open_part(&date, cx);
                            }
                        }))
                        .children(hot.ring(4.0, cx))
                        .into_any_element()
                } else {
                    button.into_any_element()
                };
                let small = |text: String| mono(text, 11.2, ui::MEDIUM, colors.muted);
                let tokens = format::token(*tokens as f64);
                area.when(!first, |area| {
                    area.child(div().h(px(1.0)).my(px(12.0)).bg(colors.border))
                })
                .child(
                    ui::row()
                        .h(px(19.0))
                        .gap(px(12.0))
                        .child(cell(0).child(button))
                        .child(cell(1).child(small(m::model_sessions_count(language, *count))))
                        .child(cell(2).child(small(m::model_tokens_count(language, tokens)))),
                )
            }
            Line::Session(at, _) => {
                area.child(self.session_row((ix, *at), &groups.sessions[*at], all, window, cx))
            }
        }
        .into_any_element()
    }

    /// 展開的明細第 `ix` 列的文字，和畫面上相同。沒有畫出來的列也要能複製。
    pub(super) fn drilled_text(&self, ix: usize, cx: &App) -> String {
        let Some((_, Sessions::Ready(groups, _))) = &self.models.open else {
            return String::new();
        };
        let all = (self.page.as_ref()).is_some_and(|page| is_all(&page.query.agent));
        let language = i18n::lang(cx);
        match &groups.lines[ix] {
            Line::Summary => groups.summary(language),
            Line::Date(date, count, tokens, _) => {
                let date = date.as_deref().unwrap_or(t(k::UNKNOWN_DATE, cx));
                let tokens = format::token(*tokens as f64);
                let count = m::model_sessions_count(language, *count);
                format!(
                    "{date}\t{count}\t{}",
                    m::model_tokens_count(language, tokens)
                )
            }
            Line::Session(at, _) => {
                let shown = Detail::new(&groups.sessions[*at], cx);
                let session = &groups.sessions[*at];
                let source = source_badge(&session.source_kind, &session.assistant_type, cx);
                let parts = [
                    Some(shown.name),
                    all.then(|| agents::short_name(&session.assistant_type).to_string()),
                    source.map(|source| source.name().to_string()),
                    self.device_name(session.device_id.as_deref(), cx),
                    Some(shown.path),
                ];
                let name = parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
                format!("{name}\t{}\t{}", shown.time, shown.tokens)
            }
        }
    }

    /// 電腦改名時，表格裡的名稱也會改變。
    pub(super) fn devices_print(&self) -> u64 {
        let devices = self.page.iter().flat_map(|page| &page.devices);
        let names = devices.map(|device| (&device.id, &device.name));
        ui::print(&names.collect::<Vec<_>>())
    }

    /// 其他電腦的名稱；這台電腦的會話不標示。
    pub(super) fn device_name(&self, id: Option<&str>, cx: &App) -> Option<String> {
        let (page, id) = (self.page.as_ref()?, id?);
        let device = page.devices.iter().find(|device| device.id == id);
        Some(device.map_or_else(
            || t(k::DEVICE_UNKNOWN, cx).to_string(),
            |device| ui::one_line(&device.name),
        ))
    }

    fn open_drilled(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Sessions::Ready(groups, _))) = &self.models.open else {
            return;
        };
        let Some(session) = groups.sessions.get(at) else {
            return;
        };
        let device = self.device_name(session.device_id.as_deref(), cx);
        let target = Target::drilled(session, device, cx);
        self.open_chat(target, window, cx);
    }

    fn session_row(
        &self,
        (ix, at): (usize, usize),
        session: &ModelSessionDetail,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let hot = Hot::new(("session", ix), 0, window, cx);
        let Detail {
            name,
            path,
            time,
            tokens,
        } = Detail::new(session, cx);
        let agent = all.then(|| agent_badge(&session.assistant_type, cx));
        let device = self.device_name(session.device_id.as_deref(), cx);
        let end = |column, width: f32| {
            let cell = div().flex().flex_none().w(px(width)).justify_end();
            cell.child(select::cell(column))
        };
        hot.bind_row(ui::row())
            .role(Role::Button)
            .aria_label(format!(
                "{}: {time} · {tokens} · {name}",
                t(k::OPEN_SESSION, cx)
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !select::was_dragged(window) {
                    this.open_drilled(at, window, cx);
                }
            }))
            .relative()
            .h(px(55.5))
            .px(px(12.0))
            .gap(px(12.0))
            .rounded(px(6.0))
            .bg(colors.surface_hover.opacity(hot.t))
            .child(
                ui::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(select::cell(0))
                    .child(
                        ui::row()
                            .h(px(24.0))
                            .gap(px(8.0))
                            .child(mono(name, 12.48, ui::BOLD, colors.text).cut())
                            .children(agent)
                            .children(
                                source_badge(&session.source_kind, &session.assistant_type, cx)
                                    .map(|source| {
                                        let hint = source.hint(cx);
                                        table::hinted(("source", ix), source.element(cx), hint)
                                    }),
                            )
                            .children(device.map(|name| badge(name, false, cx))),
                    )
                    .child(
                        div()
                            .id(("session-path", ix))
                            .flex()
                            .min_w_0()
                            .tooltip(ui::hint(path.clone().into()))
                            .child(mono(path, 10.72, ui::MEDIUM, colors.muted).cut()),
                    ),
            )
            .child(end(1, 74.0).child(mono(time, 11.2, ui::MEDIUM, colors.secondary)))
            .child(end(2, 72.0).child(mono(tokens, 11.2, ui::BOLD, colors.gold)))
            .children(hot.ring(6.0, cx))
            .into_any_element()
    }
}

/// 「›」，展開時轉 90 度。
fn chevron(turn: f32, tint: gpui_kit::Hsla) -> AnyElement {
    use gpui_kit::{Transformation, radians};
    if turn <= 0.0 {
        // 原版是一個字。轉動時才改用圖形，因為文字不能旋轉。
        let sign = mono("›", 17.6, ui::MEDIUM, tint).height(17.6);
        return sign.into_any_element();
    }
    let turn = Transformation::rotate(radians(std::f32::consts::FRAC_PI_2 * turn));
    let icon = ui::icon("angle", 10.56, tint).with_transformation(turn);
    icon.into_any_element()
}

/// 有工具顏色與標誌的徽章。
pub(super) fn agent_badge(id: &str, cx: &App) -> Div {
    let color = agents::text_color(id, palette(cx).dark);
    let (ground, edge) = agents::badge(id);
    tinted(ground, edge)
        .gap(px(6.0))
        .child(framed_logo(id, 14, cx))
        .child(mono(agents::short_name(id), 11.0, ui::MEDIUM, color))
}

/// 會話從哪個程式來。
pub(super) enum Source {
    Plain(SharedString),
    /// 後面是滑鼠停留時的完整名稱。
    Known(SharedString, &'static str),
    Cursor {
        name: &'static str,
        agent: bool,
    },
}

type Mode = Source;

fn mode_badge(mode: &str, cx: &App) -> Option<Source> {
    let (key, agent) = match mode {
        "agent" => (k::SOURCE_CURSOR_AGENT, true),
        "ide" => (k::SOURCE_CURSOR_IDE, false),
        _ => return None,
    };
    let name = t(key, cx);
    Some(Source::Cursor { name, agent })
}

impl Source {
    /// 完整的名稱，例如「GitHub Copilot in VS Code」。
    pub fn hint(&self, cx: &App) -> Option<SharedString> {
        match self {
            Self::Plain(_) => None,
            Self::Known(_, hint) => Some((*hint).into()),
            Self::Cursor { agent, .. } => {
                let name = if *agent {
                    k::SOURCE_CURSOR_AGENT_TITLE
                } else {
                    k::SOURCE_CURSOR_IDE_TITLE
                };
                Some(t(name, cx).into())
            }
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Plain(name) | Self::Known(name, _) => name,
            Self::Cursor { name, .. } => name,
        }
    }

    pub fn width(&self) -> f32 {
        badge_width(self.name())
    }

    /// 會話名稱欄裡的樣子：和名稱相同的字型與顏色。
    pub fn beside_name(&self, window: &Window, cx: &App) -> (f32, Div) {
        let colors = palette(cx);
        let name = label(self.name().to_string(), 11.0, ui::MEDIUM, colors.accent);
        let name = name.height(13.75);
        let width = name.width(window, cx) + 22.0;
        (
            width,
            tinted(table::badge_ground(cx), colors.border).child(name),
        )
    }

    pub fn element(&self, cx: &App) -> Div {
        let agent = match self {
            Self::Plain(name) | Self::Known(name, _) => return badge(name.clone(), false, cx),
            Self::Cursor { agent, .. } => *agent,
        };
        let (ground, edge, tint) = match (agent, palette(cx).dark) {
            (true, true) => ((0xa855f7, 0.14), (0xc084fc, 0.38), 0xd8b4fe),
            (true, false) => ((0x9333ea, 0.1), (0x7e22ce, 0.28), 0x7e22ce),
            (false, true) => ((0x2dd4bf, 0.12), (0x5eead4, 0.34), 0x5eead4),
            (false, false) => ((0x14b8a6, 0.1), (0x0d9488, 0.28), 0x0f766e),
        };
        let name = mono(self.name().to_string(), 11.0, ui::MEDIUM, color(tint, 1.0));
        tinted(color(ground.0, ground.1), color(edge.0, edge.1)).child(name.spacing(0.22))
    }
}

/// 規則和網頁的 `getSessionSourceBadge` 相同。
pub(super) fn source_badge(kind: &str, agent: &str, cx: &App) -> Option<Source> {
    let (name, hint) = match (kind, agent) {
        ("vscode-chat", _) => ("VS Code", "GitHub Copilot in VS Code"),
        ("copilot-app", _) => ("App", "GitHub Copilot App"),
        ("antigravity-app", _) => ("App", "Antigravity App"),
        (_, "antigravity") => ("CLI", "Antigravity CLI"),
        (_, "copilot") => ("CLI", "GitHub Copilot CLI"),
        ("codex-cli", _) => ("CLI", "Codex CLI"),
        ("codex-desktop", _) => ("Desktop", "Codex Desktop"),
        ("cursor-agent", _) => return mode_badge("agent", cx),
        ("cursor-ide", _) => return mode_badge("ide", cx),
        ("grok-build-usage", _) => (
            t(k::GROK_SOURCE_USAGE, cx),
            t(k::GROK_SOURCE_USAGE_TITLE, cx),
        ),
        ("grok-build-context", _) => (
            t(k::GROK_SOURCE_CONTEXT, cx),
            t(k::GROK_SOURCE_CONTEXT_TITLE, cx),
        ),
        _ => return None,
    };
    Some(Source::Known(name.into(), hint))
}
