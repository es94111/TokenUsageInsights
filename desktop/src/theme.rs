//! `DESIGN.md` 的顏色。

use gpui_kit::{
    App, Hsla,
    component::{Theme, ThemeMode},
    rgb, rgba,
};

/// 費用與未計價的提示色，淺色主題要較深才看得清楚。
pub fn gold(cx: &App) -> Hsla {
    let color = if Theme::global(cx).mode.is_dark() {
        0xfbbf24
    } else {
        0x92600a
    };
    rgb(color).into()
}

/// 要在 [`crate::i18n::init`] 之前呼叫，語言會決定字型。
pub fn apply(mode: ThemeMode, cx: &mut App) {
    Theme::change(mode, None, cx);
    let dark = mode.is_dark();
    Theme::update(cx, |theme| {
        let pick = |on_dark: u32, on_light: u32| -> Hsla {
            rgb(if dark { on_dark } else { on_light }).into()
        };
        theme.background = pick(0x07090d, 0xf6f8fb);
        theme.group_box = pick(0x0d1118, 0xffffff);
        theme.foreground = pick(0xf4f7fb, 0x172033);
        theme.muted_foreground = pick(0x94a3b8, 0x475569);
        theme.primary = pick(0x00d2e0, 0x00737c);
        theme.ring = theme.primary;
        theme.table_head_foreground = pick(0xc8d2df, 0x475569);
        theme.border = if dark {
            rgba(0xdbe4ee1c).into()
        } else {
            rgb(0xd8dee8).into()
        };
        theme.table = theme.group_box;
        theme.table_head = pick(0x111722, 0xeef2f7);
        theme.table_row_border = theme.border;
        theme.font_size = gpui_kit::px(14.0);
    });
}
