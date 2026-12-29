//! 啟動流程。測試也呼叫 [`init`]，快捷鍵寫錯時會在測試中發現。

use crate::{
    assets, chart, i18n, panel,
    panel::{chat, popup, search, sheet},
    settings::Settings,
    theme,
};
use gpui_kit::{Action, App, KeyBinding, Menu, MenuItem, actions, component::ThemeMode};

actions!(app, [Quit]);

pub fn init(settings: &Settings, cx: &mut App) {
    gpui_kit::init(cx);
    assets::load_fonts(cx);
    let mode = if settings.dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    theme::apply(mode, cx);
    i18n::init(settings.lang(), cx);
    chart::init(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    let (page, list) = (Some(panel::CONTEXT), Some(popup::CONTEXT));
    // 搜尋框裡的按鍵屬於文字。
    let talk = Some("Chat && !Input");
    let (dialog, field) = (Some("Sheet && !Input"), Some("Sheet > Input"));
    let (find, words) = (Some(search::CONTEXT), Some("Finder > Input"));
    let keys = [
        bind("secondary-q", Quit, None, cx),
        bind("secondary-r", panel::Reload, page, cx),
        bind("secondary-[", panel::Older, page, cx),
        bind("secondary-]", panel::Newer, page, cx),
        bind("secondary-b", panel::ToggleSidebar, page, cx),
        bind("secondary-k", panel::Search, page, cx),
        bind("secondary-c", panel::CopyText, page, cx),
        bind("secondary-shift-c", panel::CopyLink, page, cx),
        bind("secondary-shift-o", panel::OpenLink, page, cx),
        bind("up", panel::LineUp, page, cx),
        bind("down", panel::LineDown, page, cx),
        bind("pageup", panel::PageUp, page, cx),
        bind("pagedown", panel::PageDown, page, cx),
        bind("home", panel::Top, page, cx),
        bind("end", panel::Bottom, page, cx),
        bind("space", panel::SpaceDown, page, cx),
        bind("shift-space", panel::SpaceUp, page, cx),
        bind("escape", popup::Close, page, cx),
        bind("up", popup::Previous, list, cx),
        bind("down", popup::Next, list, cx),
        bind("home", popup::First, list, cx),
        bind("end", popup::Last, list, cx),
        bind("enter", popup::Confirm, list, cx),
        bind("space", popup::Confirm, list, cx),
        bind("escape", popup::Close, list, cx),
        bind("tab", popup::Close, list, cx),
        bind("shift-tab", popup::Close, list, cx),
        bind("escape", chat::Close, talk, cx),
        bind("tab", chat::Walk, Some(chat::CONTEXT), cx),
        bind("shift-tab", chat::WalkBack, Some(chat::CONTEXT), cx),
        bind("secondary-f", chat::Find, talk, cx),
        bind("secondary-c", chat::Copy, talk, cx),
        bind("secondary-a", chat::SelectAll, talk, cx),
        bind("up", chat::ScrollUp, talk, cx),
        bind("down", chat::ScrollDown, talk, cx),
        bind("pageup", chat::PageUp, talk, cx),
        bind("pagedown", chat::PageDown, talk, cx),
        bind("home", chat::Top, talk, cx),
        bind("end", chat::Bottom, talk, cx),
        // 方向鍵在搜尋框裡也是選結果。
        bind("up", search::Previous, find, cx),
        bind("down", search::Next, find, cx),
        bind("up", search::Previous, words, cx),
        bind("down", search::Next, words, cx),
        bind("escape", search::Close, find, cx),
        bind("tab", search::Walk, find, cx),
        bind("shift-tab", search::WalkBack, find, cx),
        bind("tab", search::Walk, words, cx),
        bind("shift-tab", search::WalkBack, words, cx),
        bind("escape", sheet::Close, dialog, cx),
        bind("secondary-c", sheet::Copy, dialog, cx),
        bind("up", sheet::LineUp, dialog, cx),
        bind("down", sheet::LineDown, dialog, cx),
        bind("pageup", sheet::PageUp, dialog, cx),
        bind("pagedown", sheet::PageDown, dialog, cx),
        bind("home", sheet::Top, dialog, cx),
        bind("end", sheet::Bottom, dialog, cx),
        // 游標在搜尋框裡時，上下鍵也是捲動清單。
        bind("up", sheet::LineUp, field, cx),
        bind("down", sheet::LineDown, field, cx),
        bind("pageup", sheet::PageUp, field, cx),
        bind("pagedown", sheet::PageDown, field, cx),
        bind("escape", popup::Close, Some(popup::DATES), cx),
        bind("tab", popup::Close, Some(popup::DATES), cx),
        bind("shift-tab", popup::Close, Some(popup::DATES), cx),
    ];
    // 選單建立時就會讀取快捷鍵，所以要先綁定。
    cx.bind_keys(keys);
    cx.set_menus(vec![Menu {
        name: i18n::t(i18n::k::BRAND_TITLE, cx).into(),
        items: vec![MenuItem::action("Quit", Quit)],
        disabled: false,
    }]);
}

/// `KeyBinding::new` 不認得 `secondary-`（macOS 的 ⌘、其他系統的 Ctrl）。
fn bind(keys: &str, action: impl Action, context: Option<&str>, cx: &App) -> KeyBinding {
    let context = context.map(|name| {
        gpui_kit::KeyBindingContextPredicate::parse(name)
            .expect("快捷鍵範圍的寫法不正確")
            .into()
    });
    KeyBinding::load(keys, Box::new(action), context, false, None, cx).expect("快捷鍵的寫法不正確")
}
