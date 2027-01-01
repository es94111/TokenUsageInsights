//! 右側的對話內容：標題、搜尋與顯示選項、會話詳細資料，以及每一則訊息。
//!
//! 一段對話可能有數千則訊息，所以每一則是清單的一列，看得到時才排版。

use super::{GUTTER, Kind as Note, Panel, prices::Line, scrollbar, table::Cost};
use crate::{
    agents,
    calc::{
        chat::{self, Body, Content, Count, Entry, Facts, Kind, Known, Label as Name, Status},
        format, sessions, time,
    },
    i18n::{self, Key, k, m, t},
    text::{
        flow::{self, Inline, Style},
        page::{self, Page},
        view::{Ink, OpenLink, Selection, Shared, View},
    },
    theme::{color, mix, palette},
    ui::{self, Hot, Label, framed_logo, icon, label, mono},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, BoxShadow, ClipboardItem, Context, Div, Entity, FocusHandle,
    Hsla, InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState, MouseButton,
    ParentElement as _, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window, actions,
    base::FocusTrapElement as _,
    component::input::{Escape, Input, InputEvent, InputState},
    deferred, div, list, point,
    prelude::FluentBuilder as _,
    px,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    time::Duration,
};
use token_usage_insights::{
    handlers::{ModelSessionDetail, SessionSummary},
    session_details::{self, SessionDetails, SessionRef},
};

actions!(
    chat,
    [
        Close, Walk, WalkBack, Find, Copy, SelectAll, ScrollUp, ScrollDown, PageUp, PageDown, Top,
        Bottom
    ]
);

pub const CONTEXT: &str = "Chat";
/// 抽屜與內文最寬多少。
const WIDEST: f32 = 960.0;
const COLUMN: f32 = 736.0;
/// 使用者訊息最寬 62 個字，AI 訊息 74 個字；瀏覽器的 `ch` 是 `0` 的寬度。
const USER: f32 = 595.2;
const REPLY: f32 = 710.4;
/// 收合時最多顯示幾行。
const LINES: f32 = 6.0;
/// 展開的工具輸出最高多少，超過時在裡面捲動。
const OUTPUT: f32 = 352.0;

const SMALL: Style = Style {
    size: 12.8,
    height: 19.1875,
    keep: true,
    code: flow::CODE,
};

/// 記住的顯示選項。
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Shown {
    pub only_chat: bool,
    pub tools: bool,
    pub reasoning: bool,
    pub system: bool,
    pub usage: bool,
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            only_chat: true,
            tools: true,
            reasoning: true,
            system: true,
            usage: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    OnlyChat,
    Usage,
    Tools,
    Reasoning,
    System,
}

impl Choice {
    fn name(self) -> Key {
        match self {
            Self::OnlyChat => k::DRAWER_CHAT_ONLY,
            Self::Usage => k::DRAWER_TIME_TOKENS,
            Self::Tools => k::DRAWER_TOOLS,
            Self::Reasoning => k::DRAWER_REASONING_TEXT,
            Self::System => k::DRAWER_SYSTEM,
        }
    }

    fn of(self, shown: &mut Shown) -> &mut bool {
        match self {
            Self::OnlyChat => &mut shown.only_chat,
            Self::Usage => &mut shown.usage,
            Self::Tools => &mut shown.tools,
            Self::Reasoning => &mut shown.reasoning,
            Self::System => &mut shown.system,
        }
    }
}

/// 要開啟的對話，以及清單上已經知道的資料。
#[derive(Clone, Debug)]
pub struct Target {
    pub session: SessionRef,
    pub name: String,
    pub facts: Facts,
    /// 估算費用；從全域搜尋開啟時不知道。
    pub cost: Option<Rc<Cost>>,
    /// 其他電腦的對話只能在那台電腦上看。
    pub device: Option<String>,
    /// 開啟後要跳到哪一個事件，以及要標示的文字。
    pub event: Option<(usize, String)>,
}

fn some(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| ui::one_line(text))
}

impl Target {
    pub fn listed(session: &SessionSummary, device: Option<String>, cx: &App) -> Self {
        Self {
            session: SessionRef {
                assistant: session.assistant_type.clone(),
                session_id: session.session_id.clone(),
                source_kind: Some(session.source_kind.clone()),
                source_dir_key: session.source_dir_key.clone(),
                parent_session_id: Some(session.parent_session_id.clone().unwrap_or_default()),
            },
            name: session.session_name.clone(),
            facts: Facts {
                cwd: some(&session.cwd),
                model: some(&session.model),
                effort: session.reasoning_effort.as_deref().and_then(some),
                nickname: session.agent_nickname.as_deref().and_then(some),
                role: session.agent_role.as_deref().and_then(some),
                input: session.total_input_tokens,
                output: session.total_output_tokens,
                reasoning: session.total_reasoning_tokens,
                cache: session.total_cache_read_tokens,
                total: session.total_tokens,
                ..Facts::default()
            },
            cost: Some(Rc::new(Cost::new(
                session.cost_usd,
                session.estimated_cost_usd,
                session.unpriced_tokens,
                cx,
            ))),
            device,
            event: None,
        }
    }

    /// 模型明細的列只有這個模型的用量，抽屜要顯示整段對話的。
    pub fn drilled(session: &ModelSessionDetail, device: Option<String>, cx: &App) -> Self {
        let cost = Cost::new(
            session.session_cost_usd,
            session.session_estimated_cost_usd,
            session.session_unpriced_tokens,
            cx,
        );
        Self {
            session: SessionRef {
                assistant: session.assistant_type.clone(),
                session_id: session.session_id.clone(),
                source_kind: Some(session.source_kind.clone()),
                source_dir_key: session.source_dir_key.clone(),
                parent_session_id: Some(session.parent_session_id.clone().unwrap_or_default()),
            },
            name: session.session_name.clone(),
            facts: Facts {
                cwd: some(&session.cwd),
                model: some(&session.session_model),
                effort: session.reasoning_effort.as_deref().and_then(some),
                nickname: session.agent_nickname.as_deref().and_then(some),
                role: session.agent_role.as_deref().and_then(some),
                input: session.session_total_input_tokens,
                output: session.session_total_output_tokens,
                reasoning: session.session_total_reasoning_tokens,
                cache: session.session_total_cache_read_tokens,
                total: session.session_total_tokens,
                ..Facts::default()
            },
            cost: Some(Rc::new(cost)),
            device,
            event: None,
        }
    }
}

enum State {
    Loading,
    /// 讀取不到的原因，以及是不是錯誤。
    Failed(SharedString, bool),
    Ready(Rc<Vec<Entry>>),
}

/// 清單的一列：搜尋與詳細資料捲動時一起離開，所以也是列。
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Details,
    Note,
    Entry(usize),
}

/// 每一則訊息展開了什麼。
#[derive(Clone, Copy, Default, PartialEq)]
struct Opened {
    body: bool,
    /// 搜尋時另外記，清除搜尋後回到原本的樣子。
    found: bool,
    detail: bool,
}

