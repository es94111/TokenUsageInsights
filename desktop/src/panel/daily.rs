//! 日報的內容，以及工作目錄篩選與提示詞搜尋的狀態。

use super::{
    Kind, Panel,
    cards::{self, Stat, TABLE_INSET, card, heading},
    notice::prose,
    popup::Which,
};
use crate::{
    calc::{
        candles::{INTERVALS, PERIODS, Use},
        format,
        sessions::{self, Row, Sort},
        time,
    },
    chart::{
        kline::{self, Kline, cost_label},
        trend::{self, Trend},
    },
    i18n::{self, k, m, t},
    lane::Lane,
    report::{Page, Period, is_all},
    settings::Settings,
    theme::{mix, palette},
    ui::{self, Hot, label, mono},
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window,
    base::input::InputEvent,
    component::{
        calendar::{CalendarEvent, CalendarState, Date, Matcher},
        input::InputState,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashSet},
    rc::Rc,
    time::Duration,
};
use token_usage_insights::{
    handlers::{RawUsageEntry, SessionSummary, UsageDetailsResponse},
    reporting::{AgentBreakdown, DaySummary},
    reports,
};

/// 搜尋文字的長度上限，和看板相同。
const LONGEST: usize = 256;

/// 會話的完整身分，用來比對搜尋結果。
type Identity = [String; 5];

enum Found {
    Nothing,
    Searching,
    /// 符合的會話，以及無法搜尋的數量。
    Done(HashSet<Identity>, usize),
}

/// 篩選之後的結果。篩選、排序或資料改變時才重算。
#[derive(Default)]
pub(super) struct Shown {
    pub sum: DaySummary,
    pub agents: BTreeMap<String, AgentBreakdown>,
    /// 目前目錄裡的會話，還沒套用搜尋。
    pub total: usize,
    pub rows: Vec<Row>,
    /// 任何一列的內容或順序改變時會不同。
    pub print: u64,
}

pub(super) struct Day {
    kline: Entity<Kline>,
    trend: Entity<Trend>,
    pub sort: Sort,
    /// 選取的工作目錄；`None` 是全部。
    pub folder: Option<String>,
    pub folders: Vec<(String, String)>,
    /// 網址指定的工作目錄，讀到當天的資料後才能比對。
    asked: Option<String>,
    /// 目前的目錄來自網址。換日期時保留，自己選的則會清除，和網頁相同。
    linked: Option<String>,
    pub shown: Shown,
    /// 趨勢圖上的每一點是第幾個會話。
    plotted: Vec<usize>,
    pub search: Entity<InputState>,
    query: String,
    found: Found,
    /// 很慢，所以有自己的執行緒。換掉它就會停止舊的搜尋。
    searching: Option<Task<()>>,
    lane: Rc<Lane>,
    /// 搜尋過的資料；和目前的不同時要重新搜尋。
    searched: Option<Print>,
    /// 換了日期，下次畫面更新時清空搜尋框。
    clear: bool,
    pub calendar: Entity<CalendarState>,
    /// 滑過的家族。
    pub hovered: Option<usize>,
    /// 表格內容的頂端，不含捲動。
    pub top: Rc<std::cell::Cell<Option<f32>>>,
    /// 畫面上第一個完整的會話，以及它離表格頂端多遠。
    pub anchor: Rc<std::cell::RefCell<Option<(sessions::Owned, f32)>>>,
    /// 剛自動更新完，下一次畫面要把那個會話留在原處。
    pub hold: std::cell::Cell<bool>,
    _events: [Subscription; 2],
}

/// 資料有沒有改變：列數、會話數、Token 與耗時只會增加。
type Print = (usize, usize, u64, u64);

fn print(report: &UsageDetailsResponse) -> Print {
    let sum = &report.summary;
    (
        report.raw_entries.len(),
        sum.total_sessions,
        sum.total_tokens,
        sum.total_duration_ms,
    )
}

fn entry_key(entry: &RawUsageEntry) -> sessions::Key<'_> {
    fn text(text: &Option<String>) -> &str {
        text.as_deref().unwrap_or_default()
    }
    [
        &entry.assistant_type,
        entry.entry.source_kind.as_deref().unwrap_or("legacy"),
        text(&entry.entry.source_dir_key),
        &entry.entry.session_id,
        text(&entry.entry.parent_session_id).trim(),
    ]
}

