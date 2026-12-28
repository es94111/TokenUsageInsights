//! 日報的會話表格：標題列的篩選與搜尋、階層，以及只畫看得到的那幾列。

use super::{
    GUTTER, Panel,
    cards::{card, heading},
    chat::Target,
    models::{Source, agent_badge, source_badge},
    popup::Which,
    scrollbar,
    table::{
        self, Columns, Cost, badge, badge_width, cell_label, head, head_label, sort_head,
        text_width, tinted,
    },
};
use crate::{
    calc::{
        format,
        sessions::{self, By, Row, short},
        time,
    },
    i18n::{Key, k, t},
    report::{Page, is_all},
    select,
    theme::{Palette, color, mix, palette},
    ui::{self, Hot, icon, label, mono},
};
use gpui_kit::{
    AnyElement, App, BoxShadow, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, canvas, component::input::Input, div, point,
    prelude::FluentBuilder as _, px,
};
use token_usage_insights::handlers::{SessionSummary, UsageDetailsResponse};

const PAD: f32 = 10.0;
/// 這個表格在選取裡的名稱。
pub(super) const ROWS: &str = "sessions";
/// 名稱最寬多少。
const NAME: f32 = 250.0;
/// 視窗夠寬時，這兩欄最先變寬，但不會超過這裡的寬度。
const MOST: [(By, f32); 2] = [(By::Model, 210.0), (By::Cwd, 300.0)];
/// 畫面上下各多畫這麼多，捲動時才不會看到空白。
const EXTRA: f32 = 400.0;

/// 標題、排序的欄位，以及最少的寬度。
const HEADS: [(By, Key, f32); 13] = [
    (By::Name, k::COL_SESSION, 210.0),
    (By::Agent, k::COL_ASSISTANT, 128.0),
    (By::Model, k::COL_MODEL, 190.0),
    (By::Turns, k::COL_TURNS, 0.0),
    (By::Input, k::COL_INPUT, 0.0),
    (By::Output, k::COL_OUTPUT, 0.0),
    (By::Reasoning, k::COL_REASONING, 0.0),
    (By::Cache, k::COL_CACHE, 0.0),
    (By::Total, k::COL_TOTAL, 0.0),
    (By::Cost, k::COL_COST, 0.0),
    (By::Duration, k::COL_DURATION, 0.0),
    (By::Time, k::COL_TIME, 0.0),
    (By::Cwd, k::COL_PROJECT_CWD, 240.0),
];

/// 名稱欄與 Model 欄扣掉內距的寬度。
#[derive(Clone, Copy)]
struct Rooms {
    name: f32,
    model: f32,
}

/// 把多出來的空間分給各欄，規則是量原版得到的：先讓 [`MOST`] 的兩欄變寬，之後依比例
/// 分給其他欄。
fn spread(widths: &mut [f32], heads: &[(By, Key, f32)], room: f32) {
    let spare = (room - widths.iter().sum::<f32>()).max(0.0);
    let most = |by: By| MOST.into_iter().find(|(limited, _)| *limited == by);
    let wants: Vec<f32> = (heads.iter().zip(widths.iter()))
        .map(|((by, ..), width)| most(*by).map_or(0.0, |(_, most)| (most - width).max(0.0)))
        .collect();
    let wanted = wants.iter().sum::<f32>();
    let given = spare.min(wanted);
    if wanted > 0.0 {
        for (width, want) in widths.iter_mut().zip(wants) {
            *width += want * given / wanted;
        }
    }
    let is_open = |(by, ..): &(By, Key, f32)| most(*by).is_none();
    let open = heads.iter().zip(widths.iter());
    let sum: f32 = open.filter(|(head, _)| is_open(head)).map(|(_, w)| w).sum();
    for (head, width) in heads.iter().zip(widths) {
        if is_open(head) {
            *width *= 1.0 + (spare - given) / sum;
        }
    }
}

/// 名稱欄或 Model 欄裡的徽章。
struct Chip {
    text: SharedString,
    width: f32,
    height: f32,
    element: Div,
    /// 滑鼠停留時的完整名稱。
    hint: Option<SharedString>,
}

/// 依寬度換行，和瀏覽器的 `flex-wrap` 相同。回傳每一行的徽章與高度。
fn wrap(chips: Vec<Chip>, room: f32, gap: f32) -> (Vec<Vec<Chip>>, f32) {
    let mut lines: Vec<Vec<Chip>> = Vec::new();
    let mut used = 0.0;
    for chip in chips {
        match lines.last_mut() {
            // 原版只超出 0.02 也會換行。
            Some(line) if used + gap + chip.width <= room + 0.01 => {
                used += gap + chip.width;
                line.push(chip);
            }
            _ => {
                used = chip.width;
                lines.push(vec![chip]);
            }
        }
    }
    let height = lines.iter().map(|line| tallest(line)).sum::<f32>()
        + gap * lines.len().saturating_sub(1) as f32;
    (lines, height)
}