/// 排好的文字，寬度或內容改變時才重排。
#[derive(Default)]
struct Pages {
    made: HashMap<(usize, Part), (f32, Rc<Page>)>,
    slid: HashMap<(usize, Part), Rc<RefCell<Vec<f32>>>>,
    scrolls: HashMap<(usize, Part), ScrollHandle>,
    /// 要捲動的框。
    narrow: HashSet<(usize, Part)>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Part {
    Body,
    Preview,
    Excerpt,
    Reasoning,
    Arguments,
    Output,
    Line,
}

impl Part {
    /// 選取時的先後。
    fn order(self) -> usize {
        match self {
            Self::Body | Self::Preview | Self::Excerpt | Self::Line | Self::Arguments => 0,
            Self::Output => 1,
            Self::Reasoning => 2,
        }
    }
}

pub(super) struct Chat {
    target: Target,
    home: String,
    facts: Facts,
    state: State,
    shown: Shown,
    search: Entity<InputState>,
    query: String,
    rows: Vec<Row>,
    list: ListState,
    opened: HashMap<usize, Opened>,
    details: bool,
    pages: RefCell<Pages>,
    selection: Shared,
    /// 上一格畫面捲到哪裡。
    dragged_at: Cell<Option<ListOffset>>,
    /// 內文可用的寬度。
    column: Cell<f32>,
    /// 剛複製的訊息，以及成不成功。
    copied: Option<(usize, Task<()>)>,
    /// 剛跳到某一則。前一則有多高要畫過才知道，下一次畫面再往上移，露出前文。
    lift: Cell<bool>,
    /// 從搜尋結果跳過來時，標示那一則幾秒。
    marked: Option<(usize, Task<()>)>,
    focus: FocusHandle,
    /// 訊息清單的範圍。
    inside: FocusHandle,
    title: FocusHandle,
    /// 關閉後把焦點還給原本的元件。
    before: Option<FocusHandle>,
    /// 在抽屜外按下、也在抽屜外放開才關閉。
    outside: bool,
    _query: Option<Task<()>>,
    _typed: Subscription,
}

impl Panel {
    pub(super) fn open_chat(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = match self.chat.take() {
            Some(chat) => chat.before,
            None => window.focused(cx),
        };
        self.popup = None;
        let search = cx.new(|cx| {
            let mut search = InputState::new(window, cx).clean_on_escape();
            search.set_placeholder(t(k::DRAWER_SEARCH, cx), window, cx);
            search
        });
        let typed = cx.subscribe(
            &search,
            |this: &mut Self, search, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && !search.read(cx).is_composing() {
                    let query = chat::normalize(&search.read(cx).value());
                    if let Some(chat) = &mut this.chat {
                        chat.query = query;
                        chat.selection.borrow_mut().clear();
                        chat.opened.values_mut().for_each(|open| open.found = false);
                        chat.arrange(true);
                        cx.notify();
                    }
                }
            },
        );
        let home = self.home_dir();
        let title = cx.focus_handle();
        title.focus(window, cx);
        let mut chat = Chat {
            facts: target.facts.clone(),
            home,
            state: State::Loading,
            shown: self.settings.chat,
            search,
            query: String::new(),
            rows: Vec::new(),
            // 上下多排一個畫面，用 Tab 才走得到還沒捲到的訊息。
            list: ListState::new(0, ListAlignment::Top, px(900.0)),
            opened: HashMap::new(),
            details: false,
            pages: RefCell::default(),
            selection: Rc::new(RefCell::new(Selection::default())),
            dragged_at: Cell::default(),
            column: Cell::default(),
            copied: None,
            lift: Cell::default(),
            marked: None,
            focus: cx.focus_handle(),
            inside: cx.focus_handle(),
            title,
            before,
            outside: false,
            _query: None,
            _typed: typed,
            target,
        };
        chat.facts.cwd = (chat.facts.cwd.take()).map(|path| sessions::short(&path, &chat.home));
        chat.arrange(true);
        if let Some(device) = &chat.target.device {
            let text = m::drawer_remote_device(i18n::lang(cx), device);
            chat.state = State::Failed(text.into(), false);
            chat.arrange(true);
        } else {
            let session = chat.target.session.clone();
            let pending = self.chats.read(move |conn| {
                let details = session_details::read_session(conn, &session);
                Ok(details.map(|details| {
                    let entries = chat::entries(&details);
                    (details, entries)
                }))
            });
            chat._query = Some(cx.spawn(async move |this, cx| {
                let result = pending.await;
                this.update(cx, |this, cx| this.chat_read(result, cx)).ok();
            }));
        }
        self.chat = Some(chat);
        cx.notify();
    }

    pub(super) fn home_dir(&self) -> String {
        let report = self.page.as_ref().and_then(|page| page.day());
        report.map_or_else(
            || {
                let home = std::env::home_dir().unwrap_or_default();
                home.to_string_lossy().into_owned()
            },
            |report| report.home_dir.clone(),
        )
    }

    #[allow(clippy::type_complexity)]
    fn chat_read(
        &mut self,
        result: Result<
            Result<(SessionDetails, Vec<Entry>), session_details::SessionDetailsError>,
            String,
        >,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else { return };
        chat._query = None;
        match result {
            Ok(Ok((details, entries))) => {
                chat.facts = chat.facts.with(&details, &chat.home);
                chat.state = State::Ready(Rc::new(entries));
                chat.arrange(true);
                self.jump_to_event(cx);
            }
            Ok(Err(error)) => {
                let (key, is_error) = match error.reason() {
                    Some("no_events_yet") => (Some(k::DRAWER_NO_EVENTS_YET), false),
                    Some("file_missing") if chat.target.session.assistant == "codex" => {
                        (Some(k::DRAWER_CODEX_FILE_MISSING), true)
                    }
                    Some("file_missing") => (Some(k::DRAWER_FILE_MISSING), true),
                    Some("content_unavailable") => (Some(k::DRAWER_CONTENT_UNAVAILABLE), true),
                    _ => (None, true),
                };
                let text = match key {
                    Some(key) => t(key, cx).to_string(),
                    None if error.message().is_empty() => t(k::DRAWER_LOAD_FAILED, cx).into(),
                    None => super::reason(error.message(), i18n::lang(cx)).to_string(),
                };
                chat.state = State::Failed(ui::one_line(&text).into(), is_error);
                chat.arrange(true);
            }
            Err(_) => {
                chat.state = State::Failed(t(k::DRAWER_LOAD_FAILED, cx).into(), true);
                chat.arrange(true);
            }
        }
        cx.notify();
    }

