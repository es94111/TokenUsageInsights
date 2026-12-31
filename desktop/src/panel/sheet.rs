//! 置中的對話框：標題列、關閉、焦點，以及可以選取的說明文字。
//!
//! 費用標準、匯入、匯入紀錄、設定教學與多台電腦同步共用這個外框，內容各自放在自己的檔案。

use super::{Panel, cloud, guide, import, prices, scrollbar};
use crate::{
    i18n::{k, t},
    text::{
        flow::{Inline, Look, Style},
        markdown::visible,
        page::Page,
        view::{Ink, Selection, Shared, View},
    },
    theme::{color, mix, palette},
    ui::{self, Hot, icon, label},
};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, FocusHandle, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, actions,
    base::{FocusTrapElement as _, Transition, transition},
    component::input::Escape,
    deferred, div,
    prelude::FluentBuilder as _,
    px,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

actions!(
    sheet,
    [Close, Copy, LineUp, LineDown, PageUp, PageDown, Top, Bottom]
);

pub const CONTEXT: &str = "Sheet";
/// 內容左右的留白。
pub(super) const SIDE: f32 = 28.0;
const HEAD: f32 = 81.0;

/// 對話框裡的說明文字。
pub(super) const TEXT: Style = Style {
    size: 14.8,
    height: 25.9,
    keep: false,
    code: (13.0 / 14.8, 6.0),
};

/// 開著哪一個對話框，以及它的狀態。
pub(super) enum Kind {
    Prices(prices::Prices),
    Import(import::Import),
    History(import::History),
    Guide(guide::Guide),
    Cloud(Box<cloud::Cloud>),
}

pub(super) struct Sheet {
    pub kind: Kind,
    focus: FocusHandle,
    title: FocusHandle,
    /// 關閉後把焦點還給原本的元件。
    before: Option<FocusHandle>,
    /// 在外面按下、也在外面放開才關閉。
    outside: bool,
    scroll: ScrollHandle,
    selection: Shared,
    /// 排好的文字，寬度改變時才重排。
    pages: RefCell<HashMap<usize, (f32, Rc<Page>)>>,
    /// 太長的程式碼向左捲了多少。
    slid: RefCell<HashMap<usize, Slid>>,
}

type Slid = Rc<RefCell<Vec<f32>>>;

impl Sheet {
    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// 內容或介面語言改變了，文字要重排。
    pub fn relabel(&self) {
        self.pages.borrow_mut().clear();
        self.selection.borrow_mut().clear();
        if let Kind::Prices(prices) = &self.kind {
            prices.relabel();
        }
    }

    /// 換成另一頁內容：回到最上面，焦點回到標題。
    pub fn restart(&self, window: &mut Window, cx: &mut App) {
        self.relabel();
        self.slid.borrow_mut().clear();
        self.scroll.set_offset(Default::default());
        self.title.focus(window, cx);
    }

    fn page(&self, ix: usize, room: f32, make: impl FnOnce() -> Page) -> Rc<Page> {
        let mut pages = self.pages.borrow_mut();
        if let Some((width, page)) = pages.get(&ix)
            && *width == room
        {
            return page.clone();
        }
        let page = Rc::new(make());
        pages.insert(ix, (room, page.clone()));
        page
    }

    /// 不換行的程式碼，太長時可以左右捲動。
    #[allow(clippy::too_many_arguments)]
    pub fn wide(
        &self,
        ix: usize,
        line: &Inline,
        style: Style,
        room: f32,
        tint: Hsla,
        window: &Window,
        cx: &App,
    ) -> View {
        let page = self.page(ix, room, || Page::wide(line, style, room, window, cx));
        let slid = self.slid.borrow_mut().entry(ix).or_default().clone();
        View::new(page, ix, self.selection.clone(), slid, Ink::new(tint))
    }

    /// 一段可以選取的文字。`ix` 是它在對話框裡的先後。
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &self,
        ix: usize,
        line: &Inline,
        style: Style,
        room: f32,
        tint: Hsla,
        window: &Window,
        cx: &App,
    ) -> View {
        let page = self.page(ix, room, || Page::plain(line, style, room, window, cx));
        let ink = Ink {
            text: tint,
            strong: palette(cx).text,
        };
        View::new(page, ix, self.selection.clone(), Rc::default(), ink)
    }
}

