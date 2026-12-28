//! 圖例：置中，一行放不下就換行。點一下可以關閉或打開某一項。

use super::OnPick;
use crate::ui::{self, Hot, label};
use gpui_kit::{
    App, Hsla, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};
use std::{cell::Cell, rc::Rc};

pub struct Item {
    pub name: SharedString,
    pub fill: Hsla,
    pub stroke: Hsla,
    pub edge: f32,
    pub shown: bool,
}

/// `height` 會收到圖例實際的高度，繪圖區從它下面開始。
pub fn legend(
    id: &'static str,
    items: Vec<Item>,
    width: f32,
    height: Rc<Cell<f32>>,
    toggle: OnPick,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let text = crate::theme::palette(cx).chart_text;
    let items: Vec<_> = items
        .into_iter()
        .enumerate()
        .map(|(ix, item)| {
            let hot = Hot::new((id, ix), 0, window, cx);
            let toggle = toggle.clone();
            // 畫布的線以邊緣為中心，一半在外面。
            let out = px(-item.edge / 2.0);
            let symbol = div()
                .absolute()
                .top(out)
                .left(out)
                .right(out)
                .bottom(out)
                .bg(item.fill)
                .border(px(item.edge))
                .border_color(item.stroke);
            hot.bind(ui::row())
                .relative()
                .role(Role::Switch)
                .aria_label(item.name.clone())
                .aria_toggled(item.shown.into())
                .on_click(move |_, window, cx| toggle(ix, window, cx))
                .gap(px(6.0))
                .h(px(12.0))
                .child(
                    div()
                        .relative()
                        .w(px(width))
                        .h(px(12.0))
                        .flex_none()
                        .child(symbol),
                )
                .child(
                    label(item.name, 12.0, ui::REGULAR, text)
                        .height(12.0)
                        .strike(!item.shown),
                )
                .children(hot.ring(2.0, cx))
        })
        .collect();
    div()
        .relative()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap(px(10.0))
        .py(px(10.0))
        .child(
            canvas(
                move |bounds, _, _| height.set(bounds.size.height.into()),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .children(items)
}
