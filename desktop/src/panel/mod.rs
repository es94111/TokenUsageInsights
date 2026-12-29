//! 面板的外框：目前看什麼、讀取資料、快捷鍵、選單與通知。

mod cards;
pub mod chat;
mod cloud;
mod daily;
mod follow;
mod guide;
mod header;
mod import;
mod live;
mod models;
mod monthly;
mod notice;
pub mod popup;
mod prices;
pub mod search;
mod sessions;
mod share;
pub mod sheet;
mod sidebar;
mod table;

use crate::{
    agents,
    calc::time,
    chart::{
        OnPick,
        stacked::{Agent, Metric, Stacked},
        trend::{self, Trend},
    },
    i18n::{self, Lang, k, t},
    lane::Lane,
    link::{Link, Tab},
    report::{self, Body, Page, Period, Query, is_all},
    select::{self, Ground},
    settings::{Settings, Store},
    theme::{self, palette},
    ui::{self, icon, label, mono, quart},
};
use chrono::NaiveDate;
use gpui_kit::{
    App, AppContext as _, ClickEvent, ClipboardItem, Context, Div, ElementId, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window, WindowControlArea, actions,
    base::{
        Scrollbar, ScrollbarHandle, ScrollbarMode, ScrollbarThumbStyle, ScrollbarTrackStyle,
        Transition, transition,
    },
    canvas,
    component::ThemeMode,
    deferred, div, fill, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder as _,
    px, size,
};
use popup::Popup;
use std::{mem::discriminant, rc::Rc, sync::Arc, time::Duration};
use token_usage_insights::{prices::feed, reader::Connection, sync::DeviceScope};

actions!(
    panel,
    [
        Older,
        Newer,
        Reload,
        ToggleSidebar,
        Search,
        LineUp,
        LineDown,
        PageUp,
        PageDown,
        Top,
        Bottom,
        SpaceDown,
        SpaceUp,
        CopyLink,
        OpenLink,
        CopyText,
    ]
);

pub const CONTEXT: &str = "Panel";
const SIDEBAR: f32 = 292.0;
/// 捲軸的寬度，內容右側會留下這個位置。
const GUTTER: f32 = 8.0;
/// 主區左右的留白。
fn margin(window: &Window) -> f32 {
    if is_narrow(window) { 20.0 } else { 32.0 }
}

/// 後端的錯誤是「中文說明: 原因」。畫面已經用目前的語言說明是什麼失敗，其他語言只留原因。
fn reason(error: &str, language: i18n::Lang) -> &str {
    let chinese = matches!(language, i18n::Lang::ZhTw | i18n::Lang::ZhCn);
    match error.split_once(": ") {
        Some((head, reason)) if !chinese && !head.is_ascii() => reason,
        _ => error,
    }
}

/// 這麼窄時側欄平常收起，打開時蓋在內容上面。
fn is_narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) <= 992.0
}

/// macOS 的紅黃綠按鈕需要的高度。
const TITLE_BAR: f32 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };

type Load = Arc<dyn Fn(&Connection, &Query) -> Result<Page, String> + Send + Sync>;

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Info,
    Done,
    Error,
}

struct Toast {
    id: usize,
    kind: Kind,
    text: SharedString,
    leaving: bool,
}

pub struct Panel {
    lane: Rc<Lane>,
    load: Load,
    store: Store,
    settings: Settings,
    /// 使用者要看的範圍，標題與側欄跟著它；內容在查到之前維持舊的並變淡。
    wanted: Query,
    page: Option<Page>,
    error: Option<SharedString>,
    /// 換掉它就會停止舊的查詢。
    query: Option<Task<()>>,
    /// 同一範圍重新讀取時不變淡。
    quiet: bool,
    /// 使用者按了重新整理，完成時要說一聲。
    asked: bool,
    /// 上次看的月份與年份，切回來時沿用。
    month: Option<String>,
    year: Option<String>,
    /// 區間欄位目前的日期；不正確時還沒有套用。
    range: (NaiveDate, NaiveDate),
    /// 視窗很窄時，側欄有沒有打開。
    drawer: bool,
    /// 側欄是否收合。
    collapsed: bool,
    stacked: Option<Entity<Stacked>>,
    /// 月報的每日趨勢與年報的每月趨勢。
    trend: Entity<Trend>,
    months: Entity<Trend>,
    days: monthly::Sort,
    day: daily::Day,
    live: live::Live,
    follow: follow::Follow,
    models: models::Drill,
    popup: Option<Popup>,
    /// 右側開著的對話。
    chat: Option<chat::Chat>,
    /// 讀記錄檔可能很慢，所以有自己的執行緒。
    chats: Lane,
    finder: search::Finder,
    /// 可以選取文字的地方：報表內容、側欄與頁首。
    grounds: [Ground; 3],
    /// 正在收集新的用量。
    collecting: bool,
    /// 正在寫入資料庫或等待選擇檔案。
    writing: bool,
    /// 多台電腦同步正在做的事。關掉設定再打開，仍然看得到。
    cloud_doing: Option<cloud::Doing>,
    /// 開著的對話框。
    sheet: Option<sheet::Sheet>,
    toasts: Vec<Toast>,
    toast_count: usize,
    scroll: ScrollHandle,
    side_scroll: ScrollHandle,
    table_scroll: [ScrollHandle; 5],
    /// 下拉清單要貼著的欄位，順序是 [`popup::Which`]。
    boxes: [ui::Place; popup::Which::COUNT],
    focus: FocusHandle,
    /// 有紅黃綠按鈕的視窗才需要上方那一條。
    title_bar: bool,
    _events: [Subscription; 2],
}