/// K 線需要的每一筆用量。
fn uses<'a>(entries: impl Iterator<Item = &'a RawUsageEntry>) -> Vec<Use> {
    entries
        .filter_map(|entry| {
            let tokens = entry.entry.delta_tokens.as_ref()?;
            let minute = time::minute(&entry.entry.timestamp)?;
            let cache = tokens.cache_read.unwrap_or(0) + tokens.cache_write.unwrap_or(0);
            let used = Use::split(minute, tokens.input, tokens.output, cache, tokens.total);
            (used.total() > 0).then_some(Use {
                cost: entry.cost_usd,
                estimated: entry.estimated_cost_usd,
                unpriced: entry.unpriced_tokens,
                ..used
            })
        })
        .collect()
}

impl Day {
    pub fn new(
        lane: &Rc<Lane>,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Panel>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).clean_on_escape());
        let calendar =
            cx.new(|cx| CalendarState::new(window, cx).time_zone(jiff::tz::TimeZone::UTC));
        let change = |this: &mut Panel,
                      search: &Entity<InputState>,
                      event: &InputEvent,
                      window: &mut Window,
                      cx: &mut Context<Panel>| {
            // 輸入法還在組字時先不搜尋。
            if !matches!(event, InputEvent::Change) || search.read(cx).is_composing() {
                return;
            }
            let mut text = search.read(cx).value().to_string();
            // 太長時留下前面的部分。
            if let Some((end, _)) = text.char_indices().nth(LONGEST) {
                text.truncate(end);
                let short = text.clone();
                search.update(cx, |search, cx| search.set_value(short, window, cx));
            }
            this.search_for(text.trim().to_string(), cx);
        };
        let typed = cx.subscribe_in(&search, window, change);
        let picked = cx.subscribe_in(
            &calendar,
            window,
            |this: &mut Panel, _, event, window, cx| {
                let CalendarEvent::Selected(date) = event;
                let kind = this.popup.as_ref().map(|popup| popup.kind);
                this.close(window, cx);
                let day = date.start().and_then(|day| time::date(&day.to_string()));
                match (day, kind) {
                    (Some(day), Some(Which::Start)) => this.set_range(day, this.range.1, cx),
                    (Some(day), Some(Which::End)) => this.set_range(this.range.0, day, cx),
                    (Some(day), Some(Which::From)) => this.set_search_day(0, Some(day), cx),
                    (Some(day), Some(Which::To)) => this.set_search_day(1, Some(day), cx),
                    (Some(day), _) => this.show_period(Period::Day(Some(day)), cx),
                    (None, _) => {}
                }
            },
        );
        let panel = cx.entity().downgrade();
        let open = Rc::new(move |ix, window: &mut Window, cx: &mut gpui_kit::App| {
            panel
                .update(cx, |panel, cx| {
                    if let Some(session) = panel.day.plotted.get(ix).copied() {
                        panel.open_session(session, window, cx);
                    }
                })
                .ok();
        });
        let empty = kline::Data::new(&[], settings.minutes, time::today());
        Self {
            kline: cx.new(|cx| Kline::new(time::today(), empty, cx)),
            trend: cx.new(|cx| Trend::new(trend::Kind::Sessions, open, cx)),
            sort: Sort::default(),
            folder: None,
            folders: Vec::new(),
            asked: None,
            linked: None,
            shown: Shown::default(),
            plotted: Vec::new(),
            search,
            query: String::new(),
            found: Found::Nothing,
            searching: None,
            lane: Rc::new(lane.beside("search")),
            searched: None,
            clear: false,
            calendar,
            hovered: None,
            top: Default::default(),
            anchor: Default::default(),
            hold: Default::default(),
            _events: [typed, picked],
        }
    }

    /// 需要視窗才能做的更新。
    pub fn prepare(&mut self, window: &mut Window, cx: &mut Context<Panel>) {
        let hint = t(k::SESSION_SEARCH_PLACEHOLDER, cx);
        let clear = std::mem::take(&mut self.clear);
        self.search.update(cx, |search, cx| {
            if search.presentation().placeholder() != hint {
                search.set_placeholder(hint, window, cx);
            }
            if clear {
                search.set_value("", window, cx);
            }
        });
    }

    /// 正在搜尋或只看某個目錄。輸入法還在組字時也算。
    pub fn is_filtered(&self, cx: &gpui_kit::App) -> bool {
        self.folder.is_some() || !self.search.read(cx).value().is_empty()
    }

    /// 要換到別的報表，不再搜尋。
    pub fn forget_search(&mut self) {
        self.query.clear();
        self.found = Found::Nothing;
        self.searching = None;
        self.clear = true;
    }

    /// 選取的目錄；網址剛指定、還沒讀到資料時是指定的那一個。`moving` 代表正要換到另一天，
    /// 這時自己選的目錄即將清除。
    pub fn wanted_folder(&self, moving: bool) -> Option<String> {
        let kept = if moving { &self.linked } else { &self.folder };
        let asked = self.asked.as_ref().or(kept.as_ref());
        asked.filter(|folder| !folder.is_empty()).cloned()
    }

    /// 下一次讀到資料時只看這個目錄。
    pub fn ask_folder(&mut self, folder: String) {
        self.linked = None;
        self.asked = Some(folder);
    }

    /// 換到另一天：網址帶入的目錄仍然有效，自己選的清除。
    pub fn leave_day(&mut self) {
        self.folder = None;
        if self.asked.is_none() {
            self.asked = self.linked.clone();
        }
    }

    fn in_folder(&self, session: &SessionSummary) -> bool {
        (self.folder.as_ref()).is_none_or(|folder| sessions::folder(&session.cwd) == *folder)
    }

    /// 只重算表格的列。滑鼠停著的家族維持變色。
    fn arrange(&mut self, report: &UsageDetailsResponse, before: Option<sessions::Owned>) {
        let matches = |session: &SessionSummary| match &self.found {
            Found::Done(found, _) => found.contains(&sessions::key(session).map(str::to_owned)),
            _ => true,
        };
        let shown: Vec<usize> = (report.sessions.iter().enumerate())
            .filter(|(_, session)| self.in_folder(session) && matches(session))
            .map(|(ix, _)| ix)
            .collect();
        self.shown.rows = sessions::rows(&report.sessions, &shown, self.sort);
        let rows = self.shown.rows.iter();
        let rows = rows.map(|row| (&report.sessions[row.ix], row.depth));
        let rows = serde_json::to_string(&rows.collect::<Vec<_>>());
        self.shown.print = ui::print(&rows.unwrap_or_default());
        let is_same = |ix: &usize| Some(sessions::owned(&report.sessions[*ix])) == before;
        self.hovered = (self.shown.rows.iter())
            .find(|row| is_same(&row.ix))
            .map(|row| row.root);
    }

    /// 網址指定的目錄只用在那一次讀取。
    pub fn drop_asked(&mut self) {
        self.asked = None;
    }

    /// 滑鼠停著的家族，換成另一份資料之前要先記下來。
    pub fn hovered_session(&self, report: &UsageDetailsResponse) -> Option<sessions::Owned> {
        report.sessions.get(self.hovered?).map(sessions::owned)
    }

    /// 標題旁的數量。
    pub fn count(&self, report: &UsageDetailsResponse, cx: &gpui_kit::App) -> String {
        let language = i18n::lang(cx);
        let (rows, total) = (self.shown.rows.len(), self.shown.total);
        match &self.found {
            Found::Searching => t(k::SESSION_SEARCH_LOADING, cx).into(),
            Found::Done(_, missed) if *missed > 0 && self.folder.is_none() => {
                m::session_search_count_partial(language, rows, total, missed)
            }
            Found::Done(..) => m::session_search_count(language, rows, total),
            Found::Nothing if self.folder.is_some() => {
                m::session_cwd_filter_count(language, rows, report.sessions.len())
            }
            Found::Nothing => m::session_count(language, rows as u64),
        }
    }

    /// 表格沒有任何一列時的說明。
    pub fn nothing(&self) -> i18n::Key {
        match (&self.found, &self.folder) {
            (Found::Done(..), Some(_)) => k::PLACEHOLDER_NO_SESSION_CWD_SEARCH_RESULTS,
            (Found::Done(..), None) => k::PLACEHOLDER_NO_SESSION_SEARCH_RESULTS,
            (_, Some(_)) => k::PLACEHOLDER_NO_SESSION_CWD_RESULTS,
            _ => k::PLACEHOLDER_NO_SESSIONS,
        }
    }
}