fn tallest(line: &[Chip]) -> f32 {
    line.iter().map(|chip| chip.height).fold(0.0, f32::max)
}

/// `id` 是哪一個會話的哪一欄。
fn stack(id: (&'static str, usize), lines: Vec<Vec<Chip>>, gap: f32) -> impl IntoElement + use<> {
    let mut count = 0;
    ui::column()
        .id(id)
        .gap(px(gap))
        .children(lines.into_iter().map(move |line| {
            let height = tallest(&line);
            count += line.len();
            let start = count - line.len();
            let chips = line.into_iter().enumerate();
            let chips = chips.map(|(ix, chip)| table::hinted(start + ix, chip.element, chip.hint));
            let chips = chips.collect::<Vec<_>>();
            ui::row().h(px(height)).gap(px(gap)).children(chips)
        }))
}

/// 子代理的小徽章：文字、底與框的顏色。
fn small(
    text: String,
    (dark, light): (u32, u32),
    room: f32,
    colors: &Palette,
    window: &Window,
    cx: &App,
) -> Chip {
    let hex = if colors.dark { dark } else { light };
    let (ground, edge) = if colors.dark {
        (0.1, 0.25)
    } else {
        (0.08, 0.2)
    };
    // 紫色的文字比底色亮一點。
    let tint = match hex {
        0xa78bfa => 0xc084fc,
        0xf43f5e => 0xfb7185,
        _ => hex,
    };
    let name = SharedString::from(text);
    let text = label(name.clone(), 10.0, ui::MEDIUM, color(tint, 1.0)).height(12.0);
    let width = text.width(window, cx) + 12.0;
    let element = ui::row()
        .h(px(16.0))
        .flex_none()
        .max_w(px(room))
        .px(px(5.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(color(hex, edge))
        .bg(color(hex, ground))
        .child(text.cut());
    // 下方 3 的外距也算進高度。
    Chip {
        text: name,
        width: width.min(room),
        height: 19.0,
        element: div().h(px(19.0)).child(element),
        hint: None,
    }
}

/// 會話名稱下方的來源或電腦名稱。
fn beside(source: &Source, window: &Window, cx: &App) -> Chip {
    let (width, element) = source.beside_name(window, cx);
    Chip {
        text: source.name().to_string().into(),
        width: width.min(160.0),
        height: 23.75,
        element: element.max_w(px(160.0)),
        hint: source.hint(cx),
    }
}

/// 會話的 `subagent` 角色和徽章重複，不顯示。
fn role(session: &SessionSummary) -> Option<String> {
    let role = session.agent_role.as_deref()?.trim();
    let same = ["", "subagent", "sub-agent"].contains(&role.to_lowercase().as_str());
    (!same).then(|| ui::one_line(role))
}

fn title(session: &SessionSummary) -> String {
    let name = if session.session_name.is_empty() {
        &session.session_id
    } else {
        &session.session_name
    };
    ui::one_line(name)
}

impl Panel {
    /// 開啟當天第 `ix` 個會話的內容。
    pub(super) fn open_session(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let report = self.page.as_ref().and_then(Page::day);
        let Some(session) = report.and_then(|report| report.sessions.get(ix)) else {
            return;
        };
        let device = self.device_name(session.device_id.as_deref(), cx);
        let target = Target::listed(session, device, cx);
        self.open_chat(target, window, cx);
    }

    /// 開啟當天編號是 `id` 的會話。
    pub fn open_session_named(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let report = self.page.as_ref().and_then(Page::day);
        let found = report.and_then(|report| {
            let mut sessions = report.sessions.iter();
            sessions.position(|session| session.session_id == id)
        });
        if let Some(ix) = found {
            self.open_session(ix, window, cx);
        }
    }

    pub(super) fn session_card(
        &self,
        page: &Page,
        report: &UsageDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let controls = self.session_controls(window, cx);
        // 標題、間隔與至少 620 的篩選列放不下就換行。
        let count = self.day.count(report, cx);
        let count = mono(count, 11.0, ui::SEMIBOLD, palette(cx).accent).width(window, cx) + 22.0;
        let title = heading(t(k::SESSIONS_TABLE_TITLE, cx), cx).width(window, cx) + 12.0 + count;
        let narrow =
            title + 16.0 + 620.0 > room + 2.0 || f32::from(window.viewport_size().width) <= 980.0;
        let name = self.session_title(report, cx);
        let head = if narrow {
            ui::column()
                .gap(px(16.0))
                .child(name)
                .child(controls.flex_none().justify_start())
        } else {
            ui::row()
                .h(px(40.0))
                .gap(px(16.0))
                .child(name)
                .child(controls)
        };
        card(cx)
            .gap(px(18.0))
            .child(head)
            .child(self.session_table(page, report, room, window, cx))
    }

    fn session_title(&self, report: &UsageDetailsResponse, cx: &App) -> Div {
        let colors = palette(cx);
        let count = self.day.count(report, cx);
        let height = heading(t(k::SESSIONS_TABLE_TITLE, cx), cx).tall(cx) + 16.0;
        // 標題下方有 16 的外距，所以看起來比旁邊的徽章高。
        ui::row()
            .flex_none()
            .h(px(height))
            .gap(px(12.0))
            .child(
                div()
                    .h_full()
                    .child(heading(t(k::SESSIONS_TABLE_TITLE, cx), cx)),
            )
            .child(
                ui::row()
                    .id("session-count")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(count.clone())
                    .h(px(24.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(colors.accent.alpha(0.26))
                    .bg(colors.surface_selected)
                    .child(mono(count, 11.0, ui::SEMIBOLD, colors.accent).natural()),
            )
    }

    fn session_controls(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let day = &self.day;
        let none = day.folders.is_empty();
        let shown: SharedString = (day.folder.as_ref())
            .and_then(|folder| day.folders.iter().find(|(id, _)| id == folder))
            .map_or_else(
                || t(k::SESSION_CWD_FILTER_ALL, cx).into(),
                |(_, name)| ui::one_line(name).into(),
            );
        let hot = Hot::new("folder", 180, window, cx);
        let lit = if none { 0.0 } else { hot.t };
        let edge = if hot.focused {
            colors.accent
        } else {
            mix(colors.border, colors.border_strong, lit)
        };
        let name = t(k::SESSION_CWD_FILTER_ARIA_LABEL, cx);
        let face = if none {
            hot.watch(ui::row()).opacity(0.62)
        } else {
            hot.bind(ui::row())
                .on_click(cx.listener(|this, _, window, cx| this.open(Which::Folder, window, cx)))
        };
        let picker = face
            .role(Role::ComboBox)
            .aria_label(format!("{name}: {shown}"))
            // 展開清單時不可以蓋住它。
            .when(self.popup.is_none(), |field| {
                field.tooltip(ui::hint(shown.clone()))
            })
            .relative()
            .flex_1()
            .min_w_0()
            .max_w(px(340.0))
            .h(px(40.0))
            .pl(px(12.0))
            .pr(px(10.0))
            .gap(px(6.0))
            .justify_between()
            .rounded(px(8.0))
            .border_1()
            .border_color(edge)
            .bg(mix(colors.select, colors.select_hover, lit))
            .child(mono(shown, 12.48, ui::MEDIUM, colors.text).natural().cut())
            .child(icon("select-chevron", 12.0, colors.text))
            .child(ui::remember(self.boxes[Which::Folder as usize].clone()))
            .children(hot.outer_ring(8.0, cx));
        let caption = label(
            t(k::SESSION_CWD_FILTER_LABEL, cx),
            11.52,
            ui::SEMIBOLD,
            colors.muted,
        )
        .height(13.824);
        ui::row()
            .flex_1()
            .min_w_0()
            .justify_end()
            .gap(px(12.0))
            .child(
                ui::row()
                    .flex_grow(1.0)
                    .flex_shrink_1()
                    .flex_basis(px(330.0))
                    .min_w_0()
                    .max_w(px(420.0))
                    .gap(px(8.0))
                    .child(caption)
                    .child(picker),
            )
            .child(self.session_search(window, cx))
    }

    fn session_search(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = palette(cx);
        let search = &self.day.search;
        let (focused, empty) = {
            let state = search.read(cx).presentation();
            let focused = state.focus_handle().is_focused(window);
            (focused, search.read(cx).value().is_empty())
        };
        let tint = if focused { colors.accent } else { colors.muted };
        let clear = Hot::new("search-clear", 140, window, cx);
        let field = Input::new(search)
            .id("session-search")
            .aria_label(t(k::SESSION_SEARCH_LABEL, cx))
            .appearance(false)
            .focus_bordered(false)
            .px(px(0.0))
            .py(px(0.0))
            .h(px(24.0))
            .text_size(px(13.0))
            .line_height(px(18.0))
            .font_weight(ui::MEDIUM)
            .text_color(colors.text);
        ui::row()
            .relative()
            .flex_grow(1.0)
            .flex_shrink_1()
            .flex_basis(px(280.0))
            .min_w_0()
            .h(px(40.0))
            .px(px(12.0))
            .gap(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if focused {
                colors.accent.alpha(0.64)
            } else {
                colors.border
            })
            .bg(colors.select)
            .child(icon("search", 16.0, tint))
            .child(div().flex_1().min_w_0().mt(px(-3.0)).child(field))
            .when(!empty, |field| {
                field.child(
                    clear
                        .bind(ui::row())
                        .role(Role::Button)
                        .aria_label(t(k::DRAWER_SEARCH_CLEAR, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.day.search.update(cx, |search, cx| {
                                search.clean(window, cx);
                                search.focus(window, cx);
                            });
                        }))
                        .relative()
                        .size(px(16.0))
                        .justify_center()
                        .child(icon(
                            "clear",
                            12.0,
                            colors.is(color(0xffffff, 1.0), color(0x4a79bd, 1.0)),
                        ))
                        .children(clear.ring(4.0, cx)),
                )
            })
            .when(focused, |field| {
                field.child(
                    div()
                        .absolute()
                        .top(px(-4.0))
                        .left(px(-4.0))
                        .right(px(-4.0))
                        .bottom(px(-4.0))
                        .rounded(px(9.0))
                        .border(px(3.0))
                        .border_color(colors.accent.alpha(0.12)),
                )
            })
    }

    /// 名稱欄的徽章。
    fn name_chips(
        &self,
        session: &SessionSummary,
        room: f32,
        window: &Window,
        cx: &App,
    ) -> Vec<Chip> {
        let colors = palette(cx);
        let mut chips = Vec::new();
        let nested = is_child(session);
        if nested {
            let name = t(k::SUBAGENT_LABEL, cx).to_string();
            chips.push(small(name, (0xa78bfa, 0x7c3aed), room, &colors, window, cx));
        }
        if session.assistant_type != "cursor"
            && let Some(source) = source_badge(&session.source_kind, &session.assistant_type, cx)
        {
            chips.push(beside(&source, window, cx));
        }
        if let Some(name) = self.device_name(session.device_id.as_deref(), cx) {
            chips.push(beside(&Source::Plain(name.into()), window, cx));
        }
        if nested {
            let nickname = session.agent_nickname.as_deref().unwrap_or_default().trim();
            if !nickname.is_empty() {
                let name = ui::one_line(nickname);
                chips.push(small(name, (0x2dd4bf, 0x0d9488), room, &colors, window, cx));
            }
            if let Some(role) = role(session) {
                chips.push(small(role, (0xf43f5e, 0xe11d48), room, &colors, window, cx));
            }
        }
        chips
    }

    fn model_chips(&self, session: &SessionSummary, room: f32, cx: &App) -> Vec<Chip> {
        let colors = palette(cx);
        let model = SharedString::from(ui::one_line(&session.model));
        let mut chips = vec![Chip {
            text: model.clone(),
            width: badge_width(&model).min(room),
            height: 23.75,
            element: tinted(color(0x9b51e0, 0.1), color(0x9b51e0, 0.2))
                .max_w(px(room))
                .child(mono(model, 11.0, ui::MEDIUM, colors.badge_text).cut()),
            hint: None,
        }];
        if session.assistant_type == "cursor"
            && let Some(source) = source_badge(&session.source_kind, &session.assistant_type, cx)
        {
            chips.push(Chip {
                text: source.name().to_string().into(),
                width: source.width(),
                height: 23.75,
                element: source.element(cx),
                hint: source.hint(cx),
            });
        }
        if let Some(effort) = session
            .reasoning_effort
            .as_deref()
            .filter(|text| !text.is_empty())
        {
            let effort = SharedString::from(ui::one_line(effort));
            let ground = color(0x7f8ea3, 0.15);
            chips.push(Chip {
                text: effort.clone(),
                width: badge_width(&effort),
                height: 23.75,
                element: tinted(ground, colors.border).child(mono(
                    effort,
                    11.0,
                    ui::SEMIBOLD,
                    colors.reasoning,
                )),
                hint: None,
            });
        }
        chips
    }

    fn row_height(
        &self,
        session: &SessionSummary,
        row: &Row,
        rooms: Rooms,
        window: &Window,
        cx: &App,
    ) -> f32 {
        let nested = is_child(session);
        let (gap, room) = if nested {
            (4.0, rooms.name - row.depth as f32 * 16.0)
        } else {
            (0.0, rooms.name)
        };
        let chips = self.name_chips(session, rooms.name, window, cx);
        let (_, chips) = wrap(chips, room, gap);
        // 名稱 16.4、編號 13.75 加上方 2；子代理的徽章列下方還有 3。
        let name = 16.406 + 15.75 + chips + if nested { 3.0 } else { 0.0 };
        let model = self.model_chips(session, rooms.model, cx);
        let (_, model) = wrap(model, rooms.model, 6.0);
        name.max(model).max(24.0) + 19.0
    }

    fn session_table(
        &self,
        page: &Page,
        report: &UsageDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let all = is_all(&page.query.agent);
        let rows = &self.day.shown.rows;
        let heads: Vec<_> = (HEADS.into_iter())
            .filter(|(by, ..)| all || *by != By::Agent)
            .collect();
        let costs: Vec<_> = (rows.iter())
            .map(|row| {
                let session = &report.sessions[row.ix];
                let (cost, estimated) = (session.cost_usd, session.estimated_cost_usd);
                Cost::new(cost, estimated, session.unpriced_tokens, cx).color(colors.accent)
            })
            .collect();
        let widths = heads.iter().map(|(by, name, least)| {
            let title = head_label(t(*name, cx), colors.secondary).width(window, cx);
            let body = match by {
                _ if rows.is_empty() => 0.0,
                By::Agent => (rows.iter())
                    .map(|row| {
                        let agent = &report.sessions[row.ix].assistant_type;
                        badge_width(&crate::agents::short_name(agent)) + 20.0
                    })
                    .fold(0.0, f32::max),
                By::Cost => (costs.iter())
                    .map(|cost| cost.width(window, cx))
                    .fold(0.0, f32::max),
                By::Name | By::Model | By::Cwd | By::Turns => 0.0,
                _ => (rows.iter())
                    .map(|row| text_width(&value(*by, &report.sessions[row.ix])))
                    .fold(0.0, f32::max),
            };
            // 沒有任何一列時，這兩欄只剩標題的寬度，和原版相同。
            let least = match by {
                By::Name | By::Agent if rows.is_empty() => 0.0,
                _ => *least,
            };
            ((title + table::ARROW).max(body) + PAD * 2.0).max(least)
        });
        let mut widths: Vec<f32> = widths.collect();
        spread(&mut widths, &heads, room);
        let columns = Columns::fixed(widths);
        let sort = self.day.sort;
        let titles: Vec<_> = (heads.iter().enumerate())
            .map(|(ix, (by, name, _))| {
                let by = *by;
                let sorted = (sort.by == by).then_some(sort.rising);
                let click = cx.listener(move |this, _, _, cx| this.sort_sessions(by, cx));
                let id = ("session-sort", ix);
                sort_head(id, &columns, *name, sorted, click, window, cx)
            })
            .collect();
        let mut body = vec![head(titles, cx)];
        if rows.is_empty() {
            let text = t(self.day.nothing(), cx);
            body.push(
                ui::row()
                    .h(px(97.0))
                    .w(px(columns.total))
                    .justify_center()
                    .child(cell_label(text, ui::MEDIUM, colors.text))
                    .into_any_element(),
            );
        } else {
            body.extend(self.session_rows(report, &heads, &columns, &costs, window, cx));
        }
        let wide = columns.total > room + 0.5;
        let scroll = &self.table_scroll[4];
        div()
            .id("sessions")
            .test_support()
            .role(Role::Table)
            .aria_label(t(k::SESSIONS_TABLE_TITLE, cx))
            .relative()
            .rounded(px(6.0))
            .border_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("session-rows")
                    .w_full()
                    .when(wide, |area| {
                        area.overflow_x_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(scroll)
                            .pb(px(GUTTER))
                    })
                    .children(wide.then(|| ui::enter(ui::Area::Table(scroll.clone()))))
                    .child(ui::column().w(px(columns.total)).children(body))
                    .children(wide.then(ui::leave)),
            )
            .when(wide, |frame| {
                frame.child(scrollbar("session-bar", scroll, false, cx))
            })
            .into_any_element()
    }

    /// 自動更新在上方多了幾列時，跟著捲動，正在看的那一列才不會往下跑。
    fn hold_session(&self, report: &UsageDetailsResponse, tops: &[f32]) {
        if !self.day.hold.take() {
            return;
        }
        let anchor = self.day.anchor.borrow();
        let Some((key, before)) = anchor.as_ref() else {
            return;
        };
        let rows = self.day.shown.rows.iter();
        let mut same = rows.zip(tops);
        let same = same.find(|(row, _)| sessions::owned(&report.sessions[row.ix]) == *key);
        if let Some((_, now)) = same {
            let mut offset = self.scroll.offset();
            offset.y -= px(now - before);
            self.scroll.set_offset(offset);
        }
    }

    /// 只畫看得到的列，前後用空白撐開。
    fn session_rows(
        &self,
        report: &UsageDetailsResponse,
        heads: &[(By, Key, f32)],
        columns: &Columns,
        costs: &[Cost],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let rows = &self.day.shown.rows;
        let model = heads.iter().position(|(by, ..)| *by == By::Model);
        let rooms = Rooms {
            name: (columns.width(0) - PAD * 2.0).min(NAME),
            model: model.map_or(0.0, |ix| columns.width(ix) - PAD * 2.0),
        };
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let mut sum = 0.0;
        tops.push(0.0);
        for row in rows {
            sum += self.row_height(&report.sessions[row.ix], row, rooms, window, cx);
            // 版面只能對齊到半個像素，先取好才不會越差越多。
            tops.push((sum * 2.0_f32).round() / 2.0);
        }
        let screen = f32::from(window.viewport_size().height);
        self.hold_session(report, &tops);
        let scrolled = f32::from(self.scroll.offset().y);
        // 還不知道表格在哪裡時，先當作從畫面頂端開始。
        let start = self.day.top.get().map_or(0.0, |top| top + scrolled);
        let seen = |ix: usize| start + tops[ix + 1] > -EXTRA && start + tops[ix] < screen + EXTRA;
        let first = (0..rows.len()).find(|&ix| seen(ix)).unwrap_or(0);
        let last = (first..rows.len())
            .take_while(|&ix| seen(ix))
            .last()
            .unwrap_or(first);
        // 記住畫面上第一個完整的會話。
        let covered = super::header::height(window);
        let whole = (first..=last).find(|&ix| ix < rows.len() && start + tops[ix] >= covered);
        *self.day.anchor.borrow_mut() = whole
            .filter(|_| start < covered)
            .map(|ix| (sessions::owned(&report.sessions[rows[ix].ix]), tops[ix]));
        let (remembered, offset) = (self.day.top.clone(), self.scroll.clone());
        let panel = cx.entity().downgrade();
        let mark = canvas(
            move |bounds, _, cx| {
                let top = f32::from(bounds.origin.y - offset.offset().y);
                let before = remembered.replace(Some(top));
                // 位置改變就再畫一次，第一次出現或上方內容變高時才不會漏掉。
                if before.is_none_or(|before| (before - top).abs() > EXTRA / 2.0) {
                    cx.defer(move |cx| {
                        panel.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let space = |height: f32| div().h(px(height)).flex_none();
        let known = (crate::i18n::lang(cx), heads.len(), self.devices_print());
        let print = ui::print(&(self.day.shown.print, &report.home_dir, known));
        let mut body = vec![
            space(tops[first])
                .relative()
                .child(mark.absolute().top_0().size(px(1.0)))
                .child(select::rows(ROWS, rows.len(), print))
                .into_any_element(),
        ];
        let root = self.day.hovered;
        for ix in first..=last {
            let session = &report.sessions[rows[ix].ix];
            let height = tops[ix + 1] - tops[ix];
            let lit = root == Some(rows[ix].root);
            let place = Place {
                ix,
                rooms,
                height,
                lit,
                last: ix + 1 == rows.len(),
            };
            let cost = &costs[ix];
            let home = &report.home_dir;
            body.push(self.session_cells(session, heads, columns, place, (cost, home), window, cx));
        }
        let below = space(tops[rows.len()] - tops[last + 1]);
        body.push(below.child(select::row(rows.len())).into_any_element());
        body
    }

    #[allow(clippy::too_many_arguments)]
    fn session_cells(
        &self,
        session: &SessionSummary,
        heads: &[(By, Key, f32)],
        columns: &Columns,
        place: Place,
        (cost, home): (&Cost, &str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let row = &self.day.shown.rows[place.ix];
        let at = row.ix;
        let nested = is_child(session);
        let ix = place.ix;
        let on = gpui_kit::base::Transition::new(std::time::Duration::from_millis(160));
        let goal = if place.lit { 1.0 } else { 0.0 };
        let id = gpui_kit::ElementId::from(("session-lit", ix));
        let lit = gpui_kit::base::transition(id, goal, on.ease(ui::quart), window, cx);
        let family = colors.is(color(0x22d3ee, 0.06), color(0x0891b2, 0.06));
        let ground = if nested {
            colors.is(color(0xa78bfa, 0.015), color(0x7c3aed, 0.005))
        } else {
            gpui_kit::transparent_black()
        };
        let cells: Vec<_> = (heads.iter().enumerate())
            .map(|(at, (by, ..))| {
                let cell = columns.cell(at, PAD);
                let text = |tint| cell_label(value(*by, session), ui::MEDIUM, tint);
                match by {
                    By::Name => cell.child(self.session_name(session, row, place, window, cx)),
                    By::Agent => cell.child(agent_badge(&session.assistant_type, cx)),
                    By::Model => {
                        let room = place.rooms.model;
                        let (lines, _) = wrap(self.model_chips(session, room, cx), room, 6.0);
                        cell.child(stack(("model-chips", ix), lines, 6.0))
                    }
                    By::Turns => cell.child(badge(session.max_turn_no.to_string(), false, cx)),
                    By::Input | By::Output | By::Time => cell.child(text(colors.secondary)),
                    By::Reasoning => cell.child(text(colors.reasoning)),
                    By::Cache => cell.child(text(colors.cache)),
                    By::Total => {
                        cell.child(cell_label(value(*by, session), ui::BOLD, colors.total))
                    }
                    By::Cost => cell.child(cost.element(("session-cost", ix), cx)),
                    By::Duration => cell.child(text(colors.text)),
                    By::Cwd => {
                        let path = folder(session, home);
                        let full = SharedString::from(path.clone());
                        cell.child(
                            div()
                                .id(("session-cwd", ix))
                                .flex()
                                .min_w_0()
                                .tooltip(ui::hint(full))
                                .child(cell_label(path, ui::MEDIUM, colors.secondary).cut()),
                        )
                    }
                }
            })
            .collect();
        let root = row.root;
        let hot = Hot::new(("session-lift", ix), 0, window, cx);
        let hover = hot.listener();
        div()
            .id(("session-row", ix))
            .test_support()
            .role(Role::Row)
            .aria_label(format!(
                "{} · {} · {} · {}",
                title(session),
                value(By::Time, session),
                value(By::Total, session),
                cost.spoken()
            ))
            .cursor_pointer()
            .relative()
            .h(px(place.height))
            .flex()
            .flex_none()
            .top(px(-hot.jump()))
            .child(hot.mark())
            .border_b_1()
            .border_color(if place.last {
                gpui_kit::transparent_black()
            } else {
                colors.border
            })
            .when(place.last, |row| row.rounded_b(px(5.0)))
            .bg(mix(ground, family, lit))
            .when(lit > 0.0, |row| {
                row.shadow(vec![BoxShadow {
                    color: colors
                        .is(color(0x22d3ee, 0.15), color(0x0891b2, 0.15))
                        .opacity(lit),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(2.5),
                    spread_radius: px(0.0),
                    inset: true,
                }])
            })
            .on_hover(cx.listener(move |this, on: &bool, window, cx| {
                hover(on, window, cx);
                let next = on.then_some(root);
                // 移到下一列時，離開上一列的事件可能比較晚到。
                if *on || this.day.hovered == Some(root) {
                    this.day.hovered = next;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !select::was_dragged(window) {
                    this.open_session(at, window, cx);
                }
            }))
            .child(select::row(ix))
            .children(cells)
            .into_any_element()
    }

    /// 第 `ix` 列的文字，和畫面上相同。沒有畫出來的列也要能複製。
    pub(super) fn session_text(&self, ix: usize, window: &Window, cx: &App) -> String {
        let page = self.page.as_ref();
        let Some((page, report)) = page.and_then(|page| Some((page, page.day()?))) else {
            return String::new();
        };
        let session = &report.sessions[self.day.shown.rows[ix].ix];
        let texts = |chips: Vec<Chip>| chips.into_iter().map(|chip| chip.text.to_string());
        let mut cells = Vec::new();
        for (by, ..) in HEADS {
            cells.push(match by {
                By::Name => {
                    let mut parts: Vec<_> =
                        texts(self.name_chips(session, NAME, window, cx)).collect();
                    // 子代理的徽章在名稱上方，其他的在下方。
                    let at = if is_child(session) { parts.len() } else { 0 };
                    parts.insert(at, title(session));
                    parts.push(ui::one_line(&session.session_id));
                    parts.join(" ")
                }
                By::Agent if !is_all(&page.query.agent) => continue,
                By::Agent => crate::agents::short_name(&session.assistant_type).to_string(),
                By::Model => {
                    let chips = self.model_chips(session, NAME, cx);
                    texts(chips).collect::<Vec<_>>().join(" ")
                }
                By::Turns => session.max_turn_no.to_string(),
                By::Cost => {
                    let (cost, estimated) = (session.cost_usd, session.estimated_cost_usd);
                    Cost::new(cost, estimated, session.unpriced_tokens, cx).spoken()
                }
                By::Cwd => folder(session, &report.home_dir),
                _ => value(by, session),
            });
        }
        cells.join("\t")
    }

    fn session_name(
        &self,
        session: &SessionSummary,
        row: &Row,
        Place { ix, rooms, .. }: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let at = row.ix;
        let nested = is_child(session);
        let indent = if nested { row.depth as f32 * 16.0 } else { 0.0 };
        let gap = if nested { 4.0 } else { 0.0 };
        let chips = self.name_chips(session, rooms.name, window, cx);
        let (lines, _) = wrap(chips, rooms.name - indent, gap);
        let key = crate::calc::sessions::key(session);
        let hot = Hot::row(("session-name", ix), 0, &key, window, cx);
        let text = title(session);
        let full = SharedString::from(text.clone());
        let name = hot
            .bind_row(div())
            .role(Role::Button)
            .aria_label(format!("{}: {text}", t(k::OPEN_SESSION, cx)))
            .tooltip(ui::hint(full))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if !select::was_dragged(window) {
                    this.open_session(at, window, cx);
                }
            }))
            .relative()
            .flex()
            .w_full()
            .child(
                label(text, 13.12, ui::SEMIBOLD, colors.accent)
                    .height(16.406)
                    .cut(),
            )
            .children(
                hot.focused
                    .then(|| ui::ring(0.0, cx).top(px(-1.0)).bottom(px(-1.0))),
            );
        let id = div().flex().mt(px(2.0)).max_w(px(100.0)).child(
            mono(
                ui::one_line(&session.session_id),
                11.0,
                ui::SEMIBOLD,
                colors.muted,
            )
            .cut(),
        );
        let chips = (!lines.is_empty()).then(|| stack(("name-chips", ix), lines, gap));
        let connector = (nested && row.depth > 0).then(|| {
            div()
                .absolute()
                .top(px(2.0))
                .left(px((row.depth as f32 - 1.0) * 16.0 + 4.0))
                .w(px(8.0))
                .h(px(9.0))
                .border_l_1()
                .border_b_1()
                .border_color(colors.muted)
        });
        let column = ui::column()
            .relative()
            .w(px(rooms.name))
            .pl(px(indent))
            .children(connector);
        if nested {
            let parent = row.parent.and_then(|parent| {
                let report = self.page.as_ref()?.day()?;
                Some(title(&report.sessions[parent]))
            });
            let parent = parent.or_else(|| session.parent_session_id.clone());
            let hint = format!(
                "{}: {}",
                t(k::SUBAGENT_PARENT_LABEL, cx),
                ui::one_line(&parent.unwrap_or_default())
            );
            column
                .children(chips.map(|chips| {
                    div()
                        .id(("session-chips", ix))
                        .mb(px(3.0))
                        .tooltip(ui::hint(hint.into()))
                        .child(chips)
                }))
                .child(name)
                .child(id)
        } else {
            column.child(name).children(chips).child(id)
        }
    }
}

#[derive(Clone, Copy)]
struct Place {
    rooms: Rooms,
    ix: usize,
    height: f32,
    lit: bool,
    last: bool,
}

fn is_child(session: &SessionSummary) -> bool {
    (session.parent_session_id.as_deref()).is_some_and(|parent| !parent.is_empty())
}

/// 工作目錄那一欄。
fn folder(session: &SessionSummary, home: &str) -> String {
    let path = ui::one_line(&short(&session.cwd, home));
    if path.is_empty() { "-".into() } else { path }
}

/// 純文字的欄位。
fn value(by: By, session: &SessionSummary) -> String {
    let tokens = |count: u64| format::token(count as f64);
    match by {
        By::Input => tokens(session.total_input_tokens),
        By::Output => tokens(session.total_output_tokens),
        By::Reasoning => tokens(session.total_reasoning_tokens),
        By::Cache => tokens(session.total_cache_read_tokens),
        By::Total => tokens(session.total_tokens),
        By::Duration => format::duration(session.duration_ms),
        By::Time => time::local(&session.timestamp, "%H:%M:%S").unwrap_or("-".into()),
        _ => String::new(),
    }
}