impl Panel {
    pub fn new(lane: Rc<Lane>, store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_loader(lane, Arc::new(report::load), store, window, cx)
    }

    pub fn with_loader(
        lane: Rc<Lane>,
        load: Load,
        store: Store,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let settings = store.load();
        let open = Self::opener(cx);
        let period = if settings.range {
            Period::week(0)
        } else if settings.yearly {
            Period::Year(None)
        } else if settings.monthly {
            Period::Month(None)
        } else if settings.live {
            Period::Day(Some(time::today()))
        } else {
            Period::Day(None)
        };
        let range = match Period::week(0) {
            Period::Range(start, end) => (start, end),
            _ => (time::today(), time::today()),
        };
        let chats = lane.beside("chats");
        let finder = search::Finder::new(&lane, window, cx);
        let day = daily::Day::new(&lane, &settings, window, cx);
        let live = settings.live && period.is_day();
        // 還沒有自己收合過時，視窗較窄就先收起來。
        let width = f32::from(window.viewport_size().width);
        let collapsed = settings.collapsed.unwrap_or(width <= 1024.0);
        let mut this = Self {
            lane,
            load,
            wanted: Query {
                agent: settings.agent.clone(),
                period,
                device: DeviceScope::All,
            },
            store,
            settings,
            page: None,
            error: None,
            query: None,
            quiet: false,
            asked: false,
            month: None,
            year: None,
            range,
            drawer: false,
            collapsed,
            stacked: None,
            trend: cx.new(|cx| Trend::new(trend::Kind::Days, open.clone(), cx)),
            months: cx.new(|cx| Trend::new(trend::Kind::Months, open, cx)),
            days: monthly::Sort::default(),
            day,
            live: live::Live::default(),
            follow: follow::Follow::default(),
            models: models::Drill::default(),
            popup: None,
            chat: None,
            chats,
            finder,
            grounds: Default::default(),
            collecting: false,
            writing: false,
            cloud_doing: None,
            sheet: None,
            toasts: Vec::new(),
            toast_count: 0,
            scroll: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            table_scroll: Default::default(),
            boxes: Default::default(),
            focus,
            title_bar: false,
            _events: [
                i18n::observe(cx, |this, cx| {
                    // 圖表留著上一個語言的「未計價」。
                    this.rebuild_day_chart(cx);
                    this.relabel_chat();
                    this.finder.relabel();
                    if let Some(sheet) = &this.sheet {
                        sheet.relabel();
                    }
                    cx.notify();
                }),
                // 剛按過的按鈕消失或停用時，快捷鍵仍要有反應。
                // 對話開著時留在對話裡，否則 Esc 與捲動都會失效。
                cx.on_focus_lost(window, |this, window, cx| {
                    let chat = this.chat.as_ref().map(|chat| chat.focus());
                    let finder = this.finder.open.then(|| this.finder.input_focus(cx));
                    let sheet = this.sheet.as_ref().map(sheet::Sheet::focus);
                    let next = finder.or(chat).or(sheet);
                    let next = next.unwrap_or(this.focus.clone());
                    next.focus(window, cx);
                }),
            ],
        };
        this.start_following(cx);
        this.fetch(cx);
        if live {
            this.start_live(cx);
        }
        this
    }

    /// 視窗沒有系統標題列時，在上方留一條可以拖曳的區域。
    pub fn with_title_bar(mut self) -> Self {
        self.title_bar = true;
        self
    }

    /// 點月報圖表的某一天開啟那天的日報，點年報的某一個月開啟那個月。
    fn opener(cx: &mut Context<Self>) -> OnPick {
        let panel = cx.entity().downgrade();
        Rc::new(move |ix, _, cx| {
            panel
                .update(cx, |panel, cx| {
                    let report = panel.page.as_ref().and_then(Page::overview);
                    let part = report.as_ref().and_then(|report| report.parts.get(ix));
                    if let Some(period) = part.map(|part| part.period.to_string()) {
                        panel.open_part(&period, cx);
                    }
                })
                .ok();
        })
    }

