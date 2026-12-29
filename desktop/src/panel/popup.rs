//! 更多選單、月曆，以及月份、電腦、語言等下拉清單。

use super::{GUTTER, Panel, header, margin, scrollbar, search::When, spin};
use crate::{
    agents,
    i18n::{self, Key, Lang, k, t},
    report::{Page, Period, Query},
    settings::EVERY,
    theme::{Palette, mix, palette},
    ui::{self, Hot, icon, label},
};
use gpui_kit::{
    AnyElement, App, Context, Div, FocusHandle, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, actions,
    base::ObservedElement, component::calendar::Calendar, deferred, div,
    prelude::FluentBuilder as _, px,
};
use std::mem::discriminant;
use token_usage_insights::sync::DeviceScope;

actions!(popup, [Previous, Next, First, Last, Confirm, Close]);

pub const CONTEXT: &str = "Popup";
/// 月曆有自己的方向鍵，只需要能關閉。
pub const DATES: &str = "Dates";
const REPOSITORY: &str = "https://github.com/doggy8088/TokenUsageInsights";

pub(super) struct Popup {
    pub kind: Which,
    /// 鍵盤選到的項目。
    active: Option<usize>,
    /// 開啟時的目錄清單。自動更新換掉它時，選到的那一項才不會變成別的。
    folders: Vec<(String, String)>,
    focus: FocusHandle,
    /// 關閉後把焦點還給原本的元件。
    before: Option<FocusHandle>,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Which {
    Menu,
    Date,
    /// 區間的開始與結束。
    Start,
    End,
    /// 月份或年份。
    Period,
    Device,
    Language,
    /// 會話表格的工作目錄。
    Folder,
    /// 自動刷新的間隔。
    Every,
    /// 全域搜尋的 Agent、時間，以及自訂區間的開始與結束。
    Agent,
    When,
    From,
    To,
    /// 匯入檔案的目標 Agent。
    Target,
}

impl Which {
    pub const COUNT: usize = 14;

