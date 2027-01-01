//! 全域搜尋：在這台電腦的所有對話裡找文字，選一個結果就開啟那則訊息。
//!
//! 關閉後保留文字、條件與結果，再開啟時可以接著看。

use super::{GUTTER, Panel, chat, popup::Which, scrollbar};
use crate::{
    agents,
    calc::{chat::Facts, format, sessions, time},
    i18n::{self, Key, Lang, k, m, t},
    lane::Lane,
    text::{
        flow::{self, Inline, Look, Style},
        markdown::visible,
        page::Page,
        view::{Ink, View},
    },
    theme::{color, mix, palette},
    ui::{self, Hot, Label, icon, label, mono},
};
use chrono::NaiveDate;
use gpui_kit::{
    AnyElement, App, AppContext as _, BoxShadow, Context, Div, Entity, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, Window, actions,
    base::FocusTrapElement as _,
    component::input::{Escape, Input, InputEvent, InputState},
    deferred, div, list, point,
    prelude::FluentBuilder as _,
    px,
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};
use token_usage_insights::{
    session_details::SessionRef,
    session_search::{self, GlobalSearchHit, GlobalSearchParams},
};

actions!(search, [Close, Previous, Next, Walk, WalkBack]);

pub const CONTEXT: &str = "Finder";
/// 最多輸入幾個字，和後端的限制相同。
const LONGEST: usize = 256;
const EACH: usize = 40;
/// 停止輸入多久才開始找。
const PAUSE: Duration = Duration::from_millis(250);
/// 左右的內距。
const SIDE: f32 = 18.0;
/// 卡片第一行的高度，以及上下內距與框線。
const TOP: f32 = 22.125;
const FRAME: f32 = 26.0;
/// 第一張卡片之前、卡片之間、最後一張之後的距離。
const BEFORE: f32 = 12.0;
const BETWEEN: f32 = 10.0;
const AFTER: f32 = 18.0;
/// 「載入更多」上方的距離與按鈕的高度。
const MORE: (f32, f32) = (14.0, 46.0);

const SNIPPET: Style = Style {
    size: 13.44,
    height: 20.832,
    keep: false,
    code: flow::CODE,
};

/// 搜尋範圍：後端的代號、選項與結果標籤的名稱。
const SCOPES: [(&str, Key, Key); 4] = [
    (
        "user_prompt",
        k::GLOBAL_SEARCH_SCOPE_USER_PROMPT,
        k::SEARCH_KIND_USER_PROMPT,
    ),
    (
        "agent_reply",
        k::GLOBAL_SEARCH_SCOPE_AGENT_REPLY,
        k::SEARCH_KIND_AGENT_REPLY,
    ),
    (
        "tool_request",
        k::GLOBAL_SEARCH_SCOPE_TOOL_REQUEST,
        k::SEARCH_KIND_TOOL_REQUEST,
    ),
    (
        "tool_response",
        k::GLOBAL_SEARCH_SCOPE_TOOL_RESPONSE,
        k::SEARCH_KIND_TOOL_RESPONSE,
    ),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum When {
    All,
    Week,
    Month,
    Custom,
}

impl When {
    pub const ALL: [Self; 4] = [Self::All, Self::Week, Self::Month, Self::Custom];

    pub fn name(self) -> Key {
        match self {
            Self::All => k::GLOBAL_SEARCH_DATE_ALL,
            Self::Week => k::GLOBAL_SEARCH_DATE_7D,
            Self::Month => k::GLOBAL_SEARCH_DATE_30D,
            Self::Custom => k::GLOBAL_SEARCH_DATE_CUSTOM,
        }
    }
}

/// 要找什麼、在哪裡找。
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    words: String,
    scopes: [bool; 4],
    agent: String,
    when: When,
    days: [Option<NaiveDate>; 2],
}

impl Wanted {
    fn params(&self, offset: usize) -> GlobalSearchParams {
        let today = time::today();
        let days = match self.when {
            When::All => [None, None],
            When::Week => [time::shift(today, -6), Some(today)],
            When::Month => [time::shift(today, -29), Some(today)],
            When::Custom => self.days,
        };
        let [from, to] = days.map(|day| day.map(|day| day.to_string()));
        let scopes = SCOPES.iter().zip(self.scopes);
        GlobalSearchParams {
            assistant: self.agent.clone(),
            query: self.words.clone(),
            scopes: scopes
                .filter(|(_, on)| *on)
                .map(|(scope, _)| scope.0.to_string())
                .collect(),
            date_from: from,
            date_to: to,
            limit: EACH,
            offset,
        }
    }
}

struct Hit {
    raw: GlobalSearchHit,
    kind: usize,
    name: SharedString,
    folder: Option<SharedString>,
    snippet: Inline,
}

#[derive(Hash, PartialEq, Eq)]
struct HitKey<'a> {
    session: &'a str,
    source: (&'a str, &'a str, Option<&'a str>),
    parent: Option<&'a str>,
    kind: &'a str,
    index: Option<usize>,
    excerpt: Option<(u32, &'a str, &'a str)>,
}

fn next_available(hits: &[Hit], current: Option<usize>, by: isize) -> Option<usize> {
    let mut ix = current.map_or(if by > 0 { -1 } else { 0 }, |i| i as isize);
    for _ in hits {
        ix = (ix + by).rem_euclid(hits.len() as isize);
        if hits[ix as usize].raw.item_index.is_some() {
            return Some(ix as usize);
        }
    }
    None
}

