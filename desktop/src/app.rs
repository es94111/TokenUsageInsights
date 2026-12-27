//! 啟動流程。測試也呼叫 [`init`]，快捷鍵寫錯時會在測試中發現。

use crate::{chart, i18n, monthly, theme};
use gpui_kit::{Action, App, KeyBinding, Menu, MenuItem, actions, component::ThemeMode};

actions!(panel, [Quit]);

pub fn init(mode: ThemeMode, language: Option<i18n::Lang>, cx: &mut App) {
    gpui_kit::init(cx);
    theme::apply(mode, cx);
    i18n::init(language, cx);
    chart::init(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    let page = Some(monthly::CONTEXT);
    let keys = [
        bind("secondary-q", Quit, None, cx),
        bind("secondary-r", monthly::Reload, page, cx),
        bind("secondary-[", monthly::OlderMonth, page, cx),
        bind("secondary-]", monthly::NewerMonth, page, cx),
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