/// `` ` `` 之間是程式碼，`**` 之間是粗體。
pub(super) fn marked_up(text: &str) -> Inline {
    let mut line = Inline::default();
    let mut bold = false;
    for (ix, part) in text.split("**").enumerate() {
        if ix > 0 {
            bold = !bold;
        }
        for (ix, piece) in part.split('`').enumerate() {
            let look = Look {
                bold,
                code: ix % 2 == 1,
                ..Look::default()
            };
            line.push(&visible(piece), look);
        }
    }
    line
}

impl Panel {
    pub(super) fn open_sheet(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let before = match self.sheet.take() {
            Some(sheet) => sheet.before,
            None => window.focused(cx),
        };
        self.popup = None;
        let sheet = Sheet {
            kind,
            focus: cx.focus_handle(),
            title: cx.focus_handle(),
            before,
            outside: false,
            scroll: ScrollHandle::new(),
            selection: Rc::new(RefCell::new(Selection::default())),
            pages: RefCell::default(),
            slid: RefCell::default(),
        };
        sheet.title.focus(window, cx);
        self.sheet = Some(sheet);
        cx.notify();
    }

    pub(super) fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sheet) = self.sheet.take() {
            let before = sheet.before.unwrap_or(self.focus.clone());
            before.focus(window, cx);
            cx.notify();
        }
    }

    fn copy_from_sheet(&mut self, cx: &mut Context<Self>) {
        let sheet = self.sheet.as_ref();
        if let Some(text) = sheet.and_then(|sheet| sheet.selection.borrow().text()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// 用鍵盤捲動內容；`to` 收到目前的位置與一頁的高度。
    fn scroll_sheet(&self, to: impl Fn(f32, f32) -> f32, cx: &mut Context<Self>) {
        let Some(sheet) = &self.sheet else { return };
        if let Kind::Prices(prices) = &sheet.kind {
            prices.scroll(to);
        } else {
            let page = f32::from(sheet.scroll.bounds().size.height);
            let most = f32::from(sheet.scroll.max_offset().y);
            let mut offset = sheet.scroll.offset();
            offset.y = px(-to(-f32::from(offset.y), page).clamp(0.0, most.max(0.0)));
            sheet.scroll.set_offset(offset);
        }
        cx.notify();
    }

    pub(super) fn sheet_layer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sheet = self.sheet.as_ref()?;
        let content = match &sheet.kind {
            Kind::Prices(prices) => self.prices_sheet(sheet, prices, window, cx),
            Kind::Import(import) => self.import_sheet(sheet, import, window, cx),
            Kind::History(history) => self.history_sheet(sheet, history, window, cx),
            Kind::Guide(guide) => self.guide_sheet(sheet, guide, window, cx),
            Kind::Cloud(cloud) => self.cloud_sheet(sheet, cloud, window, cx),
        };
        let born = window.use_keyed_state("sheet-born", cx, |_, _| false);
        let shown = *born.read(cx);
        if !shown {
            // 第一格先畫成透明，下一格才開始淡入。
            born.update(cx, |born, cx| {
                *born = true;
                cx.notify();
            });
        }
        let ease = gpui_kit::base::animation::cubic_bezier(0.4, 0.0, 0.2, 1.0);
        let fade = Transition::new(Duration::from_millis(300)).ease(ease);
        let goal = if shown { 1.0 } else { 0.0 };
        let shown = transition("sheet-fade", goal, fade, window, cx);
        let shade = div()
            .id("sheet-shade")
            .test_support()
            .absolute()
            .inset_0()
            .occlude()
            .bg(color(0x02060c, 0.68))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(sheet) = &mut this.sheet {
                        sheet.outside = true;
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    let sheet = this.sheet.as_mut();
                    if sheet.is_some_and(|sheet| std::mem::take(&mut sheet.outside)) {
                        this.close_sheet(window, cx);
                    }
                }),
            );
        let layer = div()
            .absolute()
            .inset_0()
            .opacity(shown)
            .flex()
            .items_center()
            .justify_center()
            .child(shade)
            .child(content);
        Some(deferred(layer).with_priority(4).into_any_element())
    }

    /// 對話框的外框。`height` 是固定的高度；沒有指定時依內容，放不下才捲動。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sheet_frame(
        &self,
        sheet: &Sheet,
        title: SharedString,
        (width, height): (f32, Option<f32>),
        above: Option<AnyElement>,
        body: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let screen = window.viewport_size().map(f32::from);
        let hot = Hot::new("sheet-close", 0, window, cx);
        let close = hot
            .bind(div())
            .role(Role::Button)
            .aria_label(t(k::CLOSE, cx))
            .on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx)))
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
        let focused = sheet.title.is_focused(window) && ui::by_keyboard(window);
        let heading = div()
            .id("sheet-title")
            .test_support()
            .role(Role::Heading)
            .aria_label(title.clone())
            .track_focus(&sheet.title)
            .relative()
            .flex()
            .max_w_full()
            .child(label(title.clone(), 20.0, ui::BOLD, colors.text).cut())
            .children(focused.then(|| ui::ring(2.0, cx)));
        let area = ui::column().id("sheet-body").relative().w_full().min_h_0();
        let body = if height.is_some() {
            area.flex_1().child(body.flex_1())
        } else {
            let content = div()
                .id("sheet-scroll")
                .w_full()
                .min_h_0()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&sheet.scroll)
                .child(ui::enter(ui::Area::Page(sheet.scroll.clone(), 0.0)))
                .child(body)
                .child(ui::leave());
            area.child(content)
                .child(scrollbar("sheet-bar", &sheet.scroll, true, cx))
        };
        super::modal(ui::column().id("sheet"))
            .test_support()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(sheet) = &mut this.sheet {
                        sheet.outside = false;
                    }
                }),
            )
            .w(px(width.min(screen.width * 0.9)))
            .when_some(height, |frame, height| frame.h(px(height)))
            .max_h(px(match &sheet.kind {
                Kind::Guide(_) | Kind::Cloud(_) => screen.height * 0.9,
                _ => tallest(window),
            }))
            .rounded(px(10.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.drawer)
            .key_context(CONTEXT)
            .role(Role::Dialog)
            .aria_label(title)
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close_sheet(window, cx)))
            // 搜尋框沒有文字可以清除時，Esc 會傳到這裡。
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_sheet(window, cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy_from_sheet(cx)))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| {
                this.scroll_sheet(|at, _| at - 40.0, cx);
            }))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| {
                this.scroll_sheet(|at, _| at + 40.0, cx);
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                this.scroll_sheet(|at, page| at - page * 0.9, cx);
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                this.scroll_sheet(|at, page| at + page * 0.9, cx);
            }))
            .on_action(cx.listener(|this, _: &Top, _, cx| this.scroll_sheet(|_, _| 0.0, cx)))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| {
                this.scroll_sheet(|_, _| f32::MAX, cx);
            }))
            .child(
                ui::row()
                    .flex_none()
                    .min_h(px(HEAD))
                    .px(px(SIDE))
                    .py(px(20.0))
                    .justify_between()
                    .rounded_t(px(9.0))
                    .border_b_1()
                    .border_color(colors.border)
                    .bg(colors.surface_1)
                    .child(
                        ui::column()
                            .flex_1()
                            .min_w_0()
                            .items_start()
                            .children(above)
                            .child(heading),
                    )
                    .child(close),
            )
            .child(body)
            .focus_trap("sheet", &sheet.focus)
            .into_any_element()
    }
}

/// 對話框最多多高。
pub(super) fn tallest(window: &Window) -> f32 {
    f32::from(window.viewport_size().height) * 0.85
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_keep_their_code_and_bold_words() {
        let line = marked_up("看 `config.yaml`，**不要`整檔`覆蓋**。");
        assert_eq!(line.text, "看 config.yaml，不要整檔覆蓋。");
        let looks: Vec<_> = (line.looks.iter())
            .map(|(length, look)| (*length, look.code, look.bold))
            .collect();
        assert_eq!(
            looks,
            [
                (4, false, false),
                (11, true, false),
                (3, false, false),
                (6, false, true),
                (6, true, true),
                (6, false, true),
                (3, false, false),
            ]
        );
    }
}
