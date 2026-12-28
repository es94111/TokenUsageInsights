//! 費用標準：每個模型目前的官方價格，以及每一次改價。

use super::{
    GUTTER, Panel, scrollbar,
    sheet::{Kind as Open, SIDE, Sheet, TEXT, marked_up, tallest},
    table::{self, Columns, SIZE, head_label},
};
use crate::{
    calc::{
        format,
        prices::{self, Case, Kind, Row, Since, unit},
        time,
    },
    i18n::{self, k, m, t},
    text::{
        flow::{self, Inline, Style},
        markdown::visible,
    },
    theme::{color, mix, palette},
    ui::{self, Hot, Label, icon, mono},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    component::input::{Input, InputEvent, InputState},
    div, list,
    prelude::FluentBuilder as _,
    px,
};
use std::{cell::Cell, collections::HashSet, rc::Rc};
use token_usage_insights::pricing;

/// 內文一行與出處一行的高度。
const LINE: f32 = 16.4;
const SMALL: f32 = 14.8;
/// 每一格上下與左右的內距。
const PAD: (f32, f32) = (9.0, 10.0);

const STATUS: Style = Style {
    size: 12.8,
    height: 18.0,
    keep: false,
    code: flow::CODE,
};

pub(super) struct Prices {
    search: Entity<InputState>,
    /// 還沒讀到時是 `None`。
    rows: Option<Vec<Row>>,
    /// 核對時間與警告，第一行以外要特別醒目。
    status: Vec<Status>,
    /// 符合搜尋的列。
    shown: Vec<usize>,
    opened: HashSet<String>,
    list: ListState,
    /// 每一欄的寬度，語言改變時重算。
    widths: Cell<Option<[f32; 5]>>,
    _reading: Task<()>,
    _typed: Subscription,
}

enum Status {
    Checked(chrono::DateTime<chrono::Utc>),
    Failed(String),
    Warning(String),
}

impl Prices {
    pub fn relabel(&self) {
        self.widths.set(None);
        self.list.remeasure();
    }

    pub fn scroll(&self, to: impl Fn(f32, f32) -> f32) {
        let page = f32::from(self.list.viewport_bounds().size.height);
        let at = -f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        let most = f32::from(self.list.max_offset_for_scrollbar().y);
        let next = to(at, page).clamp(0.0, most.max(0.0));
        self.list.scroll_by(px(next - at));
    }

    fn filter(&mut self, query: &str) {
        let wanted = prices::plain(query);
        let rows = self.rows.iter().flatten().enumerate();
        let found = rows.filter(|(_, row)| prices::plain(&row.key).contains(&wanted));
        self.shown = found.map(|(ix, _)| ix).collect();
        self.list.reset(self.shown.len());
    }

    fn widths(&self, room: f32, window: &Window, cx: &App) -> [f32; 5] {
        if let Some(widths) = self.widths.get() {
            return widths;
        }
        let head = |name| head_label(t(name, cx), Hsla::default()).width(window, cx);
        let rows = self.rows.iter().flatten();
        let mut price = [k::PRICING_INPUT, k::PRICING_CACHED_INPUT, k::PRICING_OUTPUT].map(head);
        let mut notes: HashSet<String> = HashSet::new();
        for row in rows {
            if let Kind::Own(now) | Kind::Official { now, .. } = &row.kind {
                for (width, price) in price.iter_mut().zip(now) {
                    *width = width.max(table::text_width(&unit(*price)));
                }
            }
            notes.insert(note(row, cx));
        }
        let text = |text: String| mono(text, SIZE, ui::MEDIUM, Hsla::default()).width(window, cx);
        let notes = notes.into_iter().map(text).fold(0.0, f32::max) + 14.5;
        let [a, b, c] = price.map(|width| width + PAD.1 * 2.0 + 0.5);
        let last = head(k::PRICING_HISTORY).max(notes) + PAD.1 * 2.0 + 0.5;
        // 名稱至少留 200，放不下時改價說明會縮短。
        let last = last.min(room - a - b - c - 200.0);
        let widths = [room - a - b - c - last, a, b, c, last];
        if self.rows.is_some() {
            self.widths.set(Some(widths));
        }
        widths
    }
}

/// 最後一欄收合時的文字。
fn note(row: &Row, cx: &App) -> String {
    let language = i18n::lang(cx);
    match &row.kind {
        Kind::Own(_) | Kind::SameAs(_) => t(k::PRICING_OWN, cx).into(),
        Kind::Official { next, changes, .. } => match (next, changes) {
            (Some(next), _) => m::pricing_next(language, time::short_moment(*next, language)),
            (None, 0) => t(k::PRICING_DETAILS, cx).into(),
            (None, changes) => m::pricing_changes(language, format::number(*changes as u64)),
        },
    }
}

