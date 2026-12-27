//! 更多選單，以及月份、電腦、語言的下拉清單。

use super::{GUTTER, MARGIN, Panel, header, scrollbar};
use crate::{
    agents,
    i18n::{self, Key, Lang, k, t},
    report::Query,
    theme::{Palette, mix, palette},
    ui::{self, Hot, icon, label},
};
use gpui_kit::{
    AnyElement, App, Context, Div, FocusHandle, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, actions,
    base::ObservedElement, deferred, div, prelude::FluentBuilder as _, px,
};
use token_usage_insights::sync::DeviceScope;

actions!(popup, [Previous, Next, First, Last, Confirm, Close]);

pub const CONTEXT: &str = "Popup";
const REPOSITORY: &str = "https://github.com/doggy8088/TokenUsageInsights";

pub(super) struct Popup {
    pub kind: Which,
    /// 鍵盤選到的項目。
    active: Option<usize>,
    focus: FocusHandle,
    /// 關閉後把焦點還給原本的元件。
    before: Option<FocusHandle>,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Which {
    Menu,
    Month,
    Device,
    Language,
}

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Sync,
    Export,
    Import,
    History,
    Theme,
    Prices,
    Setup,
    Repository,
}

impl Item {
    /// 圖示、大小與名稱。
    fn look(self, dark: bool) -> (&'static str, f32, Key) {
        match self {
            Self::Sync => ("refresh", 16.3, k::HEADER_MENU_SYNC_DB),
            Self::Export => ("export", 17.0, k::BTN_EXPORT_DAY_TITLE),
            Self::Import => ("import", 17.0, k::BTN_IMPORT_DAY_TITLE),
            Self::History => ("history", 17.0, k::BTN_IMPORT_HISTORY_TITLE),
            Self::Theme if dark => ("theme-sun", 16.3, k::THEME_TOGGLE_TITLE_DARK),
            Self::Theme => ("theme-moon", 16.3, k::THEME_TOGGLE_TITLE_LIGHT),
            Self::Prices => ("cost", 16.3, k::BTN_PRICING_SHEET),
            Self::Setup => ("help", 16.3, k::SETUP_GUIDE_TITLE),
            Self::Repository => ("github", 16.3, k::GITHUB_REPO_TITLE),
        }
    }
}

impl Panel {
    pub(super) fn open(&mut self, kind: Which, window: &mut Window, cx: &mut Context<Self>) {
        let before = match self.popup.take() {
            Some(popup) => popup.before,
            None => window.focused(cx),
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let active = self.choices(kind, cx).iter().position(|choice| choice.1);
        let scroll = ScrollHandle::new();
        if let Some(active) = active {
            scroll.scroll_to_item(active);
        }
        self.popup = Some(Popup {
            kind,
            active,
            focus,
            before,
            scroll,
        });
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.take() {
            popup.before.unwrap_or(self.focus.clone()).focus(window, cx);
            cx.notify();
        }
    }

    fn items(&self) -> Vec<Item> {
        let mut items = vec![Item::Sync];
        if self.wanted.agent != agents::ALL {
            items.extend([Item::Export, Item::Import, Item::History]);
        }
        items.extend([Item::Theme, Item::Prices, Item::Setup, Item::Repository]);
        items
    }

    pub(super) fn months(&self) -> Vec<String> {
        let mut months = self
            .page
            .as_ref()
            .map_or(Vec::new(), |page| page.months.clone());
        if let Some(month) = &self.wanted.month
            && !months.contains(month)
        {
            months.push(month.clone());
            months.sort_by(|a, b| b.cmp(a));
        }
        months
    }

    /// 每台電腦的名稱與範圍，第一個是全部。
    pub(super) fn devices(&self, cx: &App) -> Vec<(SharedString, DeviceScope)> {
        let devices = self.page.as_ref().map_or(&[][..], |page| &page.devices);
        let own = t(k::DEVICE_LOCAL_TAG, cx);
        let all = (t(k::DEVICE_FILTER_ALL, cx).into(), DeviceScope::All);
        let each = devices.iter().map(|device| {
            if device.is_local {
                (
                    format!("{}（{own}）", device.name).into(),
                    DeviceScope::Local,
                )
            } else {
                let scope = DeviceScope::Remote(device.id.clone());
                (ui::one_line(&device.name).into(), scope)
            }
        });
        std::iter::once(all).chain(each).collect()
    }

    fn choices(&self, kind: Which, cx: &App) -> Vec<(SharedString, bool)> {
        match kind {
            Which::Menu => Vec::new(),
            Which::Month => self
                .months()
                .into_iter()
                .map(|month| {
                    let chosen = self.wanted.month.as_ref() == Some(&month);
                    (month.into(), chosen)
                })
                .collect(),
            Which::Device => self
                .devices(cx)
                .into_iter()
                .map(|(name, scope)| (name, scope == self.wanted.device))
                .collect(),
            Which::Language => {
                let choice = i18n::choice(cx);
                std::iter::once((t(k::LANGUAGE_AUTO, cx).into(), choice.is_none()))
                    .chain(Lang::ALL.map(|lang| (lang.name().into(), choice == Some(lang))))
                    .collect()
            }
        }
    }

    fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.popup.as_ref().map(|popup| popup.kind) else {
            return;
        };
        match kind {
            Which::Menu => {
                let item = self.items().get(ix).copied();
                self.close(window, cx);
                match item {
                    Some(Item::Theme) => self.toggle_theme(cx),
                    Some(Item::Repository) => cx.open_url(REPOSITORY),
                    Some(_) => self.not_ready(cx),
                    None => {}
                }
            }
            Which::Month => {
                let month = self.months().get(ix).cloned();
                self.close(window, cx);
                if let Some(month) = month {
                    self.show_month(month, cx);
                }
            }
            Which::Device => {
                let device = self.devices(cx).get(ix).map(|device| device.1.clone());
                self.close(window, cx);
                if let Some(device) = device {
                    let query = Query {
                        device,
                        ..self.wanted.clone()
                    };
                    self.show(query, cx);
                }
            }
            Which::Language => {
                self.set_language(ix.checked_sub(1).map(|ix| Lang::ALL[ix]), cx);
                self.open(Which::Menu, window, cx);
            }
        }
    }