    /// 從搜尋結果開啟時，展開並捲到那一則，標示 3 秒。
    fn jump_to_event(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else { return };
        let (Some((event, words)), State::Ready(entries)) = (&chat.target.event, &chat.state)
        else {
            return;
        };
        // 記錄檔可能在建立索引之後改變，位置就不對了：那一則沒有這段文字時，找最近的一則。
        let words_found = |entry: &Entry| entry.contains(&chat::normalize(words));
        let near = |entry: &&(usize, &Entry)| entry.1.event.abs_diff(*event);
        let exact = entries.iter().position(|entry| entry.event == *event);
        let ix = match exact.filter(|ix| words_found(&entries[*ix])) {
            Some(ix) => ix,
            None => {
                let mut found = entries
                    .iter()
                    .enumerate()
                    .filter(|entry| words_found(entry.1));
                let found = found
                    .by_ref()
                    .min_by_key(|entry| near(&entry))
                    .map(|found| found.0);
                let Some(ix) = found.or(exact) else { return };
                ix
            }
        };
        let entry = &entries[ix];
        let kind = entry.kind;
        let in_body = match &entry.content {
            Content::Message(message) => {
                chat::find(&message.search, &chat::normalize(words)).is_some()
            }
            _ => false,
        };
        // 命中的是隱藏的工具、推理或系統記錄時，要先顯示它。
        if kind != Kind::Message {
            chat.shown.only_chat = false;
            match kind {
                Kind::Tools => chat.shown.tools = true,
                Kind::Reasoning => chat.shown.reasoning = true,
                Kind::System => chat.shown.system = true,
                Kind::Message | Kind::Usage => {}
            }
        } else if !in_body {
            chat.shown.only_chat = false;
            chat.shown.reasoning = true;
        }
        let open = chat.opened.entry(ix).or_default();
        open.body = true;
        open.detail = kind != Kind::Message || !in_body;
        chat.arrange(true);
        let row = chat.rows.iter().position(|row| *row == Row::Entry(ix));
        if let Some(row) = row {
            chat.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.0),
            });
            chat.lift.set(true);
        }
        let clear = cx.spawn(async move |this, cx| {
            let wait = Duration::from_millis(3000);
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                if let Some(chat) = &mut this.chat {
                    chat.marked = None;
                    cx.notify();
                }
            })
            .ok();
        });
        chat.marked = Some((ix, clear));
    }

    /// 介面語言改變後，文字的寬度也不同。
    pub(super) fn relabel_chat(&mut self) {
        if let Some(chat) = &mut self.chat {
            chat.pages.borrow_mut().made.clear();
            chat.arrange(false);
        }
    }

    pub(super) fn close_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.take() {
            chat.before.unwrap_or(self.focus.clone()).focus(window, cx);
            cx.notify();
        }
    }

    /// 搜尋框有文字時，第一次 Esc 只清除文字。
    fn escape_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else { return };
        if chat.search.read(cx).value().is_empty() {
            self.close_chat(window, cx);
        } else {
            let search = chat.search.clone();
            search.update(cx, |search, cx| search.clean(window, cx));
        }
    }

    fn toggle_choice(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else { return };
        let on = choice.of(&mut chat.shown);
        *on = !*on;
        // 標題列與標籤決定訊息多寬。
        chat.pages.borrow_mut().made.clear();
        chat.arrange(false);
        let shown = chat.shown;
        self.save(|settings| settings.chat = shown);
        cx.notify();
    }

    fn toggle_opened(
        &mut self,
        ix: usize,
        change: impl FnOnce(&mut Opened, bool),
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else { return };
        let searching = !chat.query.is_empty();
        change(chat.opened.entry(ix).or_default(), searching);
        chat.selection.borrow_mut().clear();
        let row = chat.rows.iter().position(|row| *row == Row::Entry(ix));
        if let Some(row) = row {
            chat.list.remeasure_items(row..row + 1);
            // 收合很長的訊息後，不要停在空白處。
            if chat.list.logical_scroll_top().item_ix == row {
                chat.list.scroll_to_reveal_item(row);
            }
        }
        cx.notify();
    }

    fn copy_message(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else { return };
        let State::Ready(entries) = &chat.state else {
            return;
        };
        let Content::Message(message) = &entries[ix].content else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(message.source.clone()));
        let restore = cx.spawn(async move |this, cx| {
            let wait = Duration::from_millis(2000);
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                if let Some(chat) = &mut this.chat {
                    chat.copied = None;
                    cx.notify();
                }
            })
            .ok();
        });
        chat.copied = Some((ix, restore));
        cx.notify();
    }

    /// 選取目前顯示的全部訊息。
    fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown_texts(0..usize::MAX, window, cx);
        let Some(chat) = &self.chat else { return };
        if let (Some(first), Some((last, text))) = (shown.first(), shown.last()) {
            chat.selection
                .borrow_mut()
                .select(first.0, (*last, text.len()));
            cx.notify();
        }
    }

    fn copy_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.chat.as_ref().and_then(|chat| {
            // 清單只畫看得到的訊息，中間沒有畫過的從內容補上。
            let missing = |range| self.shown_texts(range, window, cx);
            chat.selection.borrow().text_with(missing)
        });
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.notify(Note::Done, t(k::COPY_SUCCESS, cx), cx);
        }
    }

    /// 清單只畫看得到的列，走到最後一個時 Tab 會繞回標題。所以先捲動，讓後面的列出現再走。
    fn walk_chat(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else { return };
        let step = move |window: &mut Window, cx: &mut App| {
            if back {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
        };
        let (rows, trap, list) = (chat.inside.clone(), chat.focus.clone(), chat.list.clone());
        let before = window
            .focused(cx)
            .filter(|_| rows.contains_focused(window, cx));
        step(window, cx);
        // 走出抽屜時繞回來。
        for _ in 0..200 {
            if trap.contains_focused(window, cx) {
                break;
            }
            step(window, cx);
        }
        let Some(before) = before.filter(|_| !rows.contains_focused(window, cx)) else {
            return;
        };
        let top = list.logical_scroll_top();
        let ended = if back {
            top.item_ix == 0 && top.offset_in_item <= px(0.0)
        } else {
            ui::is_at_end(&list)
        };
        if ended {
            return;
        }
        let page = f32::from(list.viewport_bounds().size.height) * 0.8;
        list.scroll_by(px(if back { -page } else { page }));
        // 焦點先留在原處，新的列畫出來後再往下走。
        before.focus(window, cx);
        cx.notify();
        window.on_next_frame(move |window, cx| {
            window.refresh();
            window.on_next_frame(step);
            let _ = cx;
        });
    }

    fn scroll_chat(&self, by: impl Fn(f32) -> f32, cx: &mut Context<Self>) {
        if let Some(chat) = &self.chat {
            let page = f32::from(chat.list.viewport_bounds().size.height);
            chat.list.scroll_by(px(by(page)));
            cx.notify();
        }
    }

    pub(super) fn chat_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.chat.as_ref()?;
        let colors = palette(cx);
        let screen = f32::from(window.viewport_size().width);
        let whole = screen < 768.0;
        let width = if whole {
            screen
        } else {
            WIDEST.min(screen * 0.94)
        };
        let inner = width - if whole { 0.0 } else { 1.0 };
        let gutter = (screen * 0.03).clamp(16.0, 32.0);
        let head = self.chat_head(gutter, inner, window, cx);
        let tools = self.chat_tools(gutter, inner, window, cx);
        let body = self.chat_body(gutter, inner, window, cx);
        let chat = self.chat.as_ref()?;
        let sheet = super::modal(ui::column().id("chat"))
            .test_support()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(chat) = &mut this.chat {
                        chat.outside = false;
                    }
                }),
            )
            .w(px(width))
            .h_full()
            .bg(colors.drawer)
            .when(!whole, |sheet| {
                sheet.border_l_1().border_color(colors.border)
            })
            .shadow(vec![BoxShadow {
                color: color(0x020810, 0.22),
                offset: point(px(-6.0), px(0.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .key_context(CONTEXT)
            .role(Role::Dialog)
            .aria_label(title(&chat.target))
            .on_action(cx.listener(|this, _: &Close, window, cx| this.escape_chat(window, cx)))
            // 搜尋框沒有文字可以清除時，Esc 會傳到這裡。
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                this.escape_chat(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                if let Some(chat) = &this.chat {
                    let search = chat.search.clone();
                    search.update(cx, |search, cx| search.focus(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &Walk, window, cx| this.walk_chat(false, window, cx)))
            .on_action(
                cx.listener(|this, _: &WalkBack, window, cx| this.walk_chat(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Copy, window, cx| this.copy_selected(window, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| this.select_all(window, cx)))
            .on_action(cx.listener(|this, _: &ScrollUp, _, cx| this.scroll_chat(|_| -40.0, cx)))
            .on_action(cx.listener(|this, _: &ScrollDown, _, cx| this.scroll_chat(|_| 40.0, cx)))
            .on_action(
                cx.listener(|this, _: &PageUp, _, cx| this.scroll_chat(|page| -page * 0.9, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PageDown, _, cx| this.scroll_chat(|page| page * 0.9, cx)),
            )
            .on_action(cx.listener(|this, _: &Top, _, cx| {
                if let Some(chat) = &this.chat {
                    chat.list.scroll_to(ListOffset::default());
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| {
                if let Some(chat) = &this.chat {
                    chat.list.scroll_to_end();
                    cx.notify();
                }
            }))
            .children(head)
            .children(tools)
            .children(body)
            .focus_trap("chat", &chat.focus);
        let shade = div()
            .id("chat-shade")
            .test_support()
            .absolute()
            .inset_0()
            .occlude()
            .bg(color(0x02060c, 0.68))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(chat) = &mut this.chat {
                        chat.outside = true;
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if (this.chat.as_mut()).is_some_and(|chat| std::mem::take(&mut chat.outside)) {
                        this.close_chat(window, cx);
                    }
                }),
            );
        let layer = div()
            .absolute()
            .inset_0()
            .child(shade)
            .child(div().absolute().top_0().right_0().h_full().child(sheet));
        Some(deferred(layer).with_priority(4).into_any_element())
    }

    fn chat_head(
        &self,
        gutter: f32,
        inner: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let chat = self.chat.as_ref()?;
        let colors = palette(cx);
        let hot = Hot::new("chat-close", 0, window, cx);
        let close = hot
            .bind(div())
            .role(Role::Button)
            .aria_label(t(k::CLOSE, cx))
            .on_click(cx.listener(|this, _, window, cx| this.close_chat(window, cx)))
            .relative()
            .size(px(40.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .child(icon(
                "close",
                16.8,
                mix(colors.secondary, colors.red, hot.t),
            ))
            .children(hot.ring(8.0, cx));
        let name = title(&chat.target);
        let room = inner - gutter * 2.0 - 12.0 - 40.0;
        let lines = two_lines(&name, room, colors.text, window, cx);
        let focused = chat.title.is_focused(window) && ui::by_keyboard(window);
        let heading = ui::column()
            .id("chat-title")
            .test_support()
            .role(Role::Heading)
            .aria_label(name.clone())
            .track_focus(&chat.title)
            .tooltip(ui::hint(name))
            .relative()
            .items_start()
            // 焦點框貼著文字，不撐滿整行。
            .self_start()
            .max_w_full()
            .children(lines)
            .when(focused, |title| {
                title.child(
                    div()
                        .absolute()
                        .top(px(-5.0))
                        .left(px(-5.0))
                        .right(px(-5.0))
                        .bottom(px(-5.0))
                        .border_2()
                        .border_color(colors.accent),
                )
            });
        let id = ui::one_line(&chat.target.session.session_id);
        Some(
            div()
                .flex()
                .flex_none()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .px(px(gutter))
                .py(px(16.0))
                .bg(colors.surface_1)
                .child(
                    ui::column().flex_1().min_w_0().child(heading).child(
                        div()
                            .h(px(20.0))
                            .flex()
                            .pt(px(3.0))
                            .child(mono(id, 11.52, ui::REGULAR, colors.muted).natural().cut()),
                    ),
                )
                .child(close),
        )
    }

    fn chat_tools(
        &self,
        gutter: f32,
        inner: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let chat = self.chat.as_ref()?;
        let colors = palette(cx);
        let search = self.chat_search(window, cx)?;
        let first = [Choice::OnlyChat, Choice::Usage];
        let widths = first.map(|choice| self.choice_width(choice, window, cx));
        // 搜尋框最窄 240，放不下時選項換到下一行。
        let narrow = inner - gutter * 2.0 - widths.iter().sum::<f32>() - 16.0 < 240.0;
        let options = ui::row()
            .flex_none()
            .gap(px(8.0))
            .children(first.map(|choice| self.choice(choice, window, cx)));
        let main = if narrow {
            ui::column()
                .gap(px(8.0))
                .child(ui::row().child(search))
                .child(options)
        } else {
            ui::row().gap(px(8.0)).child(search).child(options)
        };
        let more = (!chat.shown.only_chat).then(|| {
            let choices = [Choice::Tools, Choice::Reasoning, Choice::System];
            ui::row()
                .flex_wrap()
                .gap(px(8.0))
                .children(choices.map(|choice| self.choice(choice, window, cx)))
        });
        Some(
            ui::column()
                .flex_none()
                .gap(px(8.0))
                .px(px(gutter))
                .pb(px(12.0))
                .bg(colors.surface_1)
                .border_b_1()
                .border_color(colors.border)
                .child(main)
                .children(more),
        )
    }

    fn chat_search(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let chat = self.chat.as_ref()?;
        let colors = palette(cx);
        let state = chat.search.read(cx);
        let (empty, focused) = (
            state.value().is_empty(),
            state.presentation().focus_handle().is_focused(window),
        );
        let clear = Hot::new("chat-search-clear", 0, window, cx);
        let can_search = match &chat.state {
            State::Ready(entries) => entries.iter().any(|entry| {
                matches!(&entry.content, Content::Message(message) if !message.search.is_empty())
            }),
            _ => false,
        };
        let field = Input::new(&chat.search)
            .id("chat-search")
            .aria_label(t(k::DRAWER_SEARCH, cx))
            // 停用會讓提示文字變淡，和網頁不同，所以用唯讀。
            .readonly(!can_search)
            .appearance(false)
            .focus_bordered(false)
            .px(px(0.0))
            .py(px(0.0))
            .h(px(24.0))
            .text_size(px(14.0))
            .line_height(px(20.0))
            .text_color(colors.text);
        Some(
            ui::row()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(40.0))
                .pl(px(40.0))
                .pr(px(40.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(colors.border_strong)
                .bg(colors.surface_2)
                .child(
                    div()
                        .absolute()
                        .left(px(11.0))
                        .child(icon("search", 17.6, colors.muted)),
                )
                .child(div().flex_1().min_w_0().child(field))
                .when(!empty, |field| {
                    field.child(
                        clear
                            .bind(div())
                            .role(Role::Button)
                            .aria_label(t(k::DRAWER_SEARCH_CLEAR, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(chat) = &this.chat {
                                    chat.search.clone().update(cx, |search, cx| {
                                        search.clean(window, cx);
                                        search.focus(window, cx);
                                    });
                                }
                            }))
                            .absolute()
                            .right(px(3.0))
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.0))
                            .bg(colors.surface_hover.opacity(clear.t))
                            .child(icon(
                                "close",
                                16.8,
                                mix(colors.secondary, colors.text, clear.t),
                            ))
                            .children(clear.ring(6.0, cx)),
                    )
                })
                .when(focused, |field| field.child(ui::ring(8.0, cx).m(px(-1.0)))),
        )
    }

    fn choice_width(&self, choice: Choice, window: &Window, cx: &App) -> f32 {
        let name = label(t(choice.name(), cx), 12.8, ui::SEMIBOLD, Hsla::default());
        name.width(window, cx) + 16.0 + 16.0 + 8.0
    }

    fn choice(
        &self,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let mut shown = self
            .chat
            .as_ref()
            .map_or(Shown::default(), |chat| chat.shown);
        let on = *choice.of(&mut shown);
        let name = t(choice.name(), cx);
        let hot = Hot::new(("chat-choice", choice as usize), 0, window, cx);
        hot.bind(ui::row())
            .role(Role::CheckBox)
            .aria_label(name)
            .aria_toggled(on.into())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_choice(choice, cx)))
            .flex_none()
            .h(px(40.0))
            .px(px(8.0))
            .gap(px(8.0))
            .rounded(px(8.0))
            .bg(colors.surface_hover.opacity(hot.t))
            .child(
                div()
                    .relative()
                    .child(ui::check(on, 16.0, cx))
                    .children(hot.ring(2.0, cx)),
            )
            .child(label(name, 12.8, ui::SEMIBOLD, colors.secondary))
    }

    fn chat_body(
        &self,
        gutter: f32,
        inner: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let chat = self.chat.as_ref()?;
        // 捲軸的位置永遠留著，內文才不會左右移動。
        let room = inner - gutter * 2.0 - GUTTER;
        let column = room.min(COLUMN);
        let side = gutter + (room - column) / 2.0;
        if chat.lift.take() {
            let scroll = chat.list.clone();
            window.defer(cx, move |window, _| {
                scroll.scroll_by(px(-120.0));
                window.refresh();
            });
        }
        chat.column.set(column);
        chat.follow_drag(window, cx);
        let panel = cx.entity();
        let (first, last) = (chat.selection.clone(), chat.selection.clone());
        let rows = list(chat.list.clone(), move |ix, window, cx| {
            panel.update(cx, |panel, cx| {
                let row = panel.chat_row(ix, column, window, cx);
                div().w_full().pl(px(side)).child(row).into_any_element()
            })
        });
        Some(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .track_focus(&chat.inside)
                .child(ui::enter(ui::Area::List(chat.list.clone())))
                .child(
                    div()
                        .size_full()
                        .capture_any_mouse_down(move |_, _, _| first.borrow_mut().press())
                        .on_mouse_down(MouseButton::Left, move |event, window, _| {
                            // 點在文字以外的地方就取消選取；按住 Shift 是延伸。
                            let mut selection = last.borrow_mut();
                            if !selection.is_touched() && !event.modifiers.shift {
                                selection.clear();
                                window.refresh();
                            }
                        })
                        .child(rows.size_full()),
                )
                .child(ui::leave())
                .child(scrollbar("chat-bar", &chat.list, true, cx)),
        )
    }

    fn chat_row(
        &self,
        ix: usize,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(chat) = &self.chat else {
            return div().into_any_element();
        };
        let Some(row) = chat.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let last = ix + 1 == chat.rows.len();
        let first = ix == 0;
        let after = match row {
            _ if last => 32.0,
            Row::Details => 20.0,
            Row::Note => 12.0,
            Row::Entry(_) => 16.0,
        };
        let body = match row {
            Row::Details => self.chat_details(room, window, cx),
            Row::Note => self.chat_note(room, cx),
            Row::Entry(at) => {
                let State::Ready(entries) = &chat.state else {
                    return div().into_any_element();
                };
                let entries = entries.clone();
                self.chat_entry(at, &entries[at], room, window, cx)
            }
        };
        div()
            .w(px(room))
            .when(first, |row| row.pt(px(16.0)))
            .pb(px(after))
            .child(body)
            .into_any_element()
    }

    fn chat_note(&self, room: f32, cx: &App) -> AnyElement {
        let colors = palette(cx);
        let Some(chat) = &self.chat else {
            return div().into_any_element();
        };
        let (text, is_error) = chat.note(cx);
        let tint = if is_error {
            colors.red
        } else {
            colors.secondary
        };
        div()
            .id("chat-note")
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .w(px(room))
            .text_size(px(13.12))
            .line_height(px(18.0))
            .text_color(tint)
            .child(text)
            .into_any_element()
    }

    fn chat_details(&self, room: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = palette(cx);
        let Some(chat) = &self.chat else {
            return div().into_any_element();
        };
        let name = t(k::DRAWER_SESSION_DETAILS, cx);
        let open = chat.details;
        let toggle = |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(chat) = &mut this.chat {
                chat.details = !chat.details;
                chat.list.remeasure_items(0..1);
                cx.notify();
            }
        };
        let tint = summary_tint(&Hot::new("chat-details", 0, window, cx), cx);
        let summary = summary("chat-details", name, open, window, cx)
            .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
            .w(px(room))
            .children([label(name, 12.8, ui::SEMIBOLD, tint).height(19.1875)]);
        ui::column()
            .border_b_1()
            .border_color(colors.border)
            .child(summary)
            .when(open, |details| {
                details.child(self.chat_facts(&chat.facts, &chat.target.cost, room, window, cx))
            })
            .into_any_element()
    }

    fn chat_facts(
        &self,
        facts: &Facts,
        cost: &Option<Rc<Cost>>,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let half = (room - 16.0 - 16.0) / 2.0;
        let mut words = vec![
            (k::DRAWER_CWD, facts.cwd.clone(), None),
            (k::DRAWER_MODEL, facts.model.clone(), facts.effort.clone()),
            (k::DRAWER_REPO, facts.repository.clone(), None),
            (k::DRAWER_BRANCH, facts.branch.clone(), None),
        ];
        for (name, value) in [
            (k::ASSISTANT_NICKNAME_LABEL, &facts.nickname),
            (k::ASSISTANT_ROLE_LABEL, &facts.role),
        ] {
            if value.is_some() {
                words.push((name, value.clone(), None));
            }
        }
        let small = |name: Key| label(t(name, cx), 12.0, ui::REGULAR, colors.secondary);
        let words = words
            .into_iter()
            .enumerate()
            .map(|(ix, (name, value, tag))| {
                let known = value.clone().map(SharedString::from);
                let text = value.unwrap_or("-".into());
                let tag = tag.map(|tag| {
                    ui::row()
                        .h(px(20.25))
                        .px(px(4.0))
                        .rounded(px(6.0))
                        .bg(colors.surface_3)
                        .child(mono(tag, 11.2, ui::SEMIBOLD, colors.secondary).height(16.25))
                });
                ui::column()
                    .id(("chat-fact", ix))
                    .w(px(half))
                    .gap(px(4.0))
                    .when_some(known, |fact, text| fact.tooltip(ui::hint(text)))
                    .child(small(name))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .children(Some(ui::column().children(
                                Line::new(12.8, ui::SEMIBOLD, 18.56).wrap(
                                    &text,
                                    half,
                                    colors.text,
                                    window,
                                    cx,
                                ),
                            )))
                            .children(tag),
                    )
            });
        let tokens = |count: u64| format::token(count as f64);
        let numbers = [
            (k::DRAWER_INPUT, tokens(facts.input), colors.text),
            (k::DRAWER_OUTPUT, tokens(facts.output), colors.text),
            (k::DRAWER_REASONING, tokens(facts.reasoning), colors.text),
            (k::DRAWER_CACHE, tokens(facts.cache), colors.text),
            (
                k::DRAWER_COMPACTION,
                (facts.compactions).map_or("-".into(), format::number),
                colors.text,
            ),
            (k::DRAWER_TOTAL, tokens(facts.total), colors.gold),
            (
                k::DRAWER_COST,
                cost.as_ref().map_or("-".into(), |cost| cost.text()),
                colors.gold,
            ),
        ];
        // 每欄至少 76.8，放得下幾欄就排幾欄。
        let whole = room - 16.0;
        let count = (((whole + 16.0) / 92.8).floor() as usize).clamp(1, numbers.len());
        let each = (whole - 16.0 * (count - 1) as f32) / count as f32;
        let numbers = numbers.map(|(name, value, tint)| {
            let shown = mono(value, 12.8, ui::SEMIBOLD, tint).height(18.56);
            let cost = cost.as_ref().filter(|_| name == k::DRAWER_COST);
            ui::column()
                .w(px(each))
                .gap(px(4.0))
                .child(small(name))
                .child(match cost {
                    Some(cost) => {
                        (cost.line("chat-cost", shown, 10.0, true, cx)).into_any_element()
                    }
                    None => shown.cut().into_any_element(),
                })
        });
        ui::column()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.0))
                    .gap_y(px(12.0))
                    .px(px(8.0))
                    .py(px(12.0))
                    .children(words),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.0))
                    .gap_y(px(12.0))
                    .px(px(8.0))
                    .py(px(12.0))
                    .border_t_1()
                    .border_color(colors.border)
                    .children(numbers),
            )
    }

    fn chat_entry(
        &self,
        ix: usize,
        entry: &Entry,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let marked = self.is_marked(ix);
        match &entry.content {
            Content::Message(message) => {
                let most = widest(message, room);
                let body = self.chat_message(ix, entry, message, most - 34.0, window, cx);
                let (ground, edge) = if message.user {
                    (colors.surface_selected, colors.border_strong)
                } else {
                    (colors.surface_1, colors.border)
                };
                let bubble = ui::column()
                    .id(("chat-message", ix))
                    .test_support()
                    .role(Role::Article)
                    .aria_label(ui::one_line(&message.search))
                    .relative()
                    .flex_none()
                    .max_w(px(most))
                    .px(px(16.0))
                    .py(px(12.0))
                    .rounded(px(10.0))
                    .map(|bubble| {
                        if message.user {
                            bubble.rounded_br(px(4.0))
                        } else {
                            bubble.rounded_bl(px(4.0))
                        }
                    })
                    .border_1()
                    .border_color(edge)
                    .bg(ground)
                    .children(body)
                    .children(marked.then(|| ui::ring(10.0, cx).m(px(-1.0))));
                div()
                    .flex()
                    .when(message.user, |row| row.justify_end())
                    .child(bubble)
                    .into_any_element()
            }
            Content::Detail(name, body) => {
                let name = t(detail_name(*name), cx);
                let tint = summary_tint(&Hot::new(("chat-fold", ix), 0, window, cx), cx);
                let mut parts = vec![
                    label(name, 12.8, ui::SEMIBOLD, tint)
                        .height(19.1875)
                        .into_any_element(),
                ];
                parts.extend(self.chat_time(entry, 12.8, ui::SEMIBOLD, true, cx));
                let badges = self.chat_counts(ix, entry, cx);
                self.fold(
                    ix,
                    name,
                    parts,
                    badges,
                    room,
                    window,
                    cx,
                    |this, inner, window, cx| {
                        vec![this.boxed(ix, Part::Reasoning, body, inner - 24.0, window, cx)]
                    },
                )
            }
            Content::Tool {
                name,
                status,
                arguments,
                output,
            } => {
                let name = if name.is_empty() {
                    t(k::DRAWER_TOOLS, cx).to_string()
                } else {
                    ui::one_line(name)
                };
                let (word, tint) = match status {
                    Status::Running => (k::TOOL_STATUS_EXECUTING, colors.secondary),
                    Status::Success => (k::TOOL_STATUS_SUCCESS, colors.green),
                    Status::Failed => (k::TOOL_STATUS_FAILED, colors.red),
                };
                let mut parts = vec![
                    mono(name.clone(), 12.8, ui::SEMIBOLD, colors.text)
                        .height(17.0)
                        .cut()
                        .into_any_element(),
                    small_badge(t(word, cx), ui::SEMIBOLD, tint, cx)
                        .ml(px(15.68))
                        .into_any_element(),
                ];
                parts.extend(self.chat_time(entry, 12.8, ui::SEMIBOLD, true, cx));
                self.fold(
                    ix,
                    &name,
                    parts,
                    None,
                    room,
                    window,
                    cx,
                    |this, inner, window, cx| {
                        let pieces = [
                            (
                                Part::Arguments,
                                arguments,
                                k::TOOL_ARGUMENTS,
                                k::TOOL_ARGS_SIZE,
                            ),
                            (Part::Output, output, k::TOOL_RESULT, k::TOOL_OUTPUT_SIZE),
                        ];
                        pieces
                            .into_iter()
                            .map(|(part, text, title, unit)| {
                                let size = chat::bytes(text.len());
                                let title = format!("{} · {} {size}", t(title, cx), t(unit, cx));
                                let line = mono_line(output_text(text, cx));
                                let output = this.boxed(ix, part, &line, inner - 24.0, window, cx);
                                ui::column()
                                    .w_full()
                                    .child(label(title, 13.12, ui::REGULAR, colors.secondary))
                                    .child(output)
                                    .into_any_element()
                            })
                            .collect()
                    },
                )
            }
            Content::Line(_) | Content::Known(_) => {
                let text = match &entry.content {
                    Content::Known(known) => known_text(*known, cx).to_string(),
                    Content::Line(line) => line.text.clone(),
                    _ => String::new(),
                };
                let line = Inline::plain(text, Default::default());
                let style = Style {
                    size: 12.8,
                    height: 18.0,
                    keep: false,
                    code: flow::CODE,
                };
                let page = self.page(ix, Part::Line, &line, style, room - 80.0, window, cx);
                ui::row()
                    .relative()
                    .px(px(8.0))
                    .gap(px(8.0))
                    .items_start()
                    .child(self.view(ix, Part::Line, page, colors.secondary, cx))
                    .children(self.chat_time(entry, 12.8, ui::REGULAR, false, cx))
                    .children(marked.then(|| ui::ring(4.0, cx)))
                    .into_any_element()
            }
            Content::Usage => ui::column()
                .items_start()
                .child(
                    ui::column()
                        .max_w(px(REPLY.min(room)))
                        .px(px(16.0))
                        .py(px(12.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.surface_1)
                        .child(
                            ui::row()
                                .mb(px(4.0))
                                .gap(px(8.0))
                                .child(label(
                                    t(k::DRAWER_TOKENS_ONLY, cx),
                                    12.0,
                                    ui::BOLD,
                                    colors.text,
                                ))
                                .children(self.chat_time(entry, 12.0, ui::REGULAR, false, cx)),
                        )
                        .children(
                            (self.chat_counts(ix, entry, cx)).map(|counts| counts.mt(px(4.0))),
                        ),
                )
                .into_any_element(),
        }
    }

    /// 參數、輸出與推理文字，最寬 `room`。放不下時在框裡捲動。
    fn boxed(
        &self,
        ix: usize,
        part: Part,
        line: &Inline,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const EDGES: f32 = 26.0;
        let Some(chat) = &self.chat else {
            return div().into_any_element();
        };
        let page = self.page(ix, part, line, SMALL, room - EDGES, window, cx);
        // 有捲軸時文字少了它的寬度，要重新折行。
        let narrow = chat.pages.borrow().narrow.contains(&(ix, part));
        let long = narrow || page.height + EDGES > OUTPUT;
        let page = if long && !narrow {
            let mut pages = chat.pages.borrow_mut();
            pages.narrow.insert((ix, part));
            pages.made.remove(&(ix, part));
            drop(pages);
            self.page(ix, part, line, SMALL, room - EDGES - GUTTER, window, cx)
        } else if long {
            self.page(ix, part, line, SMALL, room - EDGES - GUTTER, window, cx)
        } else {
            page
        };
        let scroll = {
            let mut pages = chat.pages.borrow_mut();
            pages.scrolls.entry((ix, part)).or_default().clone()
        };
        let height = page.height;
        let view = self.view(ix, part, page, palette(cx).secondary, cx);
        code_box((ix, part), view, height, long.then_some(&scroll), cx)
    }

    /// 可以展開的一列。
    #[allow(clippy::too_many_arguments)]
    fn fold(
        &self,
        ix: usize,
        name: &str,
        parts: Vec<AnyElement>,
        badges: Option<Div>,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
        body: impl FnOnce(&Self, f32, &mut Window, &mut Context<Self>) -> Vec<AnyElement>,
    ) -> AnyElement {
        let colors = palette(cx);
        let open = self.opened(ix).detail;
        let marked = self.is_marked(ix);
        let most = REPLY.min(room) - 2.0;
        let summary = summary(("chat-fold", ix), name, open, window, cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_opened(ix, |open, _| open.detail = !open.detail, cx);
            }))
            .children(parts);
        let inside = open.then(|| body(self, most, window, cx));
        ui::column()
            .items_start()
            .child(
                ui::column()
                    .id(("chat-row", ix))
                    .relative()
                    .max_w(px(most + 2.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface_1)
                    .child(summary)
                    .children(badges.filter(|_| open).map(|badges| badges.mt(px(8.0))))
                    .children(inside.map(|parts| {
                        ui::column()
                            .w_full()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .pt(px(4.0))
                            .pb(px(12.0))
                            .children(parts)
                    }))
                    .children(marked.then(|| ui::ring(8.0, cx).m(px(-1.0)))),
            )
            .into_any_element()
    }

    /// 是不是剛從搜尋結果跳過來的那一則。
    fn is_marked(&self, ix: usize) -> bool {
        let marked = self.chat.as_ref().and_then(|chat| chat.marked.as_ref());
        marked.is_some_and(|marked| marked.0 == ix)
    }

    fn opened(&self, ix: usize) -> Opened {
        let opened = self.chat.as_ref().and_then(|chat| chat.opened.get(&ix));
        opened.copied().unwrap_or_default()
    }

    /// 一則訊息目前顯示的文字，以及是不是長到需要收合。複製沒有畫過的訊息時也用它。
    fn message_page(
        &self,
        ix: usize,
        entry: &Entry,
        message: &chat::Message,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Part, Rc<Page>, bool)> {
        let query = &self.chat.as_ref()?.query;
        if message.source.trim().is_empty() {
            return None;
        }
        let opened = self.opened(ix);
        let searching = !query.is_empty();
        let open = if searching { opened.found } else { opened.body };
        let plain = Style {
            keep: true,
            ..page::BODY
        };
        let whole = match &message.body {
            Body::Plain(line) => self.page(ix, Part::Body, line, plain, room, window, cx),
            Body::Markdown(document) => self.keep(
                ix,
                Part::Body,
                room,
                |window, cx| {
                    let mut page = Page::markdown(document, room, window, cx);
                    page.widen(self.around_width(entry, message, room, window, cx));
                    page
                },
                window,
                cx,
            ),
        };
        let most = page::BODY.height * LINES;
        let long = whole.height > most + 1.0;
        if !long || open {
            return Some((Part::Body, whole, long));
        }
        let found = searching
            .then(|| chat::find(&message.search, query))
            .flatten();
        if let Some(found) = found {
            let line = chat::excerpt(&message.search, found);
            let page = Page::plain(&line, plain, room, window, cx).cut(most);
            return Some((Part::Excerpt, Rc::new(page), long));
        }
        let line = &message.preview;
        let make = |window: &Window, cx: &App| Page::plain(line, plain, room, window, cx).cut(most);
        let page = self.keep(ix, Part::Preview, room, make, window, cx);
        Some((Part::Preview, page, long))
    }

    /// 目前顯示的每一段文字與它的編號，和畫面上可以選取的相同。編號不在 `range` 裡的略過。
    fn shown_texts(
        &self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(usize, String)> {
        let Some(chat) = &self.chat else {
            return Vec::new();
        };
        let State::Ready(entries) = &chat.state else {
            return Vec::new();
        };
        let mut texts = Vec::new();
        for row in &chat.rows {
            let Row::Entry(ix) = *row else { continue };
            if ix * 3 + 2 < range.start || ix * 3 >= range.end {
                continue;
            }
            let entry = &entries[ix];
            let detail = self.opened(ix).detail;
            let mut parts = Vec::new();
            match &entry.content {
                Content::Message(message) => {
                    let room = widest(message, chat.column.get()) - 34.0;
                    let page = self.message_page(ix, entry, message, room, window, cx);
                    parts.extend(page.map(|(part, page, _)| (part, page.text.clone())));
                    if let Some(reasoning) = self.reasoning(message).filter(|_| detail) {
                        parts.push((Part::Reasoning, reasoning.text.clone()));
                    }
                }
                Content::Detail(_, body) if detail => {
                    parts.push((Part::Reasoning, body.text.clone()));
                }
                Content::Tool {
                    arguments, output, ..
                } if detail => {
                    for (part, text) in [(Part::Arguments, arguments), (Part::Output, output)] {
                        parts.push((part, mono_line(output_text(text, cx)).text));
                    }
                }
                Content::Line(line) => parts.push((Part::Line, line.text.clone())),
                Content::Known(known) => parts.push((Part::Line, known_text(*known, cx).into())),
                _ => {}
            }
            for (part, mut text) in parts {
                let at = ix * 3 + part.order();
                text.truncate(text.trim_end_matches('\n').len());
                if range.contains(&at) && !text.is_empty() {
                    texts.push((at, text));
                }
            }
        }
        texts
    }

    /// 訊息附的推理文字；沒有要顯示時是 `None`。
    fn reasoning<'a>(&self, message: &'a chat::Message) -> Option<&'a Inline> {
        let chat = self.chat.as_ref()?;
        let shown = !chat.shown.only_chat && chat.shown.reasoning && chat.query.is_empty();
        message.reasoning.as_ref().filter(|_| shown)
    }

    fn chat_message(
        &self,
        ix: usize,
        entry: &Entry,
        message: &chat::Message,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let colors = palette(cx);
        let Some(chat) = &self.chat else {
            return Vec::new();
        };
        let mut parts = vec![self.chat_heading(ix, entry, message, window, cx)];
        let opened = self.opened(ix);
        let searching = !chat.query.is_empty();
        let open = if searching { opened.found } else { opened.body };
        if let Some((part, page, long)) = self.message_page(ix, entry, message, room, window, cx) {
            let view = self.view(ix, part, page, colors.text, cx);
            parts.push(match &message.body {
                Body::Markdown(document) if part == Part::Body => {
                    let open: OpenLink = Rc::new(|url, _, cx| cx.open_url(url));
                    let links = Rc::new(document.links.clone());
                    view.links(links, open).into_any_element()
                }
                _ => view.into_any_element(),
            });
            if long {
                parts.push(self.chat_more(ix, open, window, cx));
            }
        }
        if !message.files.is_empty() {
            let files = message.files.iter().enumerate().map(|(at, (kind, path))| {
                let known = path.clone().map(SharedString::from);
                let name = path.as_deref().map_or_else(
                    || t(k::ATTACHMENT_UNKNOWN_FILENAME, cx).to_string(),
                    |path| path.rsplit(['/', '\\']).next().unwrap_or(path).to_string(),
                );
                let name = ui::one_line(&format!("[{kind}] {name}"));
                small_badge(name, ui::REGULAR, colors.secondary, cx)
                    .id(("chat-file", ix * 1000 + at))
                    .when_some(known, |file, path| file.tooltip(ui::hint(path)))
            });
            parts.push(
                div()
                    .flex()
                    .flex_wrap()
                    .mt(px(8.0))
                    .gap(px(4.0))
                    .children(files)
                    .into_any_element(),
            );
        }
        parts.extend(
            self.chat_counts(ix, entry, cx)
                .map(|counts| counts.mt(px(8.0)).into_any_element()),
        );
        if let Some(reasoning) = self.reasoning(message) {
            let name = t(k::DRAWER_REASONING_TEXT, cx);
            let id = ("chat-reasoning", ix);
            let tint = summary_tint(&Hot::new(id, 0, window, cx), cx);
            let head = summary(id, name, opened.detail, window, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_opened(ix, |open, _| open.detail = !open.detail, cx);
                }))
                .child(label(name, 12.8, ui::SEMIBOLD, tint).height(19.1875));
            let body = opened.detail.then(|| {
                let part = Part::Reasoning;
                let output = self.boxed(ix, part, reasoning, room - 24.0, window, cx);
                div().px(px(12.0)).pt(px(4.0)).pb(px(12.0)).child(output)
            });
            parts.push(
                ui::column()
                    .mt(px(8.0))
                    .border_t_1()
                    .border_color(colors.border)
                    .child(head)
                    .children(body)
                    .into_any_element(),
            );
        }
        parts
    }

    /// 標題列與 Token 標籤需要的寬度；訊息會被它們撐寬。
    fn around_width(
        &self,
        entry: &Entry,
        message: &chat::Message,
        room: f32,
        window: &Window,
        cx: &App,
    ) -> f32 {
        let Some(chat) = &self.chat else { return 0.0 };
        let small =
            |text: String, weight| label(text, 12.0, weight, Hsla::default()).width(window, cx);
        let usage = chat.shown.usage;
        let mut heading = if message.user {
            small(t(k::SENDER_USER, cx).into(), ui::BOLD)
        } else {
            let name = small(agents::sender(&chat.target.session.assistant), ui::BOLD);
            let copy =
                [k::COPY_MARKDOWN, k::COPY_SUCCESS].map(|key| copy_width(t(key, cx), window, cx));
            26.0 + name + 8.0 + copy[0].max(copy[1]) + 18.0
        };
        if usage && !message.model.is_empty() {
            heading += 8.0 + small(ui::one_line(&message.model), ui::REGULAR);
        }
        if let Some(time) = time::local(&entry.time, "%H:%M:%S").filter(|_| usage) {
            heading += 8.0 + small(time, ui::REGULAR);
        }
        let badge = |text: String| {
            label(text, 11.52, ui::REGULAR, Hsla::default()).width(window, cx) + 10.0
        };
        let mut counts = Vec::new();
        if usage {
            for (count, value) in &entry.counts {
                let name = t(count_name(*count), cx);
                counts.push(badge(format!("{name} {}", format::token(*value as f64))));
            }
            if entry.duration > 0 {
                let name = t(k::DRAWER_DURATION, cx);
                counts.push(badge(format!(
                    "{name} {}",
                    format::duration(entry.duration)
                )));
            }
        }
        let gaps = 4.0 * counts.len().saturating_sub(1) as f32;
        let counts = counts.iter().sum::<f32>() + gaps;
        heading.max(counts).min(room)
    }

    fn chat_heading(
        &self,
        ix: usize,
        entry: &Entry,
        message: &chat::Message,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let Some(chat) = &self.chat else {
            return div().into_any_element();
        };
        let agent = &chat.target.session.assistant;
        let bold = |text: SharedString| label(text, 12.0, ui::BOLD, colors.text);
        let sender = if message.user {
            ui::row().child(bold(t(k::SENDER_USER, cx).into()))
        } else {
            ui::row()
                .child(framed_logo(agent, 16, cx).mr(px(10.0)))
                .child(bold(agents::sender(agent).into()))
        };
        let model = (chat.shown.usage && !message.model.is_empty()).then(|| {
            let hint = (!message.effort.is_empty())
                .then(|| format!("{} · {}", t(k::DRAWER_EFFORT, cx), message.effort));
            div()
                .id(("chat-model", ix))
                .when_some(hint, |model, hint| {
                    model.tooltip(ui::hint(ui::one_line(&hint).into()))
                })
                .child(label(
                    ui::one_line(&message.model),
                    12.0,
                    ui::REGULAR,
                    colors.secondary,
                ))
        });
        let copy = (!message.user).then(|| {
            let done = chat
                .copied
                .as_ref()
                .is_some_and(|(copied, _)| *copied == ix);
            let hot = Hot::new(("chat-copy", ix), 180, window, cx);
            let name = t(
                if done {
                    k::COPY_SUCCESS
                } else {
                    k::COPY_MARKDOWN
                },
                cx,
            );
            let (ground, edge, tint) = if done {
                (color(0x00ff87, 0.1), color(0x00ff87, 0.3), colors.green)
            } else {
                (
                    mix(colors.surface_1, colors.surface_hover, hot.t),
                    mix(colors.border, colors.accent, hot.t),
                    mix(colors.secondary, colors.accent, hot.t),
                )
            };
            hot.bind(ui::row())
                .role(Role::Button)
                .aria_label(name)
                .tooltip(ui::hint(t(k::COPY_MARKDOWN_TITLE, cx).into()))
                .on_click(cx.listener(move |this, _, _, cx| this.copy_message(ix, cx)))
                .relative()
                .top(px(-hot.lift()))
                .h(px(40.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(edge)
                .bg(ground)
                .child(copy_label(name, tint))
                .children(hot.outer_ring(8.0, cx))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(8.0))
            .gap_y(px(4.0))
            .mb(px(4.0))
            .child(sender)
            .children(model)
            .children(self.chat_time(entry, 12.0, ui::REGULAR, false, cx))
            .children(copy)
            .into_any_element()
    }

    /// 時間；停留時顯示完整的日期。
    fn chat_time(
        &self,
        entry: &Entry,
        size: f32,
        weight: gpui_kit::FontWeight,
        apart: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        if !self.chat.as_ref()?.shown.usage {
            return None;
        }
        let shown = time::local(&entry.time, "%H:%M:%S")?;
        let whole = time::local(&entry.time, "%Y/%m/%d %H:%M:%S")?;
        let time = label(shown, size, weight, palette(cx).muted);
        Some(
            div()
                .id(("chat-time", entry.event))
                .flex_none()
                .when(apart, |time| time.ml(px(11.03)))
                .tooltip(ui::hint(whole.into()))
                .child(time)
                .into_any_element(),
        )
    }

    fn chat_counts(&self, ix: usize, entry: &Entry, cx: &App) -> Option<Div> {
        let nothing = entry.counts.is_empty() && entry.duration == 0;
        if nothing || !self.chat.as_ref()?.shown.usage {
            return None;
        }
        let colors = palette(cx);
        let counts = entry.counts.iter().enumerate().map(|(at, (count, value))| {
            let tint = if *count == Count::Total {
                colors.gold
            } else {
                colors.secondary
            };
            let name = t(count_name(*count), cx);
            let whole = format!("{name} {}", format::number(*value));
            small_badge(
                format!("{name} {}", format::token(*value as f64)),
                ui::REGULAR,
                tint,
                cx,
            )
            .id(("chat-count", ix * 10 + at))
            .tooltip(ui::hint(whole.into()))
            .into_any_element()
        });
        let time = (entry.duration > 0).then(|| {
            let text = format!(
                "{} {}",
                t(k::DRAWER_DURATION, cx),
                format::duration(entry.duration)
            );
            small_badge(text, ui::REGULAR, colors.secondary, cx).into_any_element()
        });
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .children(counts)
                .children(time),
        )
    }

    fn chat_more(
        &self,
        ix: usize,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let hot = Hot::new(("chat-more", ix), 0, window, cx);
        let name = t(
            if open {
                k::DRAWER_SHOW_LESS
            } else {
                k::DRAWER_SHOW_MORE
            },
            cx,
        );
        ui::row()
            .child(
                hot.bind(ui::row())
                    .role(Role::Button)
                    .aria_label(name)
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_opened(
                            ix,
                            |open, searching| {
                                let state = if searching {
                                    &mut open.found
                                } else {
                                    &mut open.body
                                };
                                *state = !*state;
                            },
                            cx,
                        );
                    }))
                    .relative()
                    .mt(px(8.0))
                    .ml(px(-8.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(colors.border.opacity(hot.t))
                    .bg(colors.surface_hover.opacity(hot.t))
                    .child(label(
                        name,
                        12.0,
                        ui::SEMIBOLD,
                        mix(colors.secondary, colors.text, hot.t),
                    ))
                    .children(hot.outer_ring(6.0, cx)),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn page(
        &self,
        ix: usize,
        part: Part,
        line: &Inline,
        style: Style,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Page> {
        let make = |window: &Window, cx: &App| Page::plain(line, style, room, window, cx);
        self.keep(ix, part, room, make, window, cx)
    }

    /// 寬度沒有改變時沿用排好的結果。
    fn keep(
        &self,
        ix: usize,
        part: Part,
        room: f32,
        make: impl FnOnce(&Window, &App) -> Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Page> {
        let Some(chat) = &self.chat else {
            return Rc::default();
        };
        if let Some((width, page)) = chat.pages.borrow().made.get(&(ix, part))
            && *width == room
        {
            return page.clone();
        }
        let page = Rc::new(make(window, cx));
        let mut pages = chat.pages.borrow_mut();
        pages.made.insert((ix, part), (room, page.clone()));
        page
    }

    fn view(&self, ix: usize, part: Part, page: Rc<Page>, text: Hsla, _: &App) -> View {
        let (selection, slid) = match &self.chat {
            Some(chat) => {
                let mut pages = chat.pages.borrow_mut();
                let slid = pages.slid.entry((ix, part)).or_default().clone();
                (chat.selection.clone(), slid)
            }
            None => Default::default(),
        };
        View::new(page, ix * 3 + part.order(), selection, slid, Ink::new(text))
    }
}

impl Chat {
    /// 按著滑鼠拖到清單的上下緣時，繼續往那個方向捲動。
    fn follow_drag(&self, window: &mut Window, cx: &mut Context<Panel>) {
        /// 離邊緣多近開始捲動，以及一格畫面最多捲多少。
        const NEAR: f32 = 24.0;
        const MOST: f32 = 24.0;
        let top = self.list.logical_scroll_top();
        let scrolled = self.dragged_at.replace(Some(top)) != Some(top);
        let mut selection = self.selection.borrow_mut();
        selection.frame(scrolled);
        let Some(at) = selection.dragging() else {
            return;
        };
        let view = self.list.viewport_bounds();
        let above = f32::from(view.top() - at.y) + NEAR;
        let below = f32::from(at.y - view.bottom()) + NEAR;
        let by = if above > 0.0 {
            -above.min(NEAR + MOST) / 2.0
        } else if below > 0.0 && !ui::is_at_end(&self.list) {
            below.min(NEAR + MOST) / 2.0
        } else {
            return;
        };
        if by < 0.0 && top.item_ix == 0 && top.offset_in_item <= px(0.0) {
            return;
        }
        let list = self.list.clone();
        let panel = cx.weak_entity();
        window.on_next_frame(move |_, cx| {
            list.scroll_by(px(by));
            panel.update(cx, |_, cx| cx.notify()).ok();
        });
    }

    /// 剛按過的按鈕捲出畫面時，焦點交還給這裡。
    pub fn focus(&self) -> FocusHandle {
        self.title.clone()
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.state, State::Loading)
    }

    /// 依搜尋與選項決定要顯示哪些列。
    fn arrange(&mut self, to_top: bool) {
        let mut rows = vec![Row::Details];
        let mut shown = Vec::new();
        if let State::Ready(entries) = &self.state {
            for (ix, entry) in entries.iter().enumerate() {
                let visible = if self.query.is_empty() {
                    match entry.kind {
                        Kind::Message => true,
                        _ if matches!(entry.content, Content::Known(Known::SegmentMissing)) => true,
                        _ if self.shown.only_chat => false,
                        Kind::Tools => self.shown.tools,
                        Kind::Reasoning => self.shown.reasoning,
                        Kind::System => self.shown.system,
                        Kind::Usage => true,
                    }
                } else {
                    matches!(&entry.content, Content::Message(message)
                        if chat::find(&message.search, &self.query).is_some())
                };
                if visible {
                    shown.push(Row::Entry(ix));
                }
            }
        }
        if shown.is_empty() || !self.query.is_empty() {
            rows.push(Row::Note);
        }
        rows.extend(shown);
        // 只切換選項時，盡量留在原本看到的那一則。
        let top = self.list.logical_scroll_top();
        let kept = self.rows.get(top.item_ix).copied();
        self.rows = rows;
        self.list.reset(self.rows.len());
        let at = kept
            .filter(|_| !to_top)
            .and_then(|kept| self.rows.iter().position(|row| *row == kept));
        self.list.scroll_to(match at {
            Some(item_ix) => ListOffset { item_ix, ..top },
            None => ListOffset::default(),
        });
    }

    fn note(&self, cx: &App) -> (SharedString, bool) {
        let found = self.rows.iter().filter(|row| matches!(row, Row::Entry(_)));
        let found = found.count();
        match &self.state {
            State::Loading => (t(k::DRAWER_LOADING, cx).into(), false),
            State::Failed(text, is_error) => (text.clone(), *is_error),
            State::Ready(_) if !self.query.is_empty() && found == 0 => {
                (t(k::DRAWER_SEARCH_NO_RESULTS, cx).into(), false)
            }
            State::Ready(_) if !self.query.is_empty() => {
                let count = format::number(found as u64);
                let text = m::drawer_search_results(i18n::lang(cx), count);
                (text.into(), false)
            }
            State::Ready(entries) if entries.is_empty() => {
                (t(k::DRAWER_NO_EVENTS, cx).into(), false)
            }
            State::Ready(_) => (t(k::DRAWER_NO_VISIBLE_MESSAGES, cx).into(), false),
        }
    }
}

fn title(target: &Target) -> SharedString {
    let name = if target.name.trim().is_empty() {
        &target.session.session_id
    } else {
        &target.name
    };
    // 連續的空白與換行合成一個，和瀏覽器相同。
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    ui::one_line(&name).into()
}

fn known_text(known: Known, cx: &App) -> &'static str {
    let name = match known {
        Known::Started => k::SESSION_STARTED,
        Known::Ended => k::SESSION_ENDED,
        Known::Compacted => k::SESSION_COMPACTION,
        Known::SegmentMissing => k::DRAWER_CODEX_SEGMENT_MISSING,
    };
    t(name, cx)
}

fn detail_name(name: Name) -> Key {
    match name {
        Name::Reasoning => k::DRAWER_REASONING_TEXT,
        Name::Instructions => k::DRAWER_SYSTEM_INSTRUCTIONS,
        Name::Developer => k::DRAWER_DEVELOPER_INSTRUCTIONS,
        Name::Compaction => k::SYSTEM_COMPACTION,
        Name::BetweenAgents => k::DRAWER_AGENT_CONTEXT,
        Name::System => k::SYSTEM_STATUS,
    }
}

/// 展開用的標題列，前面是三角形。
fn summary(
    id: impl Into<gpui_kit::ElementId>,
    name: &str,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<Div>> {
    let colors = palette(cx);
    let hot = Hot::new(id, 0, window, cx);
    let tint = summary_tint(&hot, cx);
    hot.bind(ui::row())
        .role(Role::Button)
        .aria_label(name.to_string())
        .aria_expanded(open)
        .relative()
        .h(px(35.1875))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(colors.surface_hover.opacity(hot.t))
        .children(hot.ring(6.0, cx))
        .child(ui::triangle(open, 19.1875, tint))
}

/// 滑鼠停在標題列上時，三角形與文字一起變亮。
fn summary_tint(hot: &Hot, cx: &App) -> Hsla {
    let colors = palette(cx);
    mix(colors.secondary, colors.text, hot.t)
}

/// 參數、輸出與推理文字的外框。放不下時在裡面捲動，右側留給捲軸。
fn code_box(
    (id, part): (usize, Part),
    view: View,
    height: f32,
    scroll: Option<&ScrollHandle>,
    cx: &App,
) -> AnyElement {
    let colors = palette(cx);
    let ground = colors.is(color(0x080b11, 1.0), color(0xeef3f7, 1.0));
    let content = div().p(px(12.0)).child(view);
    let body = div()
        .id(("output", id * 8 + part as usize))
        .h(px((height + 24.0).min(OUTPUT - 2.0)));
    let body = match scroll {
        Some(scroll) => body
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(scroll)
            .pr(px(GUTTER))
            .child(content),
        None => body.child(content),
    };
    let bar = scroll.map(|scroll| scrollbar("output-bar", scroll, true, cx));
    div()
        .id(("output-box", id * 8 + part as usize))
        .relative()
        .w_full()
        .rounded(px(8.0))
        .border_1()
        .border_color(colors.border)
        .bg(ground)
        .child(body)
        .children(bar)
        .into_any_element()
}

fn mono_line(text: &str) -> Inline {
    let look = crate::text::flow::Look {
        mono: true,
        ..Default::default()
    };
    Inline::plain(crate::text::markdown::visible(text), look)
}

fn output_text<'a>(text: &'a str, cx: &App) -> &'a str {
    if text.is_empty() {
        t(k::NO_RETURNED_DATA, cx)
    } else {
        text
    }
}

/// 訊息框最寬多少。
fn widest(message: &chat::Message, room: f32) -> f32 {
    if message.user {
        USER.min(room * if room <= 430.0 { 0.94 } else { 0.86 })
    } else {
        REPLY.min(room)
    }
}

fn small_badge(
    text: impl Into<SharedString>,
    weight: gpui_kit::FontWeight,
    tint: Hsla,
    cx: &App,
) -> Div {
    let colors = palette(cx);
    let text = label(text, 11.52, weight, tint);
    ui::row()
        .flex_none()
        .max_w_full()
        .h(px(text.tall(cx) + 6.0))
        .px(px(4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_2)
        .child(text.cut())
}

fn count_name(count: Count) -> Key {
    match count {
        Count::Input => k::INPUT_TOKENS_LABEL,
        Count::Output => k::OUTPUT_TOKENS_LABEL,
        Count::Reasoning => k::REASONING_TOKENS_LABEL,
        Count::CacheRead => k::CACHE_READ_LABEL,
        Count::CacheWrite => k::CACHE_WRITE_LABEL,
        Count::Total => k::TOTAL_TOKENS_LABEL,
    }
}

fn copy_width(name: &'static str, window: &Window, cx: &App) -> f32 {
    let split = name.find(|c: char| c.is_ascii()).unwrap_or(name.len());
    let (head, tail) = name.split_at(split);
    let head = label(head, 11.0, ui::SEMIBOLD, Hsla::default()).width(window, cx);
    head + mono(tail, 11.0, ui::SEMIBOLD, Hsla::default()).width(window, cx)
}

/// 「複製 Markdown」：中文是一般字型，英文是等寬字。
fn copy_label(name: &'static str, tint: Hsla) -> Div {
    let split = name.find(|c: char| c.is_ascii()).unwrap_or(name.len());
    let (head, tail) = name.split_at(split);
    ui::row()
        .children((!head.is_empty()).then(|| label(head, 11.0, ui::SEMIBOLD, tint)))
        .children((!tail.is_empty()).then(|| mono(tail, 11.0, ui::SEMIBOLD, tint).natural()))
}

/// 標題最多兩行，超過時加上「…」。
fn two_lines(name: &str, room: f32, tint: Hsla, window: &Window, cx: &App) -> Vec<Label> {
    let style = Style {
        size: 18.56,
        height: 24.125,
        keep: false,
        code: flow::CODE,
    };
    let look = crate::text::flow::Look {
        bold: true,
        ..Default::default()
    };
    let line = Inline::plain(name, look);
    let flow = crate::text::flow::flow(&line, room, 0.0, style, window, cx);
    let made = |text: &str| label(text.to_string(), 18.56, ui::BOLD, tint).height(24.125);
    let first = flow.rows.first().map(|row| &name[row.range.clone()]);
    let rest = flow.rows.get(1).map(|row| &name[row.range.start..]);
    let first = first.map(|text| made(text.trim_end()));
    first
        .into_iter()
        .chain(rest.map(|text| made(text).cut()))
        .collect()
}