fn describe(case: &Case, cx: &App) -> String {
    let language = i18n::lang(cx);
    let mut parts = Vec::new();
    if case.fast {
        parts.push("Fast".to_string());
    }
    if case.long_prompt > 0 {
        let tokens = format::number(case.long_prompt);
        parts.push(m::pricing_long_prompt(language, tokens));
    }
    if !case.peak_hours.is_empty() {
        let hours = case
            .peak_hours
            .iter()
            .map(|(from, to)| format!("{from}–{to}"));
        let hours = hours.collect::<Vec<_>>().join(", ");
        parts.push(m::pricing_peak(language, hours));
    }
    if parts.is_empty() {
        parts.push(t(k::PRICING_STANDARD, cx).into());
    }
    parts.join(" · ")
}

impl Panel {
    pub(super) fn open_prices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| {
            let mut search = InputState::new(window, cx).clean_on_escape();
            search.set_placeholder(t(k::PRICING_SEARCH, cx), window, cx);
            search
        });
        let typed = cx.subscribe(&search, |this: &mut Self, search, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(prices) = this.prices()
            {
                prices.filter(&search.read(cx).value());
                cx.notify();
            }
        });
        let pending = cx.background_executor().spawn(async {
            let table = pricing::saved_price_table();
            let mut status = vec![Status::Checked(table.book.generated_at)];
            status.extend(table.update.error.clone().map(Status::Failed));
            status.extend(table.own.warnings.iter().cloned().map(Status::Warning));
            (table, status)
        });
        let reading = cx.spawn(async move |this, cx| {
            let (table, status) = pending.await;
            this.update(cx, |this, cx| {
                if let Some(prices) = this.prices() {
                    prices.rows = Some(prices::rows(&table, time::now()));
                    prices.status = status;
                    let query = prices.search.read(cx).value();
                    prices.filter(&query);
                    if let Some(sheet) = &this.sheet {
                        sheet.relabel();
                    }
                    cx.notify();
                }
            })
            .ok();
        });
        let prices = Prices {
            search: search.clone(),
            rows: None,
            status: Vec::new(),
            shown: Vec::new(),
            opened: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, px(300.0)).measure_all(),
            widths: Cell::default(),
            _reading: reading,
            _typed: typed,
        };
        self.open_sheet(Open::Prices(prices), window, cx);
        // 開啟後可以直接輸入要找的模型。
        search.update(cx, |search, cx| search.focus(window, cx));
    }

    fn prices(&mut self) -> Option<&mut Prices> {
        match &mut self.sheet.as_mut()?.kind {
            Open::Prices(prices) => Some(prices),
            _ => None,
        }
    }

    pub(super) fn prices_sheet(
        &self,
        sheet: &Sheet,
        prices: &Prices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let language = i18n::lang(cx);
        let width = (f32::from(window.viewport_size().width) * 0.9).min(760.0);
        let room = width - 2.0 - SIDE * 2.0;
        let intro = marked_up(t(k::PRICING_INTRO, cx));
        let intro = sheet.text(0, &intro, TEXT, room, colors.secondary, window, cx);
        let status = prices.status.iter().enumerate().map(|(ix, status)| {
            let (text, tint) = match status {
                Status::Checked(at) => {
                    let at = time::short_moment(*at, language);
                    (m::pricing_checked(language, at), colors.muted)
                }
                Status::Failed(reason) => {
                    let reason = super::reason(reason, language);
                    (m::pricing_update_failed(language, reason), colors.gold)
                }
                Status::Warning(text) => (text.clone(), colors.gold),
            };
            let line = Inline::plain(visible(&text), Default::default());
            sheet.text(ix + 1, &line, STATUS, room, tint, window, cx)
        });
        let status: Vec<_> = status.collect();
        let body = ui::column()
            .min_h_0()
            .px(px(SIDE))
            .py(px(SIDE))
            .child(intro)
            .child(
                ui::column()
                    .id("prices-status")
                    .flex_none()
                    .min_h(px(STATUS.height))
                    .mt(px(36.0))
                    .children(status),
            )
            .child(self.prices_search(prices, window, cx).mt(px(32.0)))
            .child(
                self.prices_table(prices, room, window, cx)
                    .mt(px(32.0))
                    .flex_1()
                    .min_h_0(),
            );
        let title = t(k::PRICING_SHEET_TITLE, cx).into();
        // 高度固定，篩選時對話框才不會忽大忽小。
        let size = (width, Some(tallest(window)));
        self.sheet_frame(sheet, title, size, None, body, window, cx)
    }

    fn prices_search(&self, prices: &Prices, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let input = prices.search.read(cx).presentation();
        let focused = input.focus_handle().is_focused(window);
        let empty = prices.search.read(cx).value().is_empty();
        let clear = Hot::new("prices-search-clear", 0, window, cx);
        let field = Input::new(&prices.search)
            .id("prices-search")
            .aria_label(t(k::PRICING_SEARCH, cx))
            .appearance(false)
            .focus_bordered(false)
            .px(px(0.0))
            .py(px(0.0))
            .h(px(24.0))
            .text_size(px(16.0))
            .line_height(px(20.0))
            .text_color(colors.text);
        ui::row()
            .relative()
            .flex_none()
            .h(px(38.0))
            .px(px(12.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_2)
            .child(div().flex_1().min_w_0().child(field))
            .when(!empty, |field| {
                field.child(
                    clear
                        .bind(ui::row())
                        .role(Role::Button)
                        .aria_label(t(k::DRAWER_SEARCH_CLEAR, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(search) = this.price_search() {
                                search.update(cx, |search, cx| {
                                    search.clean(window, cx);
                                    search.focus(window, cx);
                                });
                            }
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
            .when(focused, |field| field.child(ui::ring(6.0, cx).m(px(-1.0))))
    }

    fn price_search(&self) -> Option<Entity<InputState>> {
        match &self.sheet.as_ref()?.kind {
            super::sheet::Kind::Prices(prices) => Some(prices.search.clone()),
            _ => None,
        }
    }

    fn prices_table(
        &self,
        prices: &Prices,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let widths = prices.widths(room - 2.0 - GUTTER, window, cx);
        let columns = Rc::new(Columns::fixed(widths.to_vec()));
        let names = [
            k::PRICING_MODEL_NAME,
            k::PRICING_INPUT,
            k::PRICING_CACHED_INPUT,
            k::PRICING_OUTPUT,
            k::PRICING_HISTORY,
        ];
        let cells = names.into_iter().enumerate().map(|(ix, name)| {
            columns
                .cell(ix, PAD.1)
                .child(head_label(t(name, cx), colors.secondary).cut())
                .into_any_element()
        });
        let head = table::head(cells, cx);
        let empty = prices.shown.is_empty().then(|| {
            let text = if prices.rows.is_none() {
                k::PRICING_LOADING
            } else {
                k::PRICING_NO_MATCH
            };
            table::placeholder_in(t(text, cx), palette(cx).text, cx)
        });
        let panel = cx.entity();
        let rows = list(prices.list.clone(), move |ix, window, cx| {
            panel.update(cx, |panel, cx| panel.price_row(ix, &columns, window, cx))
        });
        ui::column()
            .relative()
            .rounded(px(6.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_1)
            .child(head)
            .child(
                div()
                    .id("prices-rows")
                    .test_support()
                    .role(Role::Table)
                    .aria_label(t(k::PRICING_SHEET_TITLE, cx))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(ui::enter(ui::Area::List(prices.list.clone())))
                    .children(empty)
                    .child(rows.size_full())
                    .child(ui::leave()),
            )
            .child(scrollbar("prices-bar", &prices.list, true, cx))
    }

    fn price_row(
        &self,
        ix: usize,
        columns: &Columns,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(Open::Prices(prices)) = self.sheet.as_ref().map(|sheet| &sheet.kind) else {
            return div().into_any_element();
        };
        let row = prices.shown.get(ix).zip(prices.rows.as_ref());
        let Some(row) = row.and_then(|(ix, rows)| rows.get(*ix)) else {
            return div().into_any_element();
        };
        let colors = palette(cx);
        let hot = Hot::new(("price-row", ix), 200, window, cx);
        // 名稱沒有折行、也沒有展開的列。
        let plain = PAD.0 * 2.0 + LINE + SMALL + 1.0;
        let open = prices.opened.contains(&row.key);
        let cell = |ix| columns.cell(ix, PAD.1).h(px(LINE));
        let price = |text: String| mono(text, SIZE, ui::MEDIUM, colors.text).height(LINE);
        let room = columns.width(0) - PAD.1 * 2.0;
        let name = match &row.kind {
            Kind::Own(_) | Kind::SameAs(_) => div()
                .flex()
                .max_w(px(room))
                .overflow_hidden()
                .child(table::badge(ui::one_line(&row.model), true, cx)),
            Kind::Official { platform, .. } => {
                let bold = Line::new(SIZE, ui::BOLD, LINE);
                ui::column()
                    .children(bold.wrap(&row.model, room, colors.text, window, cx))
                    .child(
                        mono(ui::one_line(platform), 11.84, ui::MEDIUM, colors.muted)
                            .height(SMALL)
                            .cut(),
                    )
            }
        };
        let now = match &row.kind {
            Kind::Own(now) | Kind::Official { now, .. } => ui::row()
                .children(
                    now.iter()
                        .enumerate()
                        .map(|(ix, value)| cell(ix + 1).child(price(unit(*value)))),
                )
                .into_any_element(),
            Kind::SameAs(model) => {
                let text = m::pricing_same_as(i18n::lang(cx), ui::one_line(model));
                let width: f32 = (1..=3).map(|ix| columns.width(ix)).sum();
                ui::row()
                    .w(px(width))
                    .px(px(PAD.1))
                    .child(price(text).cut())
                    .into_any_element()
            }
        };
        let note = note(row, cx);
        let last = match &row.kind {
            Kind::Official { .. } => {
                let more = Hot::new(("price-more", ix), 0, window, cx);
                let key = row.key.clone();
                let tint = mix(colors.accent, colors.text, more.t * 0.25);
                more.bind(ui::row())
                    .role(Role::Button)
                    .aria_label(format!("{}: {note}", row.model))
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(prices) = this.prices() {
                            if !prices.opened.remove(&key) {
                                prices.opened.insert(key.clone());
                            }
                            prices.list.remeasure_items(ix..ix + 1);
                            cx.notify();
                        }
                    }))
                    .relative()
                    .min_w_0()
                    .h(px(LINE))
                    .child(ui::triangle(open, LINE, tint))
                    .child(mono(note, SIZE, ui::MEDIUM, tint).height(LINE).cut())
                    .children(more.ring(2.0, cx))
                    .into_any_element()
            }
            _ => price(note).cut().into_any_element(),
        };
        let history = match &row.kind {
            Kind::Official { history, .. } if open => {
                let room = columns.total - columns.width(0) - PAD.1 * 2.0;
                let periods = history
                    .iter()
                    .map(|since| price_period(since, room, window, cx));
                Some(ui::column().px(px(PAD.1)).children(periods))
            }
            _ => None,
        };
        let spoken = match &row.kind {
            Kind::Own(now) | Kind::Official { now, .. } => {
                format!("{} · {}", row.model, now.map(unit).join(" / "))
            }
            Kind::SameAs(model) => format!("{} = {model}", row.model),
        };
        hot.watch(div())
            .role(Role::Row)
            .aria_label(spoken)
            .w(px(columns.total))
            .min_h(px(ui::slot(0.0, plain, ix)))
            .pt(px(PAD.0))
            .pb(px(PAD.0 - 0.5))
            .border_b_1()
            .border_color(colors.border)
            .bg(colors.surface_selected.opacity(hot.t))
            .child(
                div()
                    .flex()
                    .items_start()
                    .child(columns.cell(0, PAD.1).items_start().child(name))
                    .child(
                        ui::column()
                            .flex_1()
                            .min_w_0()
                            .child(div().flex().child(now).child(cell(4).child(last)))
                            .children(history),
                    ),
            )
            .into_any_element()
    }
}

/// 某段期間的價格：開始時間、每一種情況的單價，以及出處。
fn price_period(since: &Since, room: f32, window: &Window, cx: &App) -> Div {
    let colors = palette(cx);
    let tint = if since.active {
        colors.text
    } else {
        colors.muted
    };
    let language = i18n::lang(cx);
    let title = match since.from {
        Some(from) => m::pricing_since(language, time::short_moment(from, language)),
        None => t(k::PRICING_FROM_LAUNCH, cx).into(),
    };
    let line = Line::new(SIZE, ui::MEDIUM, LINE);
    let rates = since.rates.iter().flat_map(|(case, prices)| {
        let text = format!("{}: {}", describe(case, cx), prices.map(unit).join(" / "));
        line.wrap(&text, room, tint, window, cx)
    });
    let source = since.source.iter().flat_map(|source| {
        let small = Line::new(11.84, ui::MEDIUM, SMALL);
        small.wrap(source, room, colors.muted, window, cx)
    });
    ui::column()
        .mt(px(8.0))
        .child(mono(title, SIZE, ui::BOLD, tint).height(LINE))
        .children(rates)
        .children(source)
}

/// 等寬字的一種寫法；放不下時折成好幾行。
pub(super) struct Line {
    size: f32,
    weight: FontWeight,
    height: f32,
}

impl Line {
    pub fn new(size: f32, weight: FontWeight, height: f32) -> Self {
        Self {
            size,
            weight,
            height,
        }
    }

    pub fn wrap(&self, text: &str, room: f32, tint: Hsla, window: &Window, cx: &App) -> Vec<Label> {
        let style = Style {
            size: self.size,
            height: self.height,
            keep: false,
            code: flow::CODE,
        };
        let look = flow::Look {
            mono: true,
            bold: self.weight >= ui::SEMIBOLD,
            ..Default::default()
        };
        let text = visible(text);
        let line = Inline::plain(text.clone(), look);
        let flow = flow::flow(&line, room, 0.0, style, window, cx);
        let rows = flow.rows.iter().map(|row| {
            let text = text[row.range.clone()].trim_end().to_string();
            mono(text, self.size, self.weight, tint).height(self.height)
        });
        rows.collect()
    }
}