impl Hit {
    fn new(raw: GlobalSearchHit, home: &str) -> Self {
        let kind = SCOPES.iter().position(|scope| scope.0 == raw.content_kind);
        let named = raw.session_name.as_deref().map(str::trim);
        let name = named.filter(|name| !name.is_empty());
        let name = name.unwrap_or(&raw.session_id);
        let folder = raw.cwd.as_deref().filter(|cwd| !cwd.trim().is_empty());
        let found = Look {
            found: true,
            ..Look::default()
        };
        let mut snippet = Inline::default();
        for (text, look) in [
            (&raw.snippet_before, Look::default()),
            (&raw.snippet_match, found),
            (&raw.snippet_after, Look::default()),
        ] {
            let text = visible(text).replace(['\n', '\t'], " ");
            snippet.push(&text, look);
        }
        Self {
            kind: kind.unwrap_or(0),
            name: ui::one_line(name).into(),
            folder: folder.map(|cwd| ui::one_line(&sessions::short(cwd, home)).into()),
            snippet,
            raw,
        }
    }

    /// 這是哪一則訊息。載入更多的期間有新的對話時，前面的結果會再出現一次。
    fn key(&self) -> HitKey<'_> {
        let raw = &self.raw;
        HitKey {
            session: &raw.session_id,
            source: (
                &raw.assistant_type,
                &raw.source_kind,
                raw.source_dir_key.as_deref(),
            ),
            parent: raw.parent_session_id.as_deref(),
            kind: &raw.content_kind,
            index: raw.item_index,
            // 缺段沒有可跳轉的事件位置，不能把同一會話的所有摘要當成同一筆。
            excerpt: raw.item_index.is_none().then_some((
                raw.turn_no,
                &raw.timestamp,
                &raw.snippet,
            )),
        }
    }

    fn badge(&self, cx: &App) -> String {
        let kind = t(SCOPES[self.kind].2, cx);
        match &self.raw.tool_name {
            Some(tool) => format!("{kind} · {}", ui::one_line(tool)),
            None => kind.into(),
        }
    }

    /// 最後一行：工作目錄與第幾輪。
    fn details(&self, cx: &App) -> Vec<Label> {
        let small = |text: SharedString| mono(text, 11.52, ui::REGULAR, palette(cx).muted);
        let turn = (self.raw.turn_no > 0).then(|| {
            let turn = format::number(self.raw.turn_no.into());
            m::global_search_turn_label(i18n::lang(cx), turn).into()
        });
        let unavailable = self
            .raw
            .item_index
            .is_none()
            .then(|| t(k::GLOBAL_SEARCH_UNAVAILABLE, cx).into());
        let parts = unavailable
            .into_iter()
            .chain(self.folder.clone())
            .chain(turn);
        parts.map(|text| small(text).natural()).collect()
    }
}

struct Found {
    hits: Vec<Hit>,
    /// 後端回傳的筆數，下一批從這裡接著找。
    count: usize,
    total: usize,
    more: bool,
    progress: Option<(u64, u64)>,
}

#[derive(Clone, PartialEq)]
enum Note {
    Hint,
    AtLeastOne,
    Searching,
    Found,
    Failed(SharedString),
}

pub(super) struct Finder {
    pub open: bool,
    input: Entity<InputState>,
    scopes: [bool; 4],
    pub agent: String,
    pub when: When,
    /// 自訂區間的開始與結束，沒有選就不限制。
    pub days: [Option<NaiveDate>; 2],
    /// 目前的結果是用什麼條件找到的。
    shown: Option<Wanted>,
    hits: Vec<Hit>,
    /// 已經向後端拿了幾筆。
    count: usize,
    total: usize,
    more: bool,
    /// 用鍵盤選到的結果。
    active: Option<usize>,
    note: Note,
    /// 看板還在建索引時，處理了幾個對話與總數。
    progress: Option<(u64, u64)>,
    list: ListState,
    /// 排好的節錄，寬度改變時才重排。
    pages: RefCell<HashMap<usize, (f32, Rc<Page>)>>,
    focus: FocusHandle,
    /// 關閉後把焦點還給原本的元件。
    before: Option<FocusHandle>,
    /// 在外面按下、也在外面放開才關閉。
    outside: bool,
    wait: Option<Task<()>>,
    /// 換掉它就會停止舊的搜尋。
    reading: Option<Task<()>>,
    lane: Lane,
    _typed: Subscription,
}

