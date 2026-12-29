//! 固定在上方的標題列。

use super::{Click, GUTTER, Panel, is_narrow, margin, popup::Which, spin};
use crate::{
    agents,
    i18n::{k, t, t_agent},
    select,
    theme::{color, mix, palette},
    ui::{self, Hot, icon, label},
};
use gpui_kit::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, canvas, deferred,
    div, point, prelude::FluentBuilder as _, px,
};

/// 視窗越窄標題越小，和原版的 `clamp()` 相同。
fn title_size(window: &Window) -> f32 {
    (f32::from(window.viewport_size().width) * 0.021).clamp(20.0, 28.0)
}

fn above(window: &Window) -> f32 {
    if is_narrow(window) { 16.0 } else { 20.0 }
}

/// 上方留白、標題、4、說明 21、下 16、框線 1。
pub fn height(window: &Window) -> f32 {
    above(window) + title_size(window) * 1.15 + 4.0 + 21.0 + 16.0 + 1.0
}

/// 右側兩顆按鈕的上緣。視窗不夠寬時和標題的上緣對齊。
pub fn button_top(window: &Window) -> f32 {
    let lower = if f32::from(window.viewport_size().width) > 1180.0 {
        (title_size(window) * 1.15 + 25.0) / 2.0 - 21.0
    } else {
        0.0
    };
    above(window) + lower
}

impl Panel {
    pub(super) fn header(
        &self,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let size = title_size(window);
        let agent = &self.wanted.agent;
        let title: SharedString = self
            .wanted
            .period
            .text()
            .unwrap_or_else(|| t(k::SELECT_DATE_PROMPT, cx).into())
            .into();
        let description = t_agent(k::HEADER_DESCRIPTION, agent, cx);
        let parts = agents::marked(agent, description);
        let parts = parts.into_iter().map(|(text, marked)| {
            if marked {
                label(
                    text,
                    14.0,
                    ui::SEMIBOLD,
                    agents::text_color(agent, colors.dark),
                )
            } else {
                label(text, 14.0, ui::REGULAR, colors.secondary)
            }
            .height(21.0)
            .cut()
        });
        // 收合側欄後，標題要讓出展開按鈕的位置。
        let hidden = self.collapsed || is_narrow(window);
        let shift = if hidden { 42.0 } else { 0.0 };
        ui::stops(div(), ui::Stop::Header)
            .absolute()
            .top_0()
            .left_0()
            .right(px(GUTTER))
            .h(px(height))
            .flex()
            .justify_between()
            .items_start()
            .gap(px(16.0))
            .pt(px(above(window)))
            .pb(px(16.0))
            .px(px(margin(window)))
            .border_b_1()
            .border_color(colors.border)
            .bg(colors.header)
            .occlude()
            .child(self.grounds[2].enter(&Default::default(), 0.0))
            .child(
                ui::column()
                    .flex_1()
                    .min_w_0()
                    .pl(px(shift))
                    .gap(px(4.0))
                    .child(
                        ui::row()
                            .id("period")
                            .test_support()
                            .role(Role::Heading)
                            .aria_label(title.clone())
                            .gap(px(8.0))
                            .child(
                                label(title, size, ui::BOLD, colors.text)
                                    .spacing(size * -0.02)
                                    .height(size * 1.15),
                            )
                            .when(self.is_busy(), |row| {
                                row.child(spin(icon("refresh", 17.6, colors.accent), 900))
                            }),
                    )
                    .child(ui::row().max_w(px(588.0)).children(parts)),
            )
            .child(
                ui::row()
                    .mt(px(button_top(window) - above(window)))
                    .gap(px(10.0))
                    .child(square(
                        "search",
                        "search-header",
                        t(k::GLOBAL_SEARCH_BTN_TITLE, cx),
                        Box::new(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
                        window,
                        cx,
                    ))
                    .child(square(
                        "more",
                        "more",
                        t(k::HEADER_MORE_BTN_TITLE, cx),
                        Box::new(
                            cx.listener(|this, _, window, cx| this.open(Which::Menu, window, cx)),
                        ),
                        window,
                        cx,
                    )),
            )
            .child(select::leave())
    }
}

/// 42×42 的圖示按鈕，滑過時下方出現說明。
fn square(
    id: &'static str,
    glyph: &'static str,
    name: &'static str,
    click: Click,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let colors = palette(cx);
    let hot = Hot::new(id, 180, window, cx);
    let tint = mix(colors.text, colors.accent, hot.t);
    hot.bind(div())
        .role(Role::Button)
        .aria_label(name)
        .on_click(click)
        .relative()
        .top(px(-hot.lift()))
        .size(px(42.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(mix(colors.border, colors.accent, hot.t))
        .bg(mix(colors.surface_1, colors.surface_hover, hot.t))
        .active(|style| style.top(px(0.0)))
        .child(icon(glyph, 20.0, tint))
        .children(hot.outer_ring(8.0, cx))
        // 和原版一樣，用鍵盤移到按鈕時也要顯示。
        .when(hot.t > 0.0 || hot.focused, |button| {
            let shown = if hot.focused { 1.0 } else { hot.t };
            button.child(tooltip(name, shown, cx))
        })
}

/// 標題列按鈕的說明：下方 8，由下往上移入 4。小三角形和原版一樣疊在上緣裡面。
fn tooltip(text: &'static str, t: f32, cx: &App) -> impl IntoElement + use<> {
    let colors = palette(cx);
    let ground = color(0x111827, if colors.dark { 1.0 } else { 0.9 }).opacity(t);
    let shade = colors
        .is(color(0x000000, 0.85), color(0x111827, 0.9))
        .opacity(t);
    let arrow = canvas(
        |_, _, _| {},
        move |area, _, window, _| {
            let mut path = gpui_kit::PathBuilder::fill();
            path.move_to(area.origin + point(px(0.0), area.size.height));
            path.line_to(area.origin + point(area.size.width / 2.0, px(0.0)));
            path.line_to(area.origin + point(area.size.width, area.size.height));
            if let Ok(path) = path.build() {
                window.paint_path(path, shade);
            }
        },
    )
    .absolute()
    .top(px(-1.0))
    .left(gpui_kit::relative(0.5))
    .ml(px(-6.0))
    .w(px(12.0))
    .h(px(6.0));
    let bubble = ui::row()
        .relative()
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(color(0xffffff, 0.12 * t))
        .bg(ground)
        .shadow(colors.floating())
        .child(label(text, 12.0, ui::MEDIUM, color(0xf8fafc, t)))
        .child(arrow);
    // 靠近視窗邊緣，用自己的寬度置中後再由視窗範圍修正。
    deferred(
        div()
            .absolute()
            .top(px(49.0 + 4.0 * (1.0 - t)))
            .left(px(-200.0))
            .w(px(440.0))
            .flex()
            .justify_center()
            .child(bubble),
    )
    .with_priority(2)
}
