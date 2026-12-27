//! 用 gpui-kit 的底層繪圖功能畫的圖表。

pub mod agents;
mod frame;

use gpui_kit::{App, KeyBinding, actions};

actions!(chart, [Earlier, Later, Reset]);

const CONTEXT: &str = "Chart";

pub fn init(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("left", Earlier, context),
        KeyBinding::new("right", Later, context),
        KeyBinding::new("escape", Reset, context),
    ]);
}