impl Finder {
    pub fn new(lane: &Lane, window: &mut Window, cx: &mut Context<Panel>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).clean_on_escape());
        let typed = cx.subscribe_in(
            &input,
            window,
            |this: &mut Panel, input, event, window, cx| match event {
                // 輸入法還在組字時先不搜尋。
                InputEvent::Change if !input.read(cx).is_composing() => {
                    let text = input.read(cx).value();
                    if let Some((end, _)) = text.char_indices().nth(LONGEST) {
                        let short = text[..end].to_string();
                        input.update(cx, |input, cx| input.set_value(short, window, cx));
                    }
                    this.search_soon(cx);
                }
                InputEvent::PressEnter { .. } => this.enter_search(window, cx),
                _ => {}
            },
        );
        Self {
            open: false,
            input,
            scopes: [true, false, false, false],
            agent: agents::ALL.into(),
            when: When::All,
            days: [None, None],
            shown: None,
            hits: Vec::new(),
            count: 0,
            total: 0,
            more: false,
            active: None,
            note: Note::Hint,
            progress: None,
            list: ListState::new(0, ListAlignment::Top, px(300.0)).measure_all(),
            pages: RefCell::default(),
            focus: cx.focus_handle(),
            before: None,
            outside: false,
            wait: None,
            reading: None,
            lane: lane.beside("finder"),
            _typed: typed,
        }
    }

    pub fn is_searching(&self) -> bool {
        self.wait.is_some() || self.reading.is_some()
    }

    /// 介面語言改變後，中文字型也不同。
    pub fn relabel(&self) {
        self.pages.borrow_mut().clear();
        self.list.remeasure();
    }

    pub fn input_focus(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).presentation().focus_handle().clone()
    }

    fn words(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    fn wanted(&self, cx: &App) -> Wanted {
        Wanted {
            words: self.words(cx),
            scopes: self.scopes,
            agent: self.agent.clone(),
            when: self.when,
            days: self.days,
        }
    }

    /// 換上新的結果，或接在原本的後面。
    fn receive(&mut self, found: Found, wanted: Wanted, more: bool) {
        let old = self.rows();
        self.total = found.total;
        self.more = found.more;
        self.progress = found.progress;
        self.note = Note::Found;
        self.shown = Some(wanted);
        if more {
            self.count += found.count;
            let known: HashSet<_> = self.hits.iter().map(Hit::key).collect();
            let mut hits = found.hits;
            hits.retain(|hit| !known.contains(&hit.key()));
            // 最後一張卡片下方的距離也改變了。
            let from = self.hits.len().saturating_sub(1).min(old);
            self.hits.extend(hits);
            self.list.splice(from..old, self.rows() - from);
        } else {
            self.count = found.count;
            self.hits = found.hits;
            self.active = None;
            self.pages.borrow_mut().clear();
            self.list.reset(self.rows());
        }
        if self.active.is_none() {
            self.active = next_available(&self.hits, None, 1);
        }
    }

    /// 清單有幾列，包含「載入更多」。
    fn rows(&self) -> usize {
        self.hits.len() + usize::from(self.more)
    }

    fn page(&self, ix: usize, room: f32, window: &Window, cx: &App) -> Rc<Page> {
        if let Some((width, page)) = self.pages.borrow().get(&ix)
            && *width == room
        {
            return page.clone();
        }
        let page = Page::plain(&self.hits[ix].snippet, SNIPPET, room, window, cx);
        let page = Rc::new(page);
        self.pages.borrow_mut().insert(ix, (room, page.clone()));
        page
    }

    /// 每一列的高度，包含和下一列的距離。
    fn row_height(&self, ix: usize, room: f32, window: &Window, cx: &App) -> f32 {
        let above = if ix == 0 { BEFORE } else { 0.0 };
        if ix == self.hits.len() {
            return MORE.1 + AFTER;
        }
        let tall = |label: &Label| label.tall(cx);
        let details = self.hits[ix].details(cx);
        let details = details.iter().map(tall).reduce(f32::max);
        let details = details.map_or(0.0, |tall| 8.0 + tall);
        let snippet = self.page(ix, room - 30.0, window, cx).height;
        above + FRAME + TOP + 8.0 + snippet + details + self.gap(ix)
    }

    /// 這張卡片下方的距離。
    fn gap(&self, ix: usize) -> f32 {
        if ix + 1 < self.hits.len() {
            BETWEEN
        } else if self.more {
            MORE.0
        } else {
            AFTER
        }
    }

    /// 結果區想要多高。超過 `most` 就不用再算。
    fn height(&self, room: f32, most: f32, window: &Window, cx: &App) -> f32 {
        let mut height = 0.0;
        for ix in 0..self.rows() {
            height += self.row_height(ix, room, window, cx);
            if height > most {
                break;
            }
        }
        height
    }
}