impl Panel {
    /// 讀到新的報表。`same` 代表仍是同一天、同一個 Agent。
    pub(super) fn day_loaded(
        &mut self,
        same: bool,
        hovered: Option<sessions::Owned>,
        cx: &mut Context<Self>,
    ) {
        self.live.finished(true);
        if !same {
            self.day.leave_day();
            self.day.forget_search();
        }
        self.filter_day(hovered, cx);
        let report = self.page.as_ref().and_then(Page::day);
        let changed = report.is_some_and(|report| self.day.searched != Some(print(report)));
        // 正在搜尋時先讓它做完，結束後會再比對一次。
        if changed && !self.day.query.is_empty() && self.day.searching.is_none() {
            self.run_search(Duration::ZERO, cx);
        }
    }

    pub(super) fn choose_folder(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        self.day.folder = folder;
        self.day.linked = None;
        self.filter_day(None, cx);
        cx.notify();
    }

    pub(super) fn sort_sessions(&mut self, by: sessions::By, cx: &mut Context<Self>) {
        self.day.sort.pick(by);
        if let Some(report) = self.page.as_ref().and_then(Page::day) {
            self.day.arrange(report, None);
        }
        cx.notify();
    }

    /// 依工作目錄重新加總，並更新表格與圖表。
    fn filter_day(&mut self, hovered: Option<sessions::Owned>, cx: &mut Context<Self>) {
        let Some(report) = self.page.as_ref().and_then(Page::day) else {
            return;
        };
        let day = &mut self.day;
        day.folders = sessions::folders(&report.sessions, &report.home_dir);
        if let Some(asked) = &day.asked {
            day.folder = sessions::find_folder(&day.folders, asked, &report.home_dir);
            // 找到過才記住，否則很久以前的網址會突然套用到別的報表。
            if day.folder.is_some() {
                day.linked = Some(asked.clone());
            }
        }
        let known = |folder: &String| day.folders.iter().any(|(id, _)| id == folder);
        day.folder = day.folder.take().filter(known);
        let kept: Vec<_> = (report.sessions.iter())
            .filter(|session| day.in_folder(session))
            .collect();
        day.shown.total = kept.len();
        day.shown.agents = sessions::agents(kept.iter().copied());
        day.shown.sum = if day.folder.is_some() {
            sessions::summary(kept.iter().copied())
        } else {
            report.summary.clone()
        };
        day.arrange(report, hovered);
        self.rebuild_day_chart(cx);
    }