    fn count(&self, kind: Which, cx: &App) -> usize {
        match kind {
            Which::Menu => self.items().len(),
            _ => self.choices(kind, cx).len(),
        }
    }

    /// 上下鍵會循環。
    fn step_popup(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(kind) = self.popup.as_ref().map(|popup| popup.kind) else {
            return;
        };
        let count = self.count(kind, cx) as isize;
        let Some(popup) = self.popup.as_mut().filter(|_| count > 0) else {
            return;
        };
        let next = match popup.active {
            Some(ix) => (ix as isize + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        };
        popup.active = Some(next as usize);
        popup.scroll.scroll_to_item(next as usize);
        cx.notify();
    }

    fn jump_popup(&mut self, last: bool, cx: &mut Context<Self>) {
        if let Some(popup) = &mut self.popup {
            popup.active = None;
            self.step_popup(if last { -1 } else { 1 }, cx);
        }
    }

    pub(super) fn popups(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(popup) = &self.popup else {
            return Vec::new();
        };
        // 蓋住整個視窗，點外面只會關閉，不會同時按到底下的東西。
        let shade = div()
            .id("popup-shade")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close(window, cx)),
            );
        let keys = div()
            .key_context(CONTEXT)
            .track_focus(&popup.focus)
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step_popup(-1, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step_popup(1, cx)))
            .on_action(cx.listener(|this, _: &First, _, cx| this.jump_popup(false, cx)))
            .on_action(cx.listener(|this, _: &Last, _, cx| this.jump_popup(true, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                if let Some(ix) = this.popup.as_ref().and_then(|popup| popup.active) {
                    this.choose(ix, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Close, window, cx| {
                let inner =
                    (this.popup.as_ref()).is_some_and(|popup| popup.kind == Which::Language);
                if inner {
                    this.open(Which::Menu, window, cx);
                } else {
                    this.close(window, cx);
                }
            }));
        let mut panels = Vec::new();
        if matches!(popup.kind, Which::Menu | Which::Language) {
            panels.push(
                self.menu(popup, window, cx)
                    .absolute()
                    .top(px(header::button_top(window) + 42.0 + 8.0))
                    .right(px(MARGIN + GUTTER))
                    .into_any_element(),
            );
        }
        let place = match popup.kind {
            Which::Menu => None,
            Which::Month => Some(self.month_box.get()),
            Which::Device => Some(self.device_box.get()),
            Which::Language => Some(self.language_box.get()),
        };
        if let Some(place) = place {
            let room = f32::from(window.viewport_size().height);
            let origin = place.origin;
            let below = f32::from(origin.y + place.size.height) + 4.0;
            let list = self.list(popup, (room - below - 12.0).clamp(80.0, 330.0), window, cx);
            panels.push(
                list.absolute()
                    .top(px(below - self.strip(window)))
                    .left(origin.x)
                    .w(place.size.width.max(px(140.0)))
                    .into_any_element(),
            );
        }
        vec![
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .child(shade)
                    .child(keys.children(panels)),
            )
            .with_priority(3)
            .into_any_element(),
        ]
    }

    fn list(&self, popup: &Popup, height: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let choices = self.choices(popup.kind, cx);
        let active = popup.active;
        let rows: Vec<_> = choices
            .into_iter()
            .enumerate()
            .map(|(ix, (text, chosen))| {
                let hot = Hot::new(("choice", ix), 140, window, cx);
                let lit = hot.t.max(if active == Some(ix) { 1.0 } else { 0.0 });
                let tint = mix(colors.text, colors.accent, lit);
                hot.watch(ui::row())
                    .role(Role::ListBoxOption)
                    .aria_label(text.clone())
                    .aria_selected(chosen)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(ix, window, cx)))
                    .h(px(34.0))
                    .flex_none()
                    .px(px(10.0))
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .bg(colors.surface_hover.opacity(lit))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .child(label(text, 13.44, ui::MEDIUM, tint).cut()),
                    )
                    .when(chosen, |row| row.child(icon("check", 14.0, colors.accent)))
            })
            .collect();
        floating(&colors)
            .relative()
            .child(
                div()
                    .id("choices")
                    .role(Role::ListBox)
                    .max_h(px(height))
                    .overflow_y_scroll()
                    .track_scroll(&popup.scroll)
                    .flex()
                    .flex_col()
                    .p(px(6.0))
                    .gap(px(2.0))
                    .children(rows),
            )
            .child(scrollbar("choices-bar", &popup.scroll, true, cx))
    }

    fn menu(
        &self,
        popup: &Popup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let colors = palette(cx);
        let items = self.items();
        let split = |item: Item| items.iter().position(|other| *other == item).unwrap_or(0);
        let (theme, prices) = (split(Item::Theme), split(Item::Prices));
        let mut rows: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(ix, item)| {
                let lit = popup.active == Some(ix) && popup.kind == Which::Menu;
                self.menu_item(ix, *item, lit, window, cx)
                    .into_any_element()
            })
            .collect();
        let help = rows.split_off(prices);
        let looks = rows.split_off(theme);
        floating(&colors)
            .id("menu")
            .test_support()
            .role(Role::Menu)
            .w(px(272.0))
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(group(k::HEADER_MENU_GROUP_DATA, cx).children(rows))
            .child(divider(&colors))
            .child(
                group(k::HEADER_MENU_GROUP_PREFERENCES, cx)
                    .children(looks)
                    .child(self.language_row(window, cx)),
            )
            .child(divider(&colors))
            .child(group(k::HEADER_MENU_GROUP_HELP, cx).children(help))
    }

    fn menu_item(
        &self,
        ix: usize,
        item: Item,
        lit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let hot = Hot::new(("menu-item", ix), 140, window, cx);
        let lit = hot.t.max(if lit { 1.0 } else { 0.0 });
        let (glyph, side, name) = item.look(colors.dark);
        let name = t(name, cx);
        hot.watch(ui::row())
            .role(Role::MenuItem)
            .aria_label(name)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.choose(ix, window, cx)))
            .h(px(36.0))
            .px(px(10.0))
            .gap(px(10.0))
            .rounded(px(6.0))
            .bg(colors.surface_hover.opacity(lit))
            .child(glyph_box(icon(
                glyph,
                side,
                mix(colors.secondary, colors.accent, lit),
            )))
            .child(label(
                name,
                13.44,
                ui::MEDIUM,
                mix(colors.text, colors.accent, lit),
            ))
    }

    fn language_row(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let shown: SharedString = match i18n::choice(cx) {
            Some(lang) => lang.name().into(),
            None => t(k::LANGUAGE_AUTO, cx).into(),
        };
        let hot = Hot::new("language", 180, window, cx);
        let place = self.language_box.clone();
        ui::row()
            .h(px(44.0))
            .px(px(10.0))
            .justify_between()
            .child(
                ui::row()
                    .gap(px(10.0))
                    .child(glyph_box(icon("language", 17.0, colors.secondary)))
                    .child(label(
                        t(k::BTN_LANGUAGE, cx),
                        13.44,
                        ui::MEDIUM,
                        colors.text,
                    )),
            )
            .child(
                hot.bind(ui::row())
                    .role(Role::ComboBox)
                    .aria_label(format!("{}: {shown}", t(k::BTN_LANGUAGE, cx)))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open(Which::Language, window, cx)),
                    )
                    .relative()
                    .w(px(108.0))
                    .h(px(32.0))
                    .pl(px(12.0))
                    .pr(px(3.0))
                    .justify_between()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(mix(colors.border, colors.border_strong, hot.t))
                    .bg(mix(colors.select, colors.select_hover, hot.t))
                    .child(label(shown, 12.48, ui::MEDIUM, colors.text))
                    .child(icon("chevron-down", 12.0, colors.text))
                    .child(ui::remember(place))
                    .children(hot.ring(10.0, cx)),
            )
    }
}

fn floating(colors: &Palette) -> Div {
    div()
        .rounded(px(10.0))
        .border_1()
        .border_color(colors.border_strong)
        .bg(colors.drawer)
        .shadow(colors.floating())
        .occlude()
}

fn glyph_box(icon: impl IntoElement) -> Div {
    div()
        .size(px(18.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .child(icon)
}

fn group(name: Key, cx: &App) -> Div {
    let name = t(name, cx).to_uppercase();
    ui::column().gap(px(2.0)).child(
        ui::row()
            .h(px(26.0))
            .px(px(10.0))
            .pt(px(2.0))
            .child(label(name, 11.2, ui::BOLD, palette(cx).muted).spacing(0.56)),
    )
}

fn divider(colors: &Palette) -> Div {
    div().h(px(1.0)).my(px(4.0)).mx(px(6.0)).bg(colors.border)
}