impl Panel {
    pub fn is_searching(&self) -> bool {
        self.finder.is_searching()
    }

    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.close_chat(window, cx);
        self.close_sheet(window, cx);
        if !self.finder.open {
            self.finder.before = window.focused(cx);
            self.finder.open = true;
        }
        // 每次開啟都從目前看的 Agent 開始找。
        self.finder.agent = self.wanted.agent.clone();
        self.finder.input.clone().update(cx, |input, cx| {
            input.set_placeholder(t(k::GLOBAL_SEARCH_PLACEHOLDER, cx), window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        // 上次還沒找完就關閉，或換了 Agent，原本的結果就不對了。
        if self.finder.shown.as_ref() != Some(&self.finder.wanted(cx)) {
            self.search_again(cx);
        }
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finder.open {
            return;
        }
        self.finder.open = false;
        self.finder.wait = None;
        self.finder.reading = None;
        let before = self.finder.before.take();
        before.unwrap_or(self.focus.clone()).focus(window, cx);
        cx.notify();
    }

    fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.finder.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| this.search(false, cx)).ok();
        }));
    }

    /// 條件改變後，有輸入文字才重新找。
    pub(super) fn search_again(&mut self, cx: &mut Context<Self>) {
        if !self.finder.words(cx).is_empty() {
            self.search(false, cx);
        }
        cx.notify();
    }

    /// `more` 代表接著上一批往下找，條件和上一批相同。
    fn search(&mut self, more: bool, cx: &mut Context<Self>) {
        let home = self.home_dir();
        let finder = &mut self.finder;
        finder.reading = None;
        if !more {
            finder.wait = None;
        }
        let wanted = match &finder.shown {
            Some(shown) if more => shown.clone(),
            _ => finder.wanted(cx),
        };
        cx.notify();
        if wanted.words.is_empty() {
            finder.shown = None;
            finder.hits.clear();
            (finder.count, finder.total, finder.more) = (0, 0, false);
            finder.active = None;
            finder.note = Note::Hint;
            finder.progress = None;
            finder.list.reset(0);
            return;
        }
        if !more {
            finder.note = Note::Searching;
        }
        let params = wanted.params(if more { finder.count } else { 0 });
        let pending = finder.lane.read(move |conn| {
            let found = session_search::search_global_content(conn, &params)?;
            Ok(Found {
                count: found.results.len(),
                total: found.total_matches,
                more: found.has_more,
                progress: session_search::index_progress(conn),
                hits: (found.results.into_iter())
                    .map(|hit| Hit::new(hit, &home))
                    .collect(),
            })
        });
        finder.reading = Some(cx.spawn(async move |this, cx| {
            let found = pending.await;
            this.update(cx, |this, cx| {
                this.finder.reading = None;
                match found {
                    Ok(found) => this.finder.receive(found, wanted, more),
                    Err(error) => {
                        let error = super::reason(&error, i18n::lang(cx));
                        this.finder.note = Note::Failed(ui::one_line(error).into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn enter_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.finder.shown.as_ref() == Some(&self.finder.wanted(cx));
        match self.finder.active.filter(|_| current) {
            Some(ix) => self.open_hit(ix, window, cx),
            None => self.search(false, cx),
        }
    }

    fn open_hit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let finder = &self.finder;
        let (Some(hit), Some(shown)) = (finder.hits.get(ix), &finder.shown) else {
            return;
        };
        let raw = &hit.raw;
        let Some(event) = raw.item_index else { return };
        let target = chat::Target {
            session: SessionRef {
                assistant: raw.assistant_type.clone(),
                session_id: raw.session_id.clone(),
                source_kind: Some(raw.source_kind.clone()),
                source_dir_key: raw.source_dir_key.clone(),
                parent_session_id: Some(raw.parent_session_id.clone().unwrap_or_default()),
            },
            name: raw.session_name.clone().unwrap_or_default(),
            facts: Facts {
                cwd: raw.cwd.clone(),
                ..Facts::default()
            },
            cost: None,
            // 只有這台電腦的對話有內容可以找。
            device: None,
            event: Some((event, shown.words.clone())),
        };
        self.close_search(window, cx);
        self.open_chat(target, window, cx);
    }

    fn walk_hits(&mut self, by: isize, cx: &mut Context<Self>) {
        let finder = &mut self.finder;
        let Some(next) = next_available(&finder.hits, finder.active, by) else {
            return;
        };
        finder.active = Some(next);
        finder.list.scroll_to_reveal_item(next);
        cx.notify();
    }

    /// 清單只畫看得到的結果，走到最後一站時 Tab 會繞回去。所以先捲到底，讓「載入更多」出現再走。
    fn walk_finder(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = move |window: &mut Window, cx: &mut App| {
            if back {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
        };
        let finder = &self.finder;
        let (trap, input) = (finder.focus.clone(), finder.input.read(cx));
        let input = input.presentation().focus_handle().clone();
        let hidden = finder.more && !ui::is_at_end(&finder.list);
        let before = window.focused(cx);
        let first = input.is_focused(window);
        step(window, cx);
        // 走出對話框時繞回來。
        let mut around = false;
        for _ in 0..200 {
            if trap.contains_focused(window, cx) {
                break;
            }
            around = true;
            step(window, cx);
        }
        let around = around
            || if back {
                first
            } else {
                input.is_focused(window)
            };
        let Some(before) = before.filter(|_| hidden && around) else {
            return;
        };
        before.focus(window, cx);
        finder.list.scroll_to_end();
        cx.notify();
        window.on_next_frame(move |window, _| {
            window.refresh();
            window.on_next_frame(step);
        });
    }

    fn toggle_scope(&mut self, ix: usize, cx: &mut Context<Self>) {
        let mut scopes = self.finder.scopes;
        scopes[ix] = !scopes[ix];
        if scopes.contains(&true) {
            self.finder.scopes = scopes;
            if self.finder.note == Note::AtLeastOne {
                self.finder.note = self.finder.settled();
            }
            self.search_again(cx);
        } else {
            self.finder.note = Note::AtLeastOne;
            cx.notify();
        }
    }

    pub(super) fn set_search_day(
        &mut self,
        ix: usize,
        day: Option<NaiveDate>,
        cx: &mut Context<Self>,
    ) {
        self.finder.days[ix] = day;
        self.search_again(cx);
    }

    pub(super) fn search_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let finder = &self.finder;
        if !finder.open {
            return None;
        }
        let colors = palette(cx);
        let screen = window.viewport_size().map(f32::from);
        let width = (screen.width - 24.0).min(780.0);
        let most = (screen.height * 0.84).min(780.0);
        let room = width - 2.0 - SIDE * 2.0;
        let (head, above) = self.search_head(room, window, cx);
        let (status, below) = self.search_status(room, window, cx);
        // 只有結果區會縮小與捲動。
        let space = (most - 2.0 - above - below).max(160.0);
        let content = finder.height(room, space, window, cx);
        let scrolls = content > space;
        let card = if scrolls { room - GUTTER } else { room };
        let panel = cx.entity();
        let rows = list(finder.list.clone(), move |ix, window, cx| {
            panel.update(cx, |panel, cx| panel.search_row(ix, card, window, cx))
        });
        let body = div()
            .id("finder-hits")
            .test_support()
            .role(Role::ListBox)
            .aria_label(t(k::GLOBAL_SEARCH_TITLE, cx))
            .relative()
            .flex_none()
            .w_full()
            .h(px(content.clamp(160.0, space)))
            .child(ui::enter(ui::Area::List(finder.list.clone())))
            .child(rows.size_full())
            .child(ui::leave())
            .when(scrolls, |body| {
                // 右下角是圓的，捲軸不可以超出去。
                let bar = scrollbar("finder-bar", &finder.list, true, cx);
                let place = div().absolute().top_0().right_0().bottom(px(8.0));
                body.child(place.w_full().child(bar))
            });
        let sheet = super::modal(ui::column().id("finder"))
            .test_support()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.finder.outside = false),
            )
            .w(px(width))
            .rounded(px(18.0))
            .border_1()
            .border_color(colors.border_strong)
            .bg(colors.drawer)
            .shadow(vec![BoxShadow {
                color: colors.is(color(0x020810, 0.32), color(0x0f172a, 0.12)),
                offset: point(px(0.0), px(18.0)),
                blur_radius: px(if colors.dark { 18.0 } else { 17.0 }),
                spread_radius: px(0.0),
                inset: false,
            }])
            .key_context(CONTEXT)
            .role(Role::Dialog)
            .aria_label(t(k::GLOBAL_SEARCH_TITLE, cx))
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close_search(window, cx)))
            // 搜尋框沒有文字可以清除時，Esc 會傳到這裡。
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_search(window, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.walk_hits(-1, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.walk_hits(1, cx)))
            .on_action(
                cx.listener(|this, _: &Walk, window, cx| this.walk_finder(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &WalkBack, window, cx| this.walk_finder(true, window, cx)),
            )
            .child(head)
            .child(status)
            .child(body)
            .focus_trap("finder", &finder.focus);
        let shade = div()
            .id("finder-shade")
            .test_support()
            .absolute()
            .inset_0()
            .occlude()
            .bg(color(0x02060c, 0.7))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.finder.outside = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if std::mem::take(&mut this.finder.outside) {
                        this.close_search(window, cx);
                    }
                }),
            );
        let layer = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(shade)
            .child(sheet);
        Some(deferred(layer).with_priority(4).into_any_element())
    }

    /// 輸入框與搜尋條件，以及它們的高度。
    fn search_head(&self, room: f32, window: &mut Window, cx: &mut Context<Self>) -> (Div, f32) {
        let finder = &self.finder;
        let colors = palette(cx);
        let caption = |key, cx: &App| label(t(key, cx), 12.16, ui::SEMIBOLD, colors.muted);

        let first = caption(k::GLOBAL_SEARCH_SCOPE_LABEL, cx);
        let mut widths = vec![first.width(window, cx)];
        let mut scopes = vec![first.into_any_element()];
        for ix in 0..SCOPES.len() {
            let (chip, width) = self.search_scope(ix, window, cx);
            scopes.push(chip);
            widths.push(width);
        }
        let scope_lines = lines(&widths, room);

        let agent = if finder.agent == agents::ALL {
            t(k::ALL_AGENTS_LABEL, cx).into()
        } else {
            agents::name(&finder.agent).into()
        };
        let mut widths = Vec::new();
        let mut filters = Vec::new();
        for (kind, name, shown) in [
            (Which::Agent, k::GLOBAL_SEARCH_ASSISTANT_LABEL, agent),
            (
                Which::When,
                k::GLOBAL_SEARCH_DATE_LABEL,
                t(finder.when.name(), cx).into(),
            ),
        ] {
            let caption = caption(name, cx);
            let (field, width) = self.search_select(kind, name, shown, window, cx);
            widths.push(caption.width(window, cx) + 6.0 + width);
            let pair = ui::row().flex_none().gap(px(6.0));
            filters.push(pair.child(caption).child(field).into_any_element());
        }
        if finder.when == When::Custom {
            let wave = label("~", 16.0, ui::REGULAR, colors.text);
            widths.push(DATE * 2.0 + 12.0 + wave.width(window, cx));
            filters.push(
                ui::row()
                    .flex_none()
                    .gap(px(6.0))
                    .child(self.search_date(0, window, cx))
                    .child(wave)
                    .child(self.search_date(1, window, cx))
                    .into_any_element(),
            );
        }
        let filter_lines = lines(&widths, room);

        let tall = |count: usize, each: f32| count as f32 * (each + 8.0) - 8.0;
        let height = 16.0 + 50.0 + 12.0 + tall(scope_lines, 29.0) + 10.0;
        let height = height + tall(filter_lines, 40.0) + 14.0 + 1.0;
        let wrap = |line: f32, parts: Vec<AnyElement>| {
            // 換行後每一行的高度相同。
            let parts = parts
                .into_iter()
                .map(move |part| ui::row().flex_none().h(px(line)).child(part));
            ui::row().flex_wrap().gap(px(8.0)).children(parts)
        };
        let head = ui::column()
            .flex_none()
            .h(px(height))
            .px(px(SIDE))
            .pt(px(16.0))
            .rounded_t(px(17.0))
            .border_b_1()
            .border_color(colors.border)
            .bg(colors.surface_1)
            .child(self.search_field(window, cx))
            .child(wrap(29.0, scopes).mt(px(12.0)))
            .child(wrap(40.0, filters).mt(px(10.0)));
        (head, height)
    }

    fn search_field(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let input = &self.finder.input;
        let typing = self.finder.input_focus(cx).is_focused(window);
        let empty = input.read(cx).value().is_empty();
        let clear = Hot::new("finder-clear", 0, window, cx);
        let close = Hot::new("finder-close", 0, window, cx);
        let lit = typing || clear.focused || close.focused;
        let field = Input::new(input)
            .id("finder-input")
            .aria_label(t(k::GLOBAL_SEARCH_PLACEHOLDER, cx))
            .appearance(false)
            .focus_bordered(false)
            .px(px(0.0))
            .py(px(0.0))
            .h(px(24.0))
            .text_size(px(15.36))
            .line_height(px(20.0))
            .text_color(colors.text);
        let clear = clear
            .bind(div())
            .role(Role::Button)
            .aria_label(t(k::GLOBAL_SEARCH_CLEAR, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                this.finder.input.clone().update(cx, |input, cx| {
                    input.clean(window, cx);
                    input.focus(window, cx);
                });
                this.search(false, cx);
            }))
            .relative()
            .size(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .bg(colors.surface_hover.opacity(clear.t))
            .child(icon("close", 17.6, mix(colors.muted, colors.text, clear.t)))
            .children(clear.ring(8.0, cx));
        let red = mix(colors.secondary, colors.red, close.t);
        let close = close
            .bind(div())
            .role(Role::Button)
            .aria_label(t(k::CLOSE, cx))
            .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx)))
            .relative()
            .size(px(32.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .child(icon("close", 16.8, red))
            .children(close.ring(8.0, cx));
        let escape = ui::row()
            .flex_none()
            .h(px(20.0))
            .px(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_1)
            .child(mono("ESC", 10.88, ui::SEMIBOLD, colors.muted).natural());
        ui::row()
            .relative()
            .flex_none()
            .h(px(50.0))
            .px(px(12.0))
            .gap(px(10.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(if lit { colors.accent } else { colors.border })
            .bg(colors.app)
            .when(lit, |field| {
                field.child(
                    div()
                        .absolute()
                        .inset(px(-3.0))
                        .rounded(px(14.0))
                        .border_2()
                        .border_color(colors.accent.alpha(0.18)),
                )
            })
            .child(icon("search", 17.28, colors.accent))
            .child(div().flex_1().min_w_0().child(field))
            .when(!empty, |field| field.child(clear))
            .child(escape)
            .child(close)
    }

    /// 一個搜尋範圍與它的寬度。
    fn search_scope(
        &self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, f32) {
        let colors = palette(cx);
        let on = self.finder.scopes[ix];
        let name = t(SCOPES[ix].1, cx);
        let hot = Hot::new(("finder-scope", ix), 0, window, cx);
        let (edge, ground, ink) = if on {
            let accent = colors.accent;
            (accent.alpha(0.55), accent.alpha(0.12), colors.text)
        } else {
            (colors.border, colors.select, colors.secondary)
        };
        let text = label(name, 12.48, ui::MEDIUM, ink);
        let width = text.width(window, cx) + 14.0 + 6.0 + 22.0;
        let chip = hot
            .bind(ui::row())
            .role(Role::CheckBox)
            .aria_label(name)
            .aria_toggled(on.into())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_scope(ix, cx)))
            .h(px(29.0))
            .px(px(10.0))
            .gap(px(6.0))
            .rounded_full()
            .border_1()
            .border_color(edge)
            .bg(ground)
            .child(
                div()
                    .relative()
                    .child(ui::check(on, 14.0, cx))
                    .children(hot.ring(2.0, cx)),
            )
            .child(text);
        (chip.into_any_element(), width)
    }

    /// 下拉欄位與它的寬度。寬度由最長的選項決定，換選項時不會移動。
    fn search_select(
        &self,
        kind: Which,
        name: Key,
        shown: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, f32) {
        let colors = palette(cx);
        let text = |text| label(text, 12.48, ui::MEDIUM, colors.text);
        let choices = self.choices(kind, cx).into_iter();
        let widths = choices.map(|(name, _)| text(name).width(window, cx));
        let width = widths.fold(0.0, f32::max).ceil() + 41.0;
        let hot = Hot::new(("finder-select", kind as usize), 180, window, cx);
        let edge = if hot.focused {
            colors.accent
        } else {
            mix(colors.border, colors.border_strong, hot.t)
        };
        let field = hot
            .bind(ui::row())
            .role(Role::ComboBox)
            .aria_label(format!("{}{shown}", t(name, cx)))
            .on_click(cx.listener(move |this, _, window, cx| this.open(kind, window, cx)))
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(40.0))
            .pl(px(10.0))
            .pr(px(11.0))
            .justify_between()
            .rounded(px(8.0))
            .border_1()
            .border_color(edge)
            .bg(mix(colors.select, colors.select_hover, hot.t))
            .child(text(shown))
            .child(icon("select-chevron", 12.0, colors.text))
            .child(ui::remember(self.boxes[kind as usize].clone()))
            .children(hot.outer_ring(8.0, cx));
        (field.into_any_element(), width)
    }

    /// 自訂區間的日期；選了日期後，右側的圖示變成清除。
    fn search_date(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let (kind, name) = if ix == 0 {
            (Which::From, k::GLOBAL_SEARCH_DATE_FROM)
        } else {
            (Which::To, k::GLOBAL_SEARCH_DATE_TO)
        };
        let day = self.finder.days[ix];
        let shown: SharedString = match day {
            Some(day) => day.format("%Y/%m/%d").to_string().into(),
            None => t(k::PANEL_DATE_EMPTY, cx).into(),
        };
        let hot = Hot::new(("finder-date", ix), 180, window, cx);
        let clear = Hot::new(("finder-date-clear", ix), 0, window, cx);
        let edge = if hot.focused {
            colors.accent
        } else {
            mix(colors.border, colors.border_strong, hot.t)
        };
        let field = hot
            .bind(ui::row())
            .role(Role::ComboBox)
            .aria_label(format!("{}: {shown}", t(name, cx)))
            .on_click(cx.listener(move |this, _, window, cx| this.open(kind, window, cx)))
            .relative()
            .w(px(DATE))
            .h(px(32.0))
            .pl(px(12.0))
            .pr(px(12.0))
            .justify_between()
            .rounded(px(8.0))
            .border_1()
            .border_color(edge)
            .bg(mix(colors.select, colors.select_hover, hot.t))
            .child(label(shown, 12.48, ui::MEDIUM, colors.text).spacing(0.3))
            .when(day.is_none(), |field| {
                let tint = colors.text.alpha(0.7 + 0.3 * hot.t);
                field.child(icon("calendar", 11.0, tint))
            })
            .child(ui::remember(self.boxes[kind as usize].clone()))
            .children(hot.outer_ring(8.0, cx));
        let clear = clear
            .bind(div())
            .role(Role::Button)
            .aria_label(format!(
                "{}: {}",
                t(name, cx),
                t(k::GLOBAL_SEARCH_CLEAR, cx)
            ))
            .on_click(cx.listener(move |this, _, _, cx| this.set_search_day(ix, None, cx)))
            .occlude()
            .absolute()
            .top(px(6.0))
            .right(px(6.0))
            .size(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .child(icon("close", 12.0, mix(colors.muted, colors.text, clear.t)))
            .children(clear.ring(5.0, cx));
        div()
            .relative()
            .child(field)
            .when(day.is_some(), |field| field.child(clear))
    }

    /// 找到幾筆，以及索引建立的進度。
    fn search_status(&self, room: f32, window: &mut Window, cx: &mut Context<Self>) -> (Div, f32) {
        let finder = &self.finder;
        let colors = palette(cx);
        let language = i18n::lang(cx);
        let text: SharedString = match &finder.note {
            Note::Hint => t(k::GLOBAL_SEARCH_HINT_EMPTY, cx).into(),
            Note::AtLeastOne => t(k::GLOBAL_SEARCH_SCOPE_MIN_ONE, cx).into(),
            Note::Searching => t(k::GLOBAL_SEARCH_SEARCHING, cx).into(),
            Note::Found if finder.total == 0 => t(k::GLOBAL_SEARCH_NO_RESULTS, cx).into(),
            Note::Found => m::global_search_results_count(language, finder.total as u64).into(),
            Note::Failed(error) => m::global_search_error(language, error).into(),
        };
        let small = |text, tint| label(text, 12.48, ui::REGULAR, tint);
        let progress = finder.progress.map(|(indexed, total)| {
            let (indexed, total) = (format::number(indexed), format::number(total));
            let text = m::global_search_indexing_progress(language, indexed, total);
            let hot = Hot::new("finder-retry", 0, window, cx);
            let retry = hot
                .bind(ui::row())
                .role(Role::Button)
                .aria_label(t(k::GLOBAL_SEARCH_RETRY, cx))
                .on_click(cx.listener(|this, _, _, cx| this.search(false, cx)))
                .relative()
                .flex_none()
                .h(px(23.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(colors.gold.alpha(0.45))
                .bg(colors.gold.alpha(0.12 * hot.t))
                .child(label(
                    t(k::GLOBAL_SEARCH_RETRY, cx),
                    11.84,
                    ui::SEMIBOLD,
                    colors.gold,
                ))
                .children(hot.outer_ring(6.0, cx));
            ui::row()
                .flex_none()
                .gap(px(8.0))
                .child(small(SharedString::from(text), colors.gold))
                .child(retry)
        });
        let height = if progress.is_some() { 42.0 } else { 36.0 };
        let status = ui::row()
            .flex_none()
            .h(px(height))
            .px(px(SIDE))
            .gap(px(8.0))
            .justify_between()
            .border_b_1()
            .border_color(colors.border)
            .bg(colors.surface_2)
            .child(
                div()
                    .id("finder-status")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .flex()
                    .min_w_0()
                    .max_w(px(room))
                    .child(small(text, colors.muted).cut()),
            )
            .children(progress);
        (status, height)
    }

    fn search_row(
        &self,
        ix: usize,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let finder = &self.finder;
        // 清單重新計算之前，舊的列數可能比較多。
        if ix >= finder.rows() {
            return div().into_any_element();
        }
        let height = finder.row_height(ix, room, window, cx);
        let row = div().w_full().h(px(height)).pl(px(SIDE));
        if ix == finder.hits.len() {
            let more = self.search_more(window, cx);
            return row
                .child(div().w(px(room)).flex().justify_center().child(more))
                .into_any_element();
        }
        row.when(ix == 0, |row| row.pt(px(BEFORE)))
            .pb(px(finder.gap(ix)))
            .child(self.search_card(ix, room, window, cx))
            .into_any_element()
    }

    fn search_card(
        &self,
        ix: usize,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let finder = &self.finder;
        let colors = palette(cx);
        let hit = &finder.hits[ix];
        let raw = &hit.raw;
        let language = i18n::lang(cx);
        let hot = Hot::new(("finder-hit", ix), 140, window, cx);
        let active = finder.active == Some(ix);
        let lit = if raw.item_index.is_none() {
            0.0
        } else if active {
            1.0
        } else {
            hot.t
        };
        let (ground, edge, ink) = badge_colors(hit.kind, cx);
        let badge = hit.badge(cx);
        let when = moment(&raw.timestamp, &raw.date, language);
        let agent = agents::short_name(&raw.assistant_type);
        let mut spoken = format!("{agent}, {badge}, {}, {when}, {}", hit.name, raw.snippet);
        if raw.item_index.is_none() {
            spoken.push_str(", ");
            spoken.push_str(t(k::GLOBAL_SEARCH_UNAVAILABLE, cx));
        }
        let top = ui::row()
            .h(px(TOP))
            .gap(px(8.0))
            .child(
                ui::row()
                    .flex_none()
                    .gap(px(6.0))
                    .child(ui::logo(&raw.assistant_type, 16, cx))
                    .child(label(agent, 12.16, ui::SEMIBOLD, colors.secondary)),
            )
            .child(
                ui::row()
                    .flex_none()
                    .max_w(px(260.0))
                    .h(px(TOP))
                    .px(px(8.0))
                    .rounded_full()
                    .border_1()
                    .border_color(edge)
                    .bg(ground)
                    .child(label(badge, 11.52, ui::BOLD, ink).height(16.125).cut()),
            )
            .child(
                div()
                    .id(("finder-name", ix))
                    .tooltip(ui::hint(hit.name.clone()))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .child(label(hit.name.clone(), 13.44, ui::SEMIBOLD, colors.text).cut()),
            )
            .child(
                div()
                    .flex_none()
                    .child(mono(when, 11.84, ui::REGULAR, colors.muted).natural()),
            );
        let page = finder.page(ix, room - 30.0, window, cx);
        let ink = Ink::new(colors.secondary);
        let details = hit.details(cx);
        hot.watch(ui::column())
            .role(Role::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(active)
            .aria_position_in_set(ix + 1)
            .aria_size_of_set(finder.total)
            .when(raw.item_index.is_some(), |card| {
                card.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.open_hit(ix, window, cx)))
            })
            .w(px(room))
            .px(px(14.0))
            .py(px(12.0))
            .gap(px(8.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(mix(colors.border, colors.accent, lit))
            .bg(mix(colors.surface_1, colors.surface_2, lit))
            .child(top)
            .child(View::still(page, ink))
            .when(!details.is_empty(), |card| {
                let details = details.into_iter().map(|part| {
                    let part = part.cut();
                    div().flex().min_w_0().child(part)
                });
                let row = ui::row().gap(px(10.0)).children(details);
                card.child(row)
            })
    }

    fn search_more(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let hot = Hot::new("finder-more", 180, window, cx);
        let name = t(k::GLOBAL_SEARCH_LOAD_MORE, cx);
        hot.bind(ui::row())
            .role(Role::Button)
            .aria_label(name)
            .on_click(cx.listener(|this, _, _, cx| this.search(true, cx)))
            .relative()
            .top(px(-hot.lift()))
            .h(px(MORE.1))
            .px(px(28.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(mix(colors.border, colors.accent, hot.t))
            .bg(mix(colors.surface_1, colors.surface_hover, hot.t))
            .child(label(
                name,
                14.0,
                ui::SEMIBOLD,
                mix(colors.secondary, colors.accent, hot.t),
            ))
            .children(hot.outer_ring(8.0, cx))
    }
}

/// 日期欄的寬度。
const DATE: f32 = 132.5;

impl Finder {
    /// 沒有在搜尋時，狀態列該說什麼。
    fn settled(&self) -> Note {
        if self.shown.is_some() {
            Note::Found
        } else {
            Note::Hint
        }
    }
}

/// 記錄檔沒有寫時間時，至少有日期。
fn moment(timestamp: &str, date: &str, language: Lang) -> String {
    time::moment(timestamp, language).unwrap_or_else(|| ui::one_line(date))
}

/// 結果標籤的底色、框線與文字。
fn badge_colors(kind: usize, cx: &App) -> (Hsla, Hsla, Hsla) {
    let colors = palette(cx);
    let tint = [colors.accent, colors.green, colors.gold, colors.purple][kind];
    if kind == 3 {
        let ink = colors.is(color(0xc084fc, 1.0), colors.purple);
        return (tint.alpha(0.16), tint.alpha(0.36), ink);
    }
    (tint.alpha(0.14), tint.alpha(0.32), tint)
}

/// 間隔 8、寬 `room` 時會排成幾行。
fn lines(widths: &[f32], room: f32) -> usize {
    let mut count = 1;
    let mut used = 0.0;
    for width in widths {
        // 加總會有極小的誤差。
        if used > 0.0 && used + 8.0 + width > room + 0.01 {
            count += 1;
            used = 0.0;
        }
        used += width + if used > 0.0 { 8.0 } else { 0.0 };
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(when: When) -> Wanted {
        Wanted {
            words: "token".into(),
            scopes: [true, false, true, false],
            agent: "codex".into(),
            when,
            days: [time::date("2026-12-01"), None],
        }
    }

    #[test]
    fn every_period_starts_on_the_right_day() {
        time::set_clock(|| "2026-12-24T15:40:00Z".parse().unwrap());
        let days = |when| {
            let params = wanted(when).params(40);
            assert_eq!(params.scopes, ["user_prompt", "tool_request"]);
            assert_eq!((params.limit, params.offset), (40, 40));
            [params.date_from, params.date_to].map(Option::unwrap_or_default)
        };
        assert_eq!(days(When::All), ["", ""]);
        assert_eq!(days(When::Week), ["2026-12-18", "2026-12-24"]);
        assert_eq!(days(When::Month), ["2026-11-25", "2026-12-24"]);
        assert_eq!(days(When::Custom), ["2026-12-01", ""]);
    }

    #[test]
    fn options_wrap_when_they_run_out_of_room() {
        assert_eq!(lines(&[100.0, 100.0], 208.0), 1);
        assert_eq!(lines(&[100.0, 100.0], 207.0), 2);
        assert_eq!(lines(&[300.0, 50.0], 200.0), 2);
        assert_eq!(lines(&[60.0, 60.0, 60.0, 60.0], 130.0), 2);
    }

    #[test]
    fn a_hit_shows_hidden_characters_and_a_short_folder() {
        let raw = GlobalSearchHit {
            session_id: "s1".into(),
            session_name: Some("  ".into()),
            assistant_type: "codex".into(),
            source_kind: "codex-cli".into(),
            source_dir_key: None,
            parent_session_id: None,
            cwd: Some("/Users/me/app".into()),
            date: "2026-12-23".into(),
            timestamp: String::new(),
            turn_no: 2,
            item_index: Some(5),
            content_kind: "tool_response".into(),
            tool_name: None,
            snippet: String::new(),
            snippet_before: "rm \u{202e}a ".into(),
            snippet_match: "Token".into(),
            snippet_after: " b".into(),
        };
        let hit = Hit::new(raw.clone(), "/Users/me");
        let mut missing = raw.clone();
        missing.item_index = None;
        let first = Hit::new(missing.clone(), "");
        missing.turn_no += 1;
        let second = Hit::new(missing, "");
        assert!(first.key() != second.key());
        let hits = [first, Hit::new(raw, ""), second];
        assert_eq!(next_available(&hits, None, 1), Some(1));
        assert_eq!(next_available(&hits, Some(1), -1), Some(1));
        assert_eq!(next_available(&hits[..1], None, 1), None);
        assert_eq!(next_available(&[], None, -1), None);
        assert_eq!((hit.kind, hit.name.as_ref()), (3, "s1"));
        assert_eq!(hit.folder.as_deref(), Some("~/app"));
        assert_eq!(hit.snippet.text, "rm ⟨U+202E⟩a Token b");
        assert!(hit.snippet.looks[1].1.found);
        assert_eq!(moment("", "2026-12-23", Lang::En), "2026-12-23");
    }
}