    pub(super) fn rebuild_day_chart(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.page.as_ref().and_then(Page::day) else {
            return;
        };
        let day = &self.day;
        let kept: Vec<_> = (report.sessions.iter())
            .filter(|session| day.in_folder(session))
            .collect();
        if self.settings.trend {
            const MOST: usize = 15;
            let mut kept: Vec<_> = (report.sessions.iter().enumerate())
                .filter(|(_, session)| day.in_folder(session))
                .collect();
            kept.sort_by_key(|(_, session)| time::parse(&session.timestamp));
            let kept = &kept[kept.len().saturating_sub(MOST)..];
            let plotted = kept.iter().map(|(ix, _)| *ix).collect();
            let sessions: Vec<_> = kept.iter().map(|(_, session)| *session).collect();
            let data = latest(&sessions, cx);
            day.trend.update(cx, |trend, cx| trend.show(data, cx));
            self.day.plotted = plotted;
            return;
        }
        let keys: HashSet<_> = kept.iter().map(|session| sessions::key(session)).collect();
        let entries = (report.raw_entries.iter())
            .filter(|entry| day.folder.is_none() || keys.contains(&entry_key(entry)));
        let Some(date) = time::date(&report.date) else {
            return;
        };
        let data = kline::Data::new(&uses(entries), self.settings.minutes, date);
        day.kline.update(cx, |kline, cx| kline.show(date, data, cx));
    }

    fn search_for(&mut self, query: String, cx: &mut Context<Self>) {
        if self.day.query == query {
            return;
        }
        self.day.query = query;
        self.day.searching = None;
        self.day.found = Found::Nothing;
        if !self.day.query.is_empty() {
            self.day.found = Found::Searching;
            self.run_search(Duration::from_millis(250), cx);
        }
        // 搜尋時先顯示未篩選的結果。
        if let Some(report) = self.page.as_ref().and_then(Page::day) {
            self.day.arrange(report, None);
        }
        cx.notify();
    }