    pub fn is_calendar(self) -> bool {
        matches!(
            self,
            Self::Date | Self::Start | Self::End | Self::From | Self::To
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Sync,
    Cloud,
    Export,
    Import,
    History,
    CopyLink,
    OpenLink,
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
            Self::Cloud => ("cloud", 17.0, k::HEADER_MENU_CLOUD),
            Self::Export => ("export", 17.0, k::BTN_EXPORT_DAY_TITLE),
            Self::Import => ("import", 17.0, k::BTN_IMPORT_DAY_TITLE),
            Self::History => ("history", 17.0, k::BTN_IMPORT_HISTORY_TITLE),
            Self::CopyLink => ("link", 16.3, k::PANEL_COPY_LINK),
            Self::OpenLink => ("open-link", 16.3, k::PANEL_OPEN_LINK),
            Self::Theme if dark => ("theme-sun", 16.3, k::THEME_TOGGLE_TITLE_DARK),
            Self::Theme => ("theme-moon", 16.3, k::THEME_TOGGLE_TITLE_LIGHT),
            Self::Prices => ("cost", 16.3, k::BTN_PRICING_SHEET),
            Self::Setup => ("help", 16.3, k::SETUP_GUIDE_TITLE),
            Self::Repository => ("github", 16.3, k::GITHUB_REPO_TITLE),
        }
    }
}

/// 清單每一項的高度。
const ROW: f32 = 34.0;

impl Panel {
    pub(super) fn open(&mut self, kind: Which, window: &mut Window, cx: &mut Context<Self>) {
        let before = match self.popup.take() {
            Some(popup) => popup.before,
            None => window.focused(cx),
        };
        let focus = if kind.is_calendar() {
            self.prepare_calendar(kind, window, cx);
            self.day.calendar.read(cx).focus_handle.clone()
        } else {
            cx.focus_handle()
        };
        focus.focus(window, cx);
        let active = self.choices(kind, cx).iter().position(|choice| choice.1);
        let scroll = ScrollHandle::new();
        if let Some(active) = active {
            scroll.scroll_to_item(active);
        }
        self.popup = Some(Popup {
            kind,
            active,
            folders: self.day.folders.clone(),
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
        let mut items = vec![Item::Sync, Item::Cloud];
        if self.wanted.agent != agents::ALL {
            items.extend(self.can_export().then_some(Item::Export));
            items.extend([Item::Import, Item::History]);
        }
        items.extend([Item::CopyLink, Item::OpenLink]);
        items.extend([Item::Theme, Item::Prices, Item::Setup, Item::Repository]);
        items
    }

    /// 可以選的月份或年份。
    pub(super) fn periods(&self) -> Vec<String> {
        let same =
            |page: &&Page| discriminant(&page.query.period) == discriminant(&self.wanted.period);
        let page = self.page.as_ref().filter(same);
        // 記錄檔的日期不正確時會出現 `unknown`，不能選。
        let known = page.map_or(&[][..], |page| &page.known).iter();
        let usable = |period: &&String| period.starts_with(|c: char| c.is_ascii_digit());
        let mut periods: Vec<_> = known.filter(usable).cloned().collect();
        if let Some(period) = self.wanted.period.text()
            && !periods.contains(&period)
        {
            periods.push(period);
            periods.sort_by(|a, b| b.cmp(a));
        }
        periods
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

    /// 清單開著時維持開啟當時的內容。
    fn listed_folders(&self) -> &[(String, String)] {
        let open = self
            .popup
            .as_ref()
            .filter(|popup| popup.kind == Which::Folder);
        open.map_or(&self.day.folders, |popup| &popup.folders)
    }

    pub(super) fn choices(&self, kind: Which, cx: &App) -> Vec<(SharedString, bool)> {
        match kind {
            Which::Menu | Which::Date | Which::Start | Which::End | Which::From | Which::To => {
                Vec::new()
            }
            Which::Agent => {
                let chosen = &self.finder.agent;
                let all = t(k::ALL_AGENTS_LABEL, cx).into();
                std::iter::once((all, chosen == agents::ALL))
                    .chain(agents::ids().map(|id| (agents::name(id).into(), chosen == id)))
                    .collect()
            }
            Which::Target => {
                let import = self.import();
                let chosen = import.and_then(|import| import.target.as_deref());
                let none = t(k::IMPORT_TARGET_PLACEHOLDER, cx).into();
                std::iter::once((none, chosen.is_none()))
                    .chain(agents::ids().map(|id| (agents::name(id).into(), chosen == Some(id))))
                    .collect()
            }
            Which::When => When::ALL
                .map(|when| (t(when.name(), cx).into(), when == self.finder.when))
                .into(),
            Which::Folder => {
                let all = t(k::SESSION_CWD_FILTER_ALL, cx).into();
                let chosen = &self.day.folder;
                std::iter::once((all, chosen.is_none()))
                    .chain(self.listed_folders().iter().map(|(id, name)| {
                        let name = ui::one_line(name);
                        (name.into(), chosen.as_ref() == Some(id))
                    }))
                    .collect()
            }
            Which::Every => EVERY
                .map(|every| {
                    let name = format!("{every} {}", t(k::SECONDS, cx));
                    (name.into(), every == self.settings.every)
                })
                .into(),
            Which::Period => self
                .periods()
                .into_iter()
                .map(|month| {
                    let chosen = self.wanted.period.text().as_ref() == Some(&month);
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
                    Some(Item::CopyLink) => self.copy_link(cx),
                    Some(Item::OpenLink) => self.paste_link(cx),
                    Some(Item::Sync) => self.collect_now(cx),
                    Some(Item::Cloud) => self.open_cloud(window, cx),
                    Some(Item::Export) => self.export(window, cx),
                    Some(Item::Import) => self.choose_import(window, cx),
                    Some(Item::History) => self.open_history(window, cx),
                    Some(Item::Setup) => self.open_guide(window, cx),
                    Some(Item::Prices) => self.open_prices(window, cx),
                    Some(Item::Repository) => cx.open_url(REPOSITORY),
                    None => {}
                }
            }
            Which::Period => {
                let period = self.periods().get(ix).cloned();
                self.close(window, cx);
                if period.is_some() {
                    let period = if self.wanted.period.is_year() {
                        Period::Year(period)
                    } else {
                        Period::Month(period)
                    };
                    self.show_period(period, cx);
                }
            }
            Which::Date | Which::Start | Which::End | Which::From | Which::To => {}
            Which::Agent => {
                self.close(window, cx);
                let agent = ix.checked_sub(1).and_then(|ix| agents::ids().nth(ix));
                self.finder.agent = agent.unwrap_or(agents::ALL).into();
                self.search_again(cx);
            }
            Which::Target => {
                self.close(window, cx);
                let agent = ix.checked_sub(1).and_then(|ix| agents::ids().nth(ix));
                self.set_import_target(agent, cx);
            }
            Which::When => {
                self.close(window, cx);
                self.finder.when = When::ALL[ix];
                self.search_again(cx);
            }
            Which::Folder => {
                let folder = ix
                    .checked_sub(1)
                    .and_then(|ix| self.listed_folders().get(ix));
                let folder = folder.map(|(id, _)| id.clone());
                self.close(window, cx);
                self.choose_folder(folder, cx);
            }
            Which::Every => {
                self.close(window, cx);
                if let Some(every) = EVERY.get(ix) {
                    self.set_every(*every, cx);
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
        let items = self.items();
        // 選單分成三組，中間隔著分隔線；捲動時以整組為單位。
        let place = |ix: usize| match items.get(ix) {
            _ if kind != Which::Menu => ix,
            Some(Item::Theme) => 2,
            Some(Item::Prices | Item::Setup | Item::Repository) => 4,
            _ => 0,
        };
        let Some(popup) = self.popup.as_mut().filter(|_| count > 0) else {
            return;
        };
        let next = match popup.active {
            Some(ix) => (ix as isize + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        };
        popup.active = Some(next as usize);
        popup.scroll.scroll_to_item(place(next as usize));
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
        let covered = self.finder.open || self.sheet.is_some();
        // 蓋住整個視窗，點外面只會關閉，不會同時按到底下的東西。
        let shade = div()
            .id("popup-shade")
            .test_support()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close(window, cx)),
            );
        let dates = popup.kind.is_calendar();
        let keys = div()
            .key_context(if dates { DATES } else { CONTEXT })
            .when(!dates, |keys| keys.track_focus(&popup.focus))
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
                    .right(px(margin(window) + GUTTER))
                    .into_any_element(),
            );
        }
        let place = (popup.kind != Which::Menu).then(|| self.boxes[popup.kind as usize].get());
        if let Some(place) = place {
            let room = f32::from(window.viewport_size().height);
            let origin = place.origin;
            let below = f32::from(origin.y + place.size.height) + 4.0;
            let strip = self.strip(window);
            if dates {
                // 五週的月份高 251，每多一週高 32。下方放得下就放下方；放不下時放到欄位上方，不蓋住
                // 欄位。上下都放不下才靠著視窗下緣。
                let weeks = self.day.calendar.read(cx).days().len();
                let tall = 251.0 + 32.0 * (weeks as f32 - 5.0);
                let above = f32::from(origin.y) - 4.0 - tall;
                let top = if below + tall <= room {
                    below
                } else if above >= strip {
                    above
                } else {
                    (room - tall).max(strip)
                };
                // 全域搜尋的日期欄比較窄。
                let width = place.size.width.max(px(251.0));
                let most = window.viewport_size().width - width - px(12.0);
                let sheet = floating(&palette(cx)).child(
                    Calendar::new(&self.day.calendar)
                        .border_0()
                        .w(width - px(2.0)),
                );
                panels.push(
                    sheet
                        .absolute()
                        .top(px(top - strip))
                        .left(origin.x.min(most))
                        .into_any_element(),
                );
            } else {
                // 下方空間比較小時改成往上展開。
                let above = f32::from(origin.y) - strip - 4.0;
                let under = room - below;
                let up = under < 200.0 && above > under;
                let height = if up { above } else { under };
                let most_high = (height - 12.0).clamp(80.0, 330.0);
                let list = self.list(popup, most_high, window, cx);
                // 路徑很長時清單可以比欄位寬，否則每一項看起來都一樣。
                let screen = f32::from(window.viewport_size().width);
                let most = screen - f32::from(origin.x) - 24.0;
                let least = f32::from(place.size.width).max(96.0);
                let wide = self.widest_choice(popup.kind, window, cx);
                let list = list
                    .absolute()
                    .left(origin.x)
                    .w(px(wide.min(most).max(least)));
                // 外層沒有高度，不能從下緣定位，所以先算出清單有多高。
                let count = self.choices(popup.kind, cx).len() as f32;
                let rows = count * ROW + (count - 1.0).max(0.0) * 2.0 + 12.0;
                let top = if up {
                    f32::from(origin.y) - 4.0 - rows.min(most_high) - 2.0
                } else {
                    below
                };
                panels.push(list.top(px(top - strip)).into_any_element());
            }
        }
        vec![
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .child(shade)
                    .child(keys.children(panels)),
            )
            // 從對話框展開時要在它上面。
            .with_priority(if covered { 5 } else { 3 })
            .into_any_element(),
        ]
    }

    /// 最長的選項需要的寬度，包含左右內距與勾選記號。
    fn widest_choice(&self, kind: Which, window: &Window, cx: &App) -> f32 {
        let text = |text| label(text, 13.44, ui::MEDIUM, palette(cx).text);
        let choices = self.choices(kind, cx).into_iter();
        let widths = choices.map(|(name, _)| text(name).width(window, cx));
        widths.fold(0.0, f32::max) + 64.0
    }

    fn list(&self, popup: &Popup, height: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let kind = popup.kind;
        let choices = self.choices(kind, cx);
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
                    .when(kind == Which::Folder, |row| {
                        row.tooltip(ui::hint(text.clone()))
                    })
                    .aria_label(text.clone())
                    .aria_selected(chosen)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(ix, window, cx)))
                    .h(px(ROW))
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
                    .restrict_scroll_to_axis()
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
        let room = f32::from(window.viewport_size().height);
        let room = room - header::button_top(window) - 42.0 - 8.0 - self.strip(window) - 12.0;
        let help = rows.split_off(prices);
        let looks = rows.split_off(theme);
        let list = div()
            .id("menu-items")
            // 視窗很矮時可以捲動。
            .max_h(px(room.max(120.0)))
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .when(popup.kind == Which::Menu, |menu| {
                menu.track_scroll(&popup.scroll)
            })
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
            .child(group(k::HEADER_MENU_GROUP_HELP, cx).children(help));
        floating(&colors)
            .id("menu")
            .test_support()
            .role(Role::Menu)
            .relative()
            .w(px(272.0))
            .child(list)
            .when(popup.kind == Which::Menu, |menu| {
                menu.child(scrollbar("menu-bar", &popup.scroll, true, cx))
            })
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
        // 正在同步或開著選擇檔案的視窗時，這幾項要等做完才能再按。
        let writes = matches!(item, Item::Sync | Item::Export | Item::Import);
        let busy = writes && self.is_writing();
        let turning = item == Item::Sync && self.is_collecting();
        let lit = hot.t.max(if lit { 1.0 } else { 0.0 });
        let (glyph, side, name) = item.look(colors.dark);
        let name = t(name, cx);
        hot.watch(ui::row())
            .role(Role::MenuItem)
            .aria_label(name)
            .when(busy, |row| row.opacity(0.5).cursor_not_allowed())
            .when(!busy, |row| row.cursor_pointer())
            .on_click(cx.listener(move |this, _, window, cx| this.choose(ix, window, cx)))
            .h(px(36.0))
            .px(px(10.0))
            .gap(px(10.0))
            .rounded(px(6.0))
            .bg(colors.surface_hover.opacity(lit))
            .child(glyph_box({
                let glyph = icon(glyph, side, mix(colors.secondary, colors.accent, lit));
                if turning { spin(glyph, 900) } else { glyph }
            }))
            .child(
                label(
                    name,
                    13.44,
                    ui::MEDIUM,
                    mix(colors.text, colors.accent, lit),
                )
                .cut(),
            )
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
        let place = self.boxes[Which::Language as usize].clone();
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
                    .child(icon("chevron-down", 16.0, colors.text))
                    .child(ui::remember(place))
                    .children(hot.outer_ring(10.0, cx)),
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
    ui::column().flex_none().gap(px(2.0)).child(
        ui::row()
            .h(px(26.0))
            .px(px(10.0))
            .pt(px(2.0))
            .child(label(name, 11.2, ui::BOLD, palette(cx).muted).spacing(0.56)),
    )
}

fn divider(colors: &Palette) -> Div {
    div()
        .flex_none()
        .h(px(1.0))
        .my(px(4.0))
        .mx(px(6.0))
        .bg(colors.border)
}