    /// 從月報、年報或模型明細點進某一天或某一個月。
    fn open_part(&mut self, period: &str, cx: &mut Context<Self>) {
        let period = match time::date(period) {
            Some(day) => Period::Day(Some(day)),
            None if report::is_month(period) => Period::Month(Some(period.into())),
            // 記錄檔的日期不正確時，沒有可以開啟的報表。
            None => return,
        };
        self.scroll.set_offset(Default::default());
        self.show_period(period, cx);
    }

    /// 開啟網址指定的報表；沒有寫明的部分保持目前的樣子。
    pub fn open_link(&mut self, link: &Link, cx: &mut Context<Self>) {
        let now = match self.wanted.period {
            Period::Day(_) => Tab::Day,
            Period::Month(_) => Tab::Month,
            Period::Year(_) => Tab::Year,
            Period::Range(..) => Tab::Range,
        };
        let tab = link.tab.unwrap_or(now);
        let period = if tab == now && link.date.is_none() && link.range.is_none() {
            self.wanted.period.clone()
        } else {
            link.period(tab)
        };
        let query = Query {
            agent: link.agent.clone().unwrap_or(self.wanted.agent.clone()),
            device: link.device.clone().unwrap_or(self.wanted.device.clone()),
            period,
        };
        // 網址指定了某一天，就不再固定看今天。
        self.stop_live(cx);
        if let Some(trend) = link.trend {
            self.save(|settings| settings.trend = trend);
            self.rebuild_day_chart(cx);
        }
        if link.tab.is_some() || link.date.is_some() || link.folder.is_some() {
            self.day.ask_folder(link.folder.clone().unwrap_or_default());
            self.day.forget_search();
        }
        self.popup = None;
        self.scroll.set_offset(Default::default());
        self.show(query, cx);
    }

    /// 目前這份報表的網址。
    pub fn link(&self) -> Link {
        let query = &self.wanted;
        let is_day = query.period.is_day();
        let moving = (self.page.as_ref()).is_none_or(|page| {
            page.query.period != query.period || page.query.agent != query.agent
        });
        Link {
            agent: Some(query.agent.clone()),
            tab: Some(match query.period {
                Period::Day(_) => Tab::Day,
                Period::Month(_) => Tab::Month,
                Period::Year(_) => Tab::Year,
                Period::Range(..) => Tab::Range,
            }),
            date: query.period.text().filter(|_| !query.period.is_range()),
            range: match query.period {
                Period::Range(start, end) => Some((start, end)),
                _ => None,
            },
            device: Some(query.device.clone()),
            folder: self.day.wanted_folder(moving).filter(|_| is_day),
            trend: is_day.then_some(self.settings.trend),
        }
    }