    /// 已經有結果時留著它，直到新的結果出來。
    fn run_search(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let Some(report) = page.day() else { return };
        self.day.searched = Some(print(report));
        let (date, scope) = (report.date.clone(), page.query.clone());
        let (lane, query) = (self.day.lane.clone(), self.day.query.clone());
        self.day.searching = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let pending = lane.read_until(move |conn, cancel| {
                let stop = || cancel.is_cancelled();
                reports::search_prompts(conn, &date, &scope.agent, &scope.device, &query, &stop)
            });
            let result = pending.await;
            this.update(cx, |this, cx| this.search_done(result, cx))
                .ok();
        }));
    }

    fn search_done(
        &mut self,
        result: Result<token_usage_insights::session_search::SessionSearchResponse, String>,
        cx: &mut Context<Self>,
    ) {
        self.day.searching = None;
        match result {
            Ok(result) => {
                let identity = |found: token_usage_insights::session_search::SessionSearchMatch| {
                    let text = Option::unwrap_or_default;
                    [
                        found.assistant_type,
                        found.source_kind,
                        text(found.source_dir_key),
                        found.session_id,
                        text(found.parent_session_id),
                    ]
                };
                let found = result.matches.into_iter().map(identity).collect();
                self.day.found = Found::Done(found, result.unavailable_sessions);
            }
            Err(error) => {
                // 下次讀到資料時再試一次。
                self.day.searched = None;
                if matches!(self.day.found, Found::Searching) {
                    self.day.found = Found::Nothing;
                }
                let text = format!("{}: {error}", t(k::SESSION_SEARCH_FAILED, cx));
                self.notify(Kind::Error, text, cx);
            }
        }
        if let Some(report) = self.page.as_ref().and_then(Page::day) {
            let changed = self.day.searched.is_some_and(|old| old != print(report));
            self.day.arrange(report, None);
            if changed {
                self.run_search(Duration::ZERO, cx);
            }
        }
        cx.notify();
    }

    /// 日報的月曆只能選有記錄以來到今天的日期；區間沒有限制，本週的最後一天可能還沒到。
    pub(super) fn prepare_calendar(
        &self,
        kind: Which,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let civil = |text: &str| text.parse::<jiff::civil::Date>().ok();
        let known = (self.page.as_ref()).filter(|page| page.query.period.is_day());
        let oldest = known.and_then(|page| civil(page.known.last()?));
        let today = civil(&time::today().to_string());
        let chosen = match kind {
            Which::Start => civil(&self.range.0.to_string()),
            Which::End => civil(&self.range.1.to_string()),
            Which::From => self.finder.days[0].and_then(|day| civil(&day.to_string())),
            Which::To => self.finder.days[1].and_then(|day| civil(&day.to_string())),
            _ => self.wanted.period.text().and_then(|day| civil(&day)),
        };
        self.day.calendar.update(cx, |calendar, cx| {
            let shut = if kind == Which::Date {
                Matcher::interval(oldest, today)
            } else {
                Matcher::custom(|_| false)
            };
            calendar.set_disabled_matcher(Matcher::custom(|_| false), window, cx);
            calendar.set_date(Date::Single(chosen.or(today)), window, cx);
            calendar.set_disabled_matcher(shut, window, cx);
        });
    }

    pub(super) fn daily(
        &self,
        page: &Page,
        report: &UsageDetailsResponse,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let gap = |height: f32| div().h(px(height)).flex_none().into_any_element();
        let shown = &self.day.shown;
        let stats = day_stats(&shown.sum, cx);
        let mut parts = vec![cards::stats(stats, room, window, cx).into_any_element()];
        if is_all(&page.query.agent) {
            parts.push(gap(28.0));
            let inner = room - TABLE_INSET;
            let share = self.share((&shown.sum, &shown.agents), inner, window, cx);
            parts.push(share.into_any_element());
            parts.push(gap(28.0));
        } else {
            parts.push(gap(42.0));
        }
        parts.push(self.day_chart(window, cx).into_any_element());
        parts.push(gap(52.0));
        let models: Vec<_> = report.models.iter().collect();
        let table = self.model_table(page, &models, room - TABLE_INSET, window, cx);
        parts.push(
            card(cx)
                .gap(px(18.0))
                .child(heading(t(k::DAILY_MODELS_TITLE, cx), cx))
                .child(table)
                .into_any_element(),
        );
        parts.push(gap(28.0));
        let table = self.session_card(page, report, room - TABLE_INSET, window, cx);
        parts.push(table.into_any_element());
        parts.push(gap(14.0));
        ui::column().w_full().children(parts)
    }

    fn day_chart(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let trend = self.settings.trend;
        let (title, caption) = if trend {
            (k::CHART_DAILY_TITLE, k::CHART_TREND_CAPTION)
        } else {
            (k::CHART_DAILY_KLINE_TITLE, k::CHART_KLINE_CAPTION)
        };
        let gold = colors.gold;
        let badge = ui::row()
            .h(px(20.0))
            .px(px(7.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(gold.alpha(0.38))
            .bg(gold.alpha(0.1))
            .child(mono(t(k::CHART_EXPERIMENTAL, cx), 10.4, ui::BOLD, gold).height(10.4));
        let name = heading(t(title, cx), cx);
        let head = div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(16.0))
            .mb(px(12.0))
            .child(
                ui::column()
                    .min_w_0()
                    .child(
                        ui::row()
                            .h(px(name.tall(cx)))
                            .gap(px(8.0))
                            .child(name)
                            .when(!trend, |row| row.child(badge)),
                    )
                    .child(
                        div()
                            .mt(px(6.0))
                            .max_w(px(518.4))
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .child(prose(t(caption, cx), colors.muted, cx)),
                    ),
            )
            .child(self.chart_toggle(window, cx));
        let body: AnyElement = if trend {
            self.day.trend.clone().into_any_element()
        } else {
            ui::column()
                .child(self.market(cx))
                .child(self.day.kline.clone())
                .child(self.intervals(window, cx))
                .into_any_element()
        };
        card(cx).child(head).child(body)
    }

    /// 趨勢與 K 線。整個是一顆按鈕，按哪裡都會切換。
    fn chart_toggle(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = palette(cx);
        let trend = self.settings.trend;
        let hot = Hot::new("chart-mode", 180, window, cx);
        let ease = gpui_kit::base::Transition::new(Duration::from_millis(180)).ease(ui::quart);
        let goal = if trend { 1.0 } else { 0.0 };
        let slide = gpui_kit::base::transition("chart-mode-lit", goal, ease, window, cx);
        // 兩格一樣寬，取文字比較長的那一格。
        let text = |name| label(t(name, cx), 11.52, ui::BOLD, colors.muted).width(window, cx);
        let wide = text(k::CHART_MODE_TREND).max(text(k::CHART_MODE_KLINE)) + 16.0;
        let option = |name, lit: f32| {
            div()
                .w(px(wide.max(48.0)))
                .flex_none()
                .h(px(26.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(colors.surface_selected.opacity(lit))
                .child(
                    label(
                        t(name, cx),
                        11.52,
                        ui::BOLD,
                        mix(colors.muted, colors.accent, lit),
                    )
                    .height(11.52),
                )
        };
        hot.bind(div())
            .role(Role::Switch)
            .aria_label(t(k::CHART_MODE_TOGGLE_LABEL, cx))
            .aria_toggled((!trend).into())
            .on_click(cx.listener(|this, _, _, cx| {
                this.save(|settings| settings.trend = !settings.trend);
                this.rebuild_day_chart(cx);
                cx.notify();
            }))
            .relative()
            .flex()
            .flex_none()
            .h(px(34.0))
            .p(px(3.0))
            .gap(px(2.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(mix(colors.border, colors.border_strong, hot.t))
            .bg(colors.surface_2)
            .child(option(k::CHART_MODE_TREND, slide))
            .child(option(k::CHART_MODE_KLINE, 1.0 - slide))
            .children(hot.outer_ring(8.0, cx))
    }

    /// 整天的摘要，平移圖表不會改變它。
    fn market(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const SPACE: f32 = 11.52 * 0.6;
        let colors = palette(cx);
        let kline = self.day.kline.read(cx);
        let data = kline.data();
        let (active, cost, estimated, unpriced) = data.sums();
        let plain = |text: String| mono(text, 11.52, ui::REGULAR, colors.secondary).natural();
        let strong = |text: String, tint| mono(text, 11.52, ui::BOLD, tint).natural();
        let pair = || ui::row().gap(px(SPACE));
        let line = || {
            div()
                .w(px(1.0))
                .h(px(14.0))
                .flex_none()
                .bg(colors.border_strong)
        };
        let price = super::table::Cost::new(cost, estimated, unpriced, cx).color(colors.gold);
        let price = pair()
            .child(plain(t(k::ESTIMATED_COST_LABEL, cx).into()))
            .child(price.line(
                "market-cost",
                strong(price.text(), colors.gold),
                11.52,
                false,
                cx,
            ));
        let mut parts = vec![
            plain(format!("{} K", kline::interval(data.minutes))).into_any_element(),
            line().into_any_element(),
            pair()
                .child(strong(format::number(active as u64), colors.text))
                .child(plain(t(k::CHART_ACTIVE_CANDLES, cx).into()))
                .into_any_element(),
            line().into_any_element(),
            pair()
                .child(plain(t(k::CHART_DAY_TOTAL, cx).into()))
                .child(strong(format::token(data.total() as f64), colors.text))
                .into_any_element(),
            line().into_any_element(),
            price.into_any_element(),
        ];
        if let Some(slope) = data.slope {
            let name = format!("MA{PERIODS} {}", t(k::CHART_SLOPE_LABEL, cx));
            parts.push(line().into_any_element());
            parts.push(
                pair()
                    .child(plain(name))
                    .child(strong(format::token_rate(slope.rate), colors.average))
                    .into_any_element(),
            );
            let (mark, name, tint, ground, edge) = match slope.momentum() {
                Ordering::Greater => (
                    "↑",
                    k::CHART_MOMENTUM_ACCELERATING,
                    colors.green,
                    colors.green.alpha(0.09),
                    colors.green.alpha(0.34),
                ),
                Ordering::Less => (
                    "↓",
                    k::CHART_MOMENTUM_COOLING,
                    colors.secondary,
                    colors.purple.alpha(0.11),
                    colors.purple.alpha(0.42),
                ),
                Ordering::Equal => (
                    "→",
                    k::CHART_MOMENTUM_STEADY,
                    colors.muted,
                    colors.surface_2,
                    colors.border,
                ),
            };
            let change = slope.change.map_or(String::new(), |change| {
                format!(" {}%", format::to_fixed(change.abs().min(999.0), 1))
            });
            let text = format!("{mark} {}{change}", t(name, cx));
            parts.push(
                ui::row()
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(edge)
                    .bg(ground)
                    .child(strong(text, tint))
                    .into_any_element(),
            );
        }
        div()
            .id("market")
            .flex()
            .h(px(28.0))
            .mb(px(8.0))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            // 不能被壓縮，否則放不下的部分會被切掉，也捲不動。
            .child(ui::row().h_full().flex_none().gap(px(8.0)).children(parts))
    }

    fn intervals(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let buttons = INTERVALS.map(|minutes| {
            let on = self.settings.minutes == minutes;
            let hot = Hot::new(("interval", minutes as usize), 180, window, cx);
            let name = kline::interval(minutes);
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
                .aria_label(format!("{} {name}", t(k::CHART_INTERVAL_LABEL, cx)))
                .aria_toggled(on.into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.save(|settings| settings.minutes = minutes);
                    this.rebuild_day_chart(cx);
                    this.day.kline.update(cx, |kline, cx| kline.to_latest(cx));
                    cx.notify();
                }))
                .relative()
                .min_w(px(52.0))
                .h(px(32.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(edge)
                .bg(ground)
                .child(mono(name, 11.52, ui::SEMIBOLD, tint).natural())
                .children(hot.outer_ring(6.0, cx))
        });
        div()
            .flex()
            .justify_center()
            .gap(px(4.0))
            .mt(px(12.5))
            .pt(px(12.0))
            .border_t_1()
            .border_color(colors.border)
            .children(buttons)
    }

    /// 側欄的當日彙整指標。沒有資料時顯示「-」。
    pub(super) fn quick_stats(&self, cx: &gpui_kit::App) -> Div {
        let colors = palette(cx);
        let has = (self.page.as_ref()).is_some_and(|page| page.day().is_some());
        let sum = &self.day.shown.sum;
        let or = |text: String| if has { text } else { "-".into() };
        let (cost, estimated) = (sum.total_cost_usd, sum.estimated_cost_usd);
        let cost = super::table::Cost::new(cost, estimated, sum.unpriced_tokens, cx);
        let cache = or(format::token(sum.total_cache_read_tokens as f64));
        let cards = [
            (
                "quick-sessions",
                k::STAT_TOTAL_SESSIONS,
                sum.total_sessions.to_string(),
                None,
            ),
            (
                "quick-tokens",
                k::STAT_TOTAL_TOKENS,
                format::token(sum.total_tokens as f64),
                Some(m::stat_cache_read(i18n::lang(cx), cache)),
            ),
            ("quick-cost", k::ESTIMATED_COST_LABEL, cost.spoken(), None),
            (
                "quick-duration",
                k::STAT_API_DURATION,
                format::duration(sum.total_duration_ms),
                None,
            ),
            (
                "quick-requests",
                k::STAT_TOTAL_REQUESTS,
                sum.total_requests.to_string(),
                None,
            ),
        ];
        ui::column()
            .gap(px(12.0))
            .children(cards.map(|(id, name, value, note)| {
                let (name, value) = (t(name, cx), or(value));
                let shown = |text: String| label(text, 15.0, ui::BOLD, colors.text).height(19.0);
                use gpui_kit::TestSupportExt as _;
                ui::column()
                    .id(id)
                    .test_support()
                    .role(Role::Group)
                    .aria_label(format!("{name} {value}"))
                    .p(px(12.0))
                    .gap(px(4.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface_1)
                    .child(label(name, 10.0, ui::REGULAR, colors.secondary))
                    .child(if has && id == "quick-cost" {
                        cost.line("quick-cost-value", shown(cost.text()), 10.0, true, cx)
                            .into_any_element()
                    } else {
                        shown(value).cut().into_any_element()
                    })
                    .children(note.map(|note| {
                        div()
                            .mt(px(2.0))
                            .child(label(note, 10.0, ui::MEDIUM, colors.muted).cut())
                    }))
            }))
    }
}

fn day_stats(sum: &DaySummary, cx: &gpui_kit::App) -> [Stat; 5] {
    let language = i18n::lang(cx);
    let tokens = |count: u64| format::token(count as f64);
    let total = format::number(sum.total_tokens);
    let share = |part: u64| format::percent(part as f64, sum.total_tokens as f64);
    let named = |key, part: u64| format!("{} ({})", t(key, cx), share(part));
    let input = sum.total_input_tokens;
    let formula =
        m::input_tokens_percentage_formula(language, format::number(input), share(input), &total);
    let detail = m::reasoning_tokens_value_tooltip(
        language,
        tokens(input),
        share(sum.total_reasoning_tokens),
        tokens(sum.total_reasoning_tokens),
    );
    let cache = sum.total_cache_read_tokens;
    let cache_formula =
        m::cache_read_percentage_formula(language, format::number(cache), share(cache), &total);
    let output = sum.total_output_tokens;
    let output_formula = m::output_tokens_percentage_formula(
        language,
        format::number(output),
        share(output),
        &total,
    );
    let mut cached = Stat::new(
        "card-cache",
        "cache",
        named(k::CHART_CACHE_LABEL, cache),
        tokens(cache),
    )
    .hint(cache_formula);
    if sum.total_cache_write_tokens > 0 {
        let written = tokens(sum.total_cache_write_tokens);
        cached = cached.note(format!("{}: {written}", t(k::CACHE_WRITE_LABEL, cx)));
    }
    [
        Stat::new(
            "card-total",
            "total",
            t(k::TOTAL_TOKENS_LABEL, cx),
            tokens(sum.total_tokens),
        ),
        Stat::new(
            "card-input",
            "input",
            named(k::INPUT_TOKENS_LABEL, input),
            tokens(input),
        )
        .hint(format!("{formula}\n{detail}")),
        cached,
        Stat::new(
            "card-output",
            "output",
            named(k::OUTPUT_TOKENS_LABEL, output),
            tokens(output),
        )
        .hint(output_formula),
        Stat::cost(sum, cx),
    ]
}

/// 最近 15 個會話，由舊到新。
fn latest(kept: &[&SessionSummary], cx: &gpui_kit::App) -> trend::Data {
    let name = |session: &&SessionSummary| -> SharedString {
        let at = time::local(&session.timestamp, "%H:%M").unwrap_or_default();
        let name: String = ui::one_line(&session.session_name)
            .chars()
            .take(10)
            .collect();
        format!("{at} ({name}...)").into()
    };
    trend::Data {
        labels: kept.iter().map(name).collect(),
        series: [
            kept.iter().map(|session| session.total_tokens).collect(),
            (kept.iter().map(|session| session.total_cache_read_tokens)).collect(),
            kept.iter()
                .map(|session| session.max_turn_no.into())
                .collect(),
        ],
        costs: (kept.iter())
            .map(|session| cost_label(session.cost_usd, session.unpriced_tokens, cx))
            .collect(),
    }
}