    fn copy_link(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.link().url()));
        self.notify(Kind::Done, t(k::PANEL_LINK_COPIED, cx), cx);
    }

    /// 複製報表上選取的文字。
    fn copy_text(&mut self, window: &Window, cx: &mut Context<Self>) {
        // 搜尋蓋在報表上面，看不到的選取不要複製。
        if self.finder.open {
            return cx.propagate();
        }
        let row = |table: &'static str, ix| match table {
            sessions::ROWS => self.session_text(ix, window, cx),
            _ => self.drilled_text(ix, cx),
        };
        let text = self.grounds.iter().find_map(|ground| ground.text(row));
        match text {
            Some(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            None => cx.propagate(),
        }
    }

    /// 開啟剪貼簿裡的報表網址。
    fn paste_link(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        match text.as_deref().and_then(Link::parse) {
            Some(link) => self.open_link(&link, cx),
            None => self.notify(Kind::Info, t(k::PANEL_LINK_INVALID, cx), cx),
        }
    }

    /// 堆疊圖中被隱藏的 Agent。
    pub fn hidden_agents(&self, cx: &App) -> Vec<SharedString> {
        let chart = self.stacked.as_ref();
        chart.map_or(Vec::new(), |chart| chart.read(cx).hidden_agents())
    }

    pub fn is_loading(&self) -> bool {
        self.query.is_some()
    }

    /// 右側的對話還在讀取。
    pub fn is_chat_loading(&self) -> bool {
        self.chat.as_ref().is_some_and(chat::Chat::is_loading)
    }

    /// 要不要讓使用者知道正在讀取。
    fn is_busy(&self) -> bool {
        self.is_loading() && !self.follow.quietly
    }

    fn is_dimmed(&self) -> bool {
        self.is_loading() && !self.quiet && self.page.is_some()
    }

    fn show(&mut self, wanted: Query, cx: &mut Context<Self>) {
        self.wanted = wanted;
        self.fetch(cx);
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        // 讀取執行緒一次只做一件事，先停掉舊的查詢才不用排在它後面。
        self.query = None;
        self.follow.quietly = false;
        self.follow.reading = None;
        self.quiet = (self.page.as_ref()).is_some_and(|page| page.query == self.wanted);
        let (load, wanted) = (self.load.clone(), self.wanted.clone());
        let pending = self.lane.read(move |conn| {
            // 自動刷新與手動重新整理也要用看板最新下載的價格。
            feed::reload();
            load(conn, &wanted)
        });
        self.query = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |this, cx| this.receive(result, cx)).ok();
        }));
        cx.notify();
    }

    fn receive(&mut self, result: Result<Page, String>, cx: &mut Context<Self>) {
        self.query = None;
        let quietly = self.followed(result.is_ok(), cx);
        match result {
            Ok(page) => {
                let same = (self.page.as_ref()).is_some_and(|old| old.query == page.query);
                // 同一份報表重新讀取時，選到的文字真的改變才會取消選取。
                if !same {
                    self.grounds.iter().for_each(Ground::clear);
                }
                let same_day = (self.page.as_ref()).is_some_and(|old| {
                    old.query.period == page.query.period && old.query.agent == page.query.agent
                });
                self.wanted = page.query.clone();
                self.error = None;
                let gone = match &page.query.device {
                    DeviceScope::All => false,
                    DeviceScope::Local => page.devices.is_empty(),
                    DeviceScope::Remote(id) => !page.devices.iter().any(|device| device.id == *id),
                };
                let period = page.query.period.clone();
                // 讀到了才記住，否則下次會開在讀不到的地方。
                let settings = Settings {
                    agent: page.query.agent.clone(),
                    monthly: matches!(period, Period::Month(_)),
                    yearly: period.is_year(),
                    range: period.is_range(),
                    ..self.settings.clone()
                };
                if self.settings != settings {
                    self.save(|old| *old = settings);
                }
                let kind = self
                    .page
                    .as_ref()
                    .map(|page| discriminant(&page.query.period));
                if kind.is_some_and(|kind| kind != discriminant(&period)) {
                    // 工作目錄只有日報才有。
                    self.close_choices(popup::Which::Folder);
                    // 月報與年報共用一個表格，換報表時回到預設的排序。
                    self.days = monthly::Sort::default();
                }
                match &period {
                    Period::Day(_) => {}
                    Period::Month(month) => self.month = month.clone(),
                    Period::Year(year) => self.year = year.clone(),
                    Period::Range(start, end) => self.range = (*start, *end),
                }
                let old = self.page.replace(page);
                let hovered = (old.as_ref().and_then(Page::day))
                    .and_then(|report| self.day.hovered_session(report));
                if !gone && std::mem::take(&mut self.asked) {
                    let done = match period {
                        Period::Day(_) => k::RELOAD_SUCCESS,
                        Period::Month(_) => k::MONTHLY_RELOAD_SUCCESS,
                        Period::Year(_) => k::YEARLY_RELOAD_SUCCESS,
                        Period::Range(..) => k::RANGE_RELOAD_SUCCESS,
                    };
                    self.notify(Kind::Done, t(done, cx), cx);
                }
                self.day.hold.set(quietly && same_day);
                self.day_loaded(same_day, hovered, cx);
                if !gone {
                    self.day.drop_asked();
                }
                self.rebuild_charts(same, cx);
                self.refresh_sessions(same, cx);
                if gone {
                    // 那台電腦的資料已經移除，選單也不見了，只能由程式換回全部。畫面上的列
                    // 要先換成這一份的，否則重畫時會用舊的列去找新的會話。
                    self.close_choices(popup::Which::Device);
                    self.show(
                        Query {
                            device: DeviceScope::All,
                            ..self.wanted.clone()
                        },
                        cx,
                    );
                }
            }
            Err(error) => {
                // 錯誤可能夾帶好幾行的查詢內容；換行會讓文字排版出錯。
                let error = ui::one_line(reason(&error, i18n::lang(cx)));
                self.live.finished(false);
                self.asked = false;
                self.day.drop_asked();
                match &self.page {
                    // 退回還看得到的那一份，標題才不會配上別的月份的內容。
                    // 自動更新失敗時不打擾使用者，下次再試。
                    Some(page) if quietly => self.wanted = page.query.clone(),
                    Some(page) => {
                        let text = format!("{}: {error}", t(self.failure(), cx));
                        let query = page.query.clone();
                        if discriminant(&query.period) != discriminant(&self.wanted.period) {
                            // 退回另一種報表，開著的月份或年份選單就不能再選。
                            self.close_choices(popup::Which::Period);
                        }
                        self.wanted = query;
                        self.notify(Kind::Error, text, cx);
                    }
                    None => self.error = Some(error.into()),
                }
            }
        }
        cx.notify();
    }

    /// 欄位已經不在時關閉它的清單；焦點由 `on_focus_lost` 交還給頁面。
    fn close_choices(&mut self, kind: popup::Which) {
        self.popup.take_if(|popup| popup.kind == kind);
    }

    /// 讀取失敗時的說法。
    fn failure(&self) -> i18n::Key {
        match self.wanted.period {
            Period::Day(_) => k::LOAD_FAILED,
            Period::Month(_) => k::MONTHLY_LOAD_FAILED,
            Period::Year(_) => k::YEARLY_LOAD_FAILED,
            Period::Range(..) => k::RANGE_LOAD_FAILED,
        }
    }

    /// 改了區間的日期。不正確時留著欄位的內容，讓使用者接著改另一個。
    pub fn set_range(&mut self, start: NaiveDate, end: NaiveDate, cx: &mut Context<Self>) {
        self.range = (start, end);
        match Period::range(start, end) {
            Some(range) => self.show_period(range, cx),
            None => self.notify(Kind::Error, t(k::RANGE_INVALID, cx), cx),
        }
    }

    fn step(&mut self, by: i32, cx: &mut Context<Self>) {
        // 自動刷新時固定看今天。
        if let Some(period) = self.wanted.period.shift(by).filter(|_| !self.live.is_on()) {
            self.show_period(period, cx);
        }
    }

    fn show_period(&mut self, period: Period, cx: &mut Context<Self>) {
        if !period.is_day() {
            self.stop_live(cx);
        }
        self.show(
            Query {
                period,
                ..self.wanted.clone()
            },
            cx,
        );
    }

    fn show_agent(&mut self, agent: &str, cx: &mut Context<Self>) {
        if self.wanted.agent == agent {
            return;
        }
        self.show(
            Query {
                agent: agent.to_string(),
                ..self.wanted.clone()
            },
            cx,
        );
    }

    fn save(&mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.store.save(&self.settings);
    }

    fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        if is_narrow(window) {
            self.drawer = !self.drawer;
        } else {
            self.collapsed = !self.collapsed;
            let collapsed = Some(self.collapsed);
            self.save(|settings| settings.collapsed = collapsed);
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.asked = true;
        self.fetch(cx);
    }

    /// 用鍵盤捲動整頁。輸入文字或展開清單時，按鍵屬於它們。
    fn scroll_page(&self, to: impl Fn(f32, f32) -> f32, window: &Window, cx: &mut Context<Self>) {
        let search = self.day.search.read(cx).presentation();
        let typing = search.focus_handle().is_focused(window);
        let covered =
            self.popup.is_some() || self.chat.is_some() || self.sheet.is_some() || self.finder.open;
        if covered || typing {
            cx.propagate();
            return;
        }
        let page = f32::from(self.scroll.bounds().size.height) - header::height(window);
        let mut offset = self.scroll.offset();
        let most = f32::from(self.scroll.max_offset().y);
        offset.y = px(-to(-f32::from(offset.y), page * 0.9).clamp(0.0, most));
        self.scroll.set_offset(offset);
        cx.notify();
    }

    /// 空白鍵在按鈕上是按下它，沒有選到任何元件時才捲動。
    fn scroll_by_space(&self, by: f32, window: &Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window) {
            self.scroll_page(|at, page| at + page * by, window, cx);
        } else {
            cx.propagate();
        }
    }

    /// Esc 依序關閉清單與蓋在內容上的側欄。
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup.is_some() {
            self.close(window, cx);
        } else if self.drawer {
            self.drawer = false;
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.save(|settings| settings.dark = !settings.dark);
        let mode = if self.settings.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        theme::apply(mode, cx);
        cx.refresh_windows();
    }

    fn set_language(&mut self, language: Option<Lang>, cx: &mut Context<Self>) {
        self.save(|settings| settings.language = language.map(|lang| lang.tag().into()));
        i18n::set_language(language, cx);
    }

    fn set_metric(&mut self, metric: Metric, cx: &mut Context<Self>) {
        if self.settings.metric() != metric {
            self.save(|settings| settings.by_tokens = metric == Metric::Tokens);
            self.rebuild_stacked(false, cx);
            cx.notify();
        }
    }

    fn rebuild_charts(&mut self, same: bool, cx: &mut Context<Self>) {
        self.rebuild_stacked(same, cx);
        let report = self.page.as_ref().and_then(Page::overview);
        let Some(report) = report else { return };
        let parts = &report.parts;
        let data = trend::Data {
            labels: monthly::labels(&report),
            series: [
                parts.iter().map(|part| part.tokens).collect(),
                parts.iter().map(|part| part.cache).collect(),
                parts.iter().map(|part| part.sessions as u64).collect(),
            ],
            costs: Vec::new(),
        };
        let trend = if report.yearly {
            &self.months
        } else {
            &self.trend
        };
        trend.update(cx, |trend, cx| trend.show(data, cx));
    }

    /// `same` 代表仍是同一份報表，圖表從目前的樣子移動過去。
    fn rebuild_stacked(&mut self, same: bool, cx: &mut Context<Self>) {
        let metric = self.settings.metric();
        let page = self.page.as_ref().filter(|page| is_all(&page.query.agent));
        let report = page.and_then(Page::overview);
        let data = report.map(|report| {
            let agents = report.agents.keys().map(|id| Agent {
                id: id.clone().into(),
                name: agents::name(id).into(),
                color: agents::color(id),
                values: report
                    .parts
                    .iter()
                    .map(|part| match (part.agents.get(id), metric) {
                        (None, _) => 0.0,
                        (Some(usage), Metric::Cost) => usage.cost_usd,
                        (Some(usage), Metric::Tokens) => usage.total_tokens as f64,
                    })
                    .collect(),
            });
            (monthly::labels(&report), agents.collect::<Vec<_>>())
        });
        if let (true, Some(chart), Some(_)) = (same, &self.stacked, &data) {
            let (labels, agents) = data.unwrap_or_default();
            chart.update(cx, |chart, cx| chart.show(labels, agents, cx));
            return;
        }
        let open = Self::opener(cx);
        self.stacked = data
            .map(|(labels, agents)| cx.new(|cx| Stacked::new(labels, agents, metric, open, cx)));
    }

    fn notify(&mut self, kind: Kind, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast_count += 1;
        let id = self.toast_count;
        self.toasts.push(Toast {
            id,
            kind,
            text: text.into(),
            leaving: false,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let wait = |ms| Duration::from_millis(ms);
            cx.background_executor().timer(wait(3000)).await;
            this.update(cx, |this, cx| {
                if let Some(toast) = this.toasts.iter_mut().find(|toast| toast.id == id) {
                    toast.leaving = true;
                }
                cx.notify();
            })
            .ok();
            cx.background_executor().timer(wait(300)).await;
            this.update(cx, |this, cx| {
                this.toasts.retain(|toast| toast.id != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 上方拖曳區的高度，全螢幕時沒有紅黃綠按鈕。
    fn strip(&self, window: &Window) -> f32 {
        if self.title_bar && !window.is_fullscreen() {
            TITLE_BAR
        } else {
            0.0
        }
    }

    /// 主區內容可用的寬度，用來分配表格欄寬。
    fn room(&self, sidebar: f32, window: &Window) -> f32 {
        f32::from(window.viewport_size().width) - sidebar - GUTTER - margin(window) * 2.0
    }

    fn content(&self, sidebar: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(page) = &self.page else {
            return match self.error.clone() {
                Some(error) => self.failed(error, window, cx),
                None => div(),
            };
        };
        let room = self.room(sidebar, window);
        match &page.body {
            Some(Body::Day(report)) => self.daily(page, report, room, window, cx),
            Some(Body::Month(_) | Body::Year(_)) => match page.overview() {
                Some(report) => self.overview(page, &report, room, window, cx),
                None => div(),
            },
            None => self.no_data(page, window, cx),
        }
    }

    fn toast_list(&self, window: &mut Window, cx: &mut App) -> Div {
        let colors = palette(cx);
        let ease = |ms| {
            let curve = gpui_kit::base::animation::cubic_bezier(0.4, 0.0, 0.2, 1.0);
            Transition::new(Duration::from_millis(ms)).ease(curve)
        };
        let toasts = self.toasts.iter().map(|toast| {
            let born = window.use_keyed_state(("toast-born", toast.id), cx, |_, _| false);
            let is_born = *born.read(cx);
            if !is_born {
                // 第一格先畫在起點，下一格才開始移動。
                born.update(cx, |born, cx| {
                    *born = true;
                    cx.notify();
                });
            }
            let goal = if is_born && !toast.leaving { 1.0 } else { 0.0 };
            let shown = transition(
                ElementId::from(("toast", toast.id)),
                goal,
                ease(300),
                window,
                cx,
            );
            let shift = (1.0 - shown) * if toast.leaving { -20.0 } else { 20.0 };
            let (tag, color) = match toast.kind {
                Kind::Info => ("INFO", colors.accent),
                Kind::Done => ("OK", colors.green),
                Kind::Error => ("ERR", colors.red),
            };
            ui::row()
                .id(("toast-box", toast.id))
                .test_support()
                .role(gpui_kit::Role::Alert)
                .aria_label(toast.text.clone())
                .relative()
                .top(px(shift))
                .opacity(shown)
                .h(px(46.0))
                .max_w(px(640.0))
                .px(px(20.0))
                .gap(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface_1)
                .shadow(colors.floating())
                .child(
                    ui::row()
                        .h(px(20.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(colors.surface_2)
                        .child(mono(tag, 10.88, ui::BOLD, color).spacing(0.44)),
                )
                .child(label(toast.text.clone(), 13.0, ui::MEDIUM, color).cut())
        });
        ui::column()
            .absolute()
            .right(px(24.0))
            .bottom(px(24.0))
            .items_end()
            .gap(px(10.0))
            .children(toasts)
    }

    fn loading_chip(&self, sidebar: f32, window: &Window, cx: &App) -> Div {
        let colors = palette(cx);
        let top = (f32::from(window.viewport_size().height) * 0.22).clamp(96.0, 220.0);
        div()
            .absolute()
            .top(px(top))
            .left(px(sidebar))
            .right(px(GUTTER))
            .flex()
            .justify_center()
            .child(
                ui::row()
                    .h(px(41.0))
                    .px(px(18.0))
                    .gap(px(10.0))
                    .rounded(px(20.5))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface_1)
                    .shadow(colors.floating())
                    .child(
                        div()
                            .relative()
                            .size(px(16.0))
                            .rounded_full()
                            .border_2()
                            .border_color(colors.border)
                            .child(
                                spin(icon("spinner", 16.0, colors.accent), 900)
                                    .absolute()
                                    .top(px(-2.0))
                                    .left(px(-2.0)),
                            ),
                    )
                    .child(label(
                        t(k::LOADING_DATA, cx),
                        13.6,
                        ui::REGULAR,
                        colors.secondary,
                    )),
            )
    }
}

/// 蓋在報表上面的對話框。滑鼠與快捷鍵都不可以動到後面的報表。
fn modal(sheet: Stateful<Div>) -> Stateful<Div> {
    sheet
        .occlude()
        .on_action(|_: &Older, _, _| {})
        .on_action(|_: &Newer, _, _| {})
        .on_action(|_: &Reload, _, _| {})
        .on_action(|_: &ToggleSidebar, _, _| {})
}

/// 等速旋轉。由視窗在每一格畫面前更新，不會重新排版。
fn spin(icon: gpui_kit::Svg, ms: u64) -> gpui_kit::Svg {
    use gpui_kit::{TimedTransformation, Transformation};
    icon.with_timed_transformation(TimedTransformation::rotation(
        Duration::from_millis(ms),
        Transformation::default(),
    ))
}

/// 底色上每 24px 一條直線，加上由上往下淡出的青色。
fn backdrop(cx: &App) -> impl IntoElement + use<> {
    let colors = palette(cx);
    canvas(
        |_, _, _| {},
        move |area, _, window, _| {
            window.paint_quad(fill(area, colors.app));
            let width: f32 = area.size.width.into();
            for ix in 0..(width / 24.0).ceil() as usize {
                let line = gpui_kit::Bounds {
                    origin: area.origin + point(px(ix as f32 * 24.0), px(0.0)),
                    size: size(px(1.0), area.size.height),
                };
                window.paint_quad(fill(line, colors.stripe));
            }
            let glow = gpui_kit::Bounds {
                origin: area.origin,
                size: size(
                    area.size.width,
                    px(colors.glow_height).min(area.size.height),
                ),
            };
            let shade = linear_gradient(
                180.0,
                linear_color_stop(colors.glow, 0.0),
                linear_color_stop(colors.glow.alpha(0.0), 1.0),
            );
            window.paint_quad(fill(glow, shade));
        },
    )
    .absolute()
    .inset_0()
}

fn scrollbar(
    id: &'static str,
    handle: &(impl ScrollbarHandle + Clone),
    vertical: bool,
    cx: &App,
) -> Scrollbar {
    let colors = palette(cx);
    let bar = if vertical {
        Scrollbar::vertical(handle)
    } else {
        Scrollbar::horizontal(handle)
    };
    bar.id(id).mode(ScrollbarMode::Always).styles(|styles| {
        let track = |track: ScrollbarTrackStyle| track.width(px(GUTTER));
        let thumb = |color| {
            move |thumb: ScrollbarThumbStyle| {
                let thumb = thumb.bg(color).width(px(GUTTER));
                thumb
                    .inset(px(0.0))
                    .radius(px(GUTTER / 2.0))
                    .min_length(px(18.0))
            }
        };
        styles
            .track(track)
            .track_hover(track)
            .track_active(track)
            .thumb(thumb(colors.scrollbar))
            .thumb_hover(thumb(colors.accent))
            .thumb_active(thumb(colors.accent))
    })
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.day.prepare(window, cx);
        let colors = palette(cx);
        let narrow = is_narrow(window);
        self.drawer &= narrow;
        // 側欄收起來就看不到選取，也收不到取消它的點擊。
        if !self.drawer && (self.collapsed || narrow) {
            self.grounds[1].clear();
        }
        let goal = if self.collapsed || narrow {
            0.0
        } else {
            SIDEBAR
        };
        let slide = || Transition::new(Duration::from_millis(300)).ease(quart);
        let sidebar = transition("sidebar-width", goal, slide(), window, cx);
        let goal = if self.drawer { 1.0 } else { 0.0 };
        let drawer = transition("drawer", goal, slide(), window, cx);
        let fade = Transition::new(Duration::from_millis(150));
        // 完成時立即恢復，只有變淡需要轉場。
        let dim = if self.is_dimmed() {
            transition("dim", 0.45, fade, window, cx)
        } else {
            transition("dim", 1.0, Transition::new(Duration::ZERO), window, cx)
        };
        let head = header::height(window);
        let strip = self.strip(window) > 0.0;
        let margin = margin(window);

        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .id("content")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scroll)
                    .child(
                        ui::stops(div(), ui::Stop::Content)
                            .pt(px(head + 14.0))
                            .pb(px(32.0))
                            .pl(px(margin))
                            .pr(px(margin + GUTTER))
                            .opacity(dim)
                            .child(self.grounds[0].enter(&self.scroll, head))
                            .child(ui::enter(ui::Area::Page(self.scroll.clone(), head)))
                            .child(self.content(sidebar, window, cx))
                            .child(ui::leave())
                            .child(select::leave()),
                    ),
            )
            .child(self.header(head, window, cx))
            .child(scrollbar("content-bar", &self.scroll, true, cx));
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .when(!narrow, |body| {
                body.child(self.sidebar(sidebar, window, cx))
            })
            .child(main)
            .child(self.sidebar_toggle(narrow, window, cx))
            .when(drawer > 0.0, |body| {
                body.children(self.drawer(drawer, window, cx))
            })
            // 第一次載入還沒有舊內容，也要說明正在做什麼。
            .when(self.is_loading() && !self.quiet, |body| {
                body.child(self.loading_chip(sidebar, window, cx))
            })
            .children(self.popups(window, cx))
            .children(self.chat_drawer(window, cx))
            .children(self.search_dialog(window, cx))
            .children(self.sheet_layer(window, cx))
            // 通知要在抽屜上面才看得到。
            .child(deferred(self.toast_list(window, cx)).with_priority(6));

        ui::column()
            .id("panel")
            .relative()
            .size_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Older, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Newer, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Reload, _, cx| this.reload(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)),
            )
            .on_action(cx.listener(|this, _: &popup::Close, window, cx| this.dismiss(window, cx)))
            .on_action(cx.listener(|this, _: &CopyLink, _, cx| this.copy_link(cx)))
            .on_action(cx.listener(|this, _: &OpenLink, _, cx| this.paste_link(cx)))
            .on_action(cx.listener(|this, _: &CopyText, window, cx| this.copy_text(window, cx)))
            .on_action(cx.listener(|this, _: &LineUp, window, cx| {
                this.scroll_page(|at, _| at - 40.0, window, cx)
            }))
            .on_action(cx.listener(|this, _: &LineDown, window, cx| {
                this.scroll_page(|at, _| at + 40.0, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PageUp, window, cx| {
                this.scroll_page(|at, page| at - page, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PageDown, window, cx| {
                this.scroll_page(|at, page| at + page, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &Top, window, cx| this.scroll_page(|_, _| 0.0, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Bottom, window, cx| {
                this.scroll_page(|_, _| f32::MAX, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SpaceDown, window, cx| {
                    this.scroll_by_space(1.0, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SpaceUp, window, cx| this.scroll_by_space(-1.0, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Search, window, cx| this.open_search(window, cx)))
            .text_color(colors.text)
            .child(ui::note_input())
            .child(select::watch(&self.grounds))
            .child(backdrop(cx))
            .when(strip, |panel| {
                let side = (sidebar - 1.0).max(0.0);
                let edge = if sidebar > 0.0 { 1.0 } else { 0.0 };
                panel.child(
                    div()
                        .id("title-bar")
                        .relative()
                        .h(px(TITLE_BAR))
                        .w_full()
                        .flex_none()
                        .flex()
                        .window_control_area(WindowControlArea::Drag)
                        .child(div().w(px(side)).h_full().bg(colors.sidebar))
                        .child(div().w(px(edge)).h_full().bg(colors.border))
                        .child(div().flex_1().h_full().bg(colors.header)),
                )
            })
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i18n::Lang;

    #[test]
    fn errors_keep_only_the_reason_in_other_languages() {
        let error = "讀取電腦清單失敗: file is not a database";
        assert_eq!(reason(error, Lang::En), "file is not a database");
        assert_eq!(reason(error, Lang::ZhTw), error);
        assert_eq!(reason("disk I/O error: 5", Lang::En), "disk I/O error: 5");
    }
}
