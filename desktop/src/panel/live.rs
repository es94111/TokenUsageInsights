//! 自動刷新：每隔幾秒重讀今天，過了 UTC 午夜就換到新的一天。

use super::{Kind, Panel, popup::Which};
use crate::{
    calc::time,
    i18n::{self, k, m, t},
    report::Period,
    select,
    theme::{color, mix, palette},
    ui::{self, Hot, icon, label},
};
use chrono::NaiveDate;
use gpui_kit::{
    Context, Div, IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, px,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Live {
    running: Option<Running>,
    failed: bool,
    /// 開啟或上次跨日時的日期。
    day: Option<NaiveDate>,
}

struct Running {
    /// 上一次刷新的時間。
    since: Instant,
    _task: Task<()>,
}

impl Live {
    pub fn is_on(&self) -> bool {
        self.running.is_some()
    }

    /// 這一次的讀取有沒有成功，顯示在狀態那一行。
    pub fn finished(&mut self, ok: bool) {
        self.failed = !ok;
    }
}

impl Panel {
    pub(super) fn start_live(&mut self, cx: &mut Context<Self>) {
        let every = Duration::from_secs(self.settings.every.into());
        let task = cx.spawn(async move |this, cx| {
            // 進度條每 0.1 秒移動一次，時間到了就刷新。
            loop {
                let tick = cx.background_executor().timer(Duration::from_millis(100));
                tick.await;
                let alive = this.update(cx, |this, cx| {
                    let selecting = this.is_selecting();
                    let now = cx.background_executor().now();
                    // 正在拖曳選取文字時先不刷新，放開後馬上補上。
                    let running = this.live.running.as_mut().filter(|_| !selecting);
                    if let Some(running) = running.filter(|live| now - live.since >= every) {
                        running.since = now;
                        this.refresh_live(cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        self.live = Live {
            running: Some(Running {
                since: cx.background_executor().now(),
                _task: task,
            }),
            failed: false,
            day: Some(time::today()),
        };
        cx.notify();
    }

    /// 離開日報時自動關閉。
    pub(super) fn stop_live(&mut self, cx: &mut Context<Self>) {
        if self.live.is_on() {
            self.live = Live::default();
            self.save(|settings| settings.live = false);
            cx.notify();
        }
    }

    fn toggle_live(&mut self, cx: &mut Context<Self>) {
        if self.live.is_on() {
            self.stop_live(cx);
            self.notify(Kind::Info, t(k::LIVE_REFRESH_DISABLED, cx), cx);
            return;
        }
        self.save(|settings| settings.live = true);
        self.start_live(cx);
        self.show_period(Period::Day(Some(time::today())), cx);
        self.notify(Kind::Done, t(k::LIVE_REFRESH_ENABLED, cx), cx);
    }

    pub(super) fn set_every(&mut self, every: u32, cx: &mut Context<Self>) {
        self.save(|settings| settings.every = every);
        if self.live.is_on() {
            self.start_live(cx);
        }
    }

    fn refresh_live(&mut self, cx: &mut Context<Self>) {
        // 上一次還沒讀完就不再排隊，資料庫很大時才不會一直取消重來。
        if self.is_loading() {
            return;
        }
        let today = Period::Day(Some(time::today()));
        if self.wanted.period == today {
            self.fetch(cx);
            return;
        }
        // 讀取失敗時也會停在別的日期，日期真的改變才是跨日。
        if self.live.day.replace(time::today()) != Some(time::today()) {
            let date = today.text().unwrap_or_default();
            let text = format!("{}{date}", t(k::DETECTED_NEW_DAY, cx));
            self.notify(Kind::Info, text, cx);
        }
        self.show_period(today, cx);
    }

    pub(super) fn live_box(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let on = self.live.is_on();
        let name = t(k::LIVE_REFRESH, cx);
        let hot = Hot::new("live", 0, window, cx);
        let ease = gpui_kit::base::Transition::new(Duration::from_millis(300));
        let goal = if on { 1.0 } else { 0.0 };
        let slide = gpui_kit::base::transition("live-knob", goal, ease, window, cx);
        let track = mix(color(0xffffff, 0.1), colors.red, slide);
        let knob = mix(colors.text, color(0x080a11, 1.0), slide);
        let switch = hot
            .bind(div())
            .role(Role::Switch)
            .aria_label(name)
            .aria_toggled(on.into())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_live(cx)))
            .relative()
            .w(px(44.0))
            .h(px(22.0))
            .rounded(px(11.0))
            .border_1()
            .border_color(colors.border)
            .bg(track)
            .child(
                div()
                    .absolute()
                    .top(px(3.0))
                    .left(px(3.0 + 22.0 * slide))
                    .size(px(14.0))
                    .rounded_full()
                    .bg(knob),
            )
            .children(hot.outer_ring(11.0, cx));
        // 外圍 3 寬的光暈。圓形的陰影會被畫成方形，所以疊兩個圓。
        let dot = div()
            .relative()
            .size(px(8.0))
            .child(
                div()
                    .absolute()
                    .top(px(-3.0))
                    .left(px(-3.0))
                    .size(px(14.0))
                    .rounded_full()
                    .bg(colors.red.alpha(0.18)),
            )
            .child(div().absolute().size(px(8.0)).rounded_full().bg(colors.red));
        ui::column()
            .mt(px(8.0))
            .p(px(12.0))
            .gap(px(8.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_1)
            .child(
                ui::row()
                    .justify_between()
                    .child(ui::row().gap(px(8.0)).child(dot).child(label(
                        name,
                        12.0,
                        ui::MEDIUM,
                        colors.secondary,
                    )))
                    .child(switch),
            )
            .children(
                (self.live.running.as_ref())
                    .map(|running| self.live_settings(running, window, cx).into_any_element()),
            )
    }

    fn live_settings(&self, running: &Running, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let every = self.settings.every;
        let passed = (cx.background_executor().now() - running.since).as_secs_f32();
        let passed = (passed / every as f32).min(1.0);
        let left = (every as f32 * (1.0 - passed)).ceil().max(0.0);
        let status = if self.live.failed {
            t(k::STATUS_FAILED, cx).to_string()
        } else {
            m::status_monitoring(i18n::lang(cx), left as u32)
        };
        let hot = Hot::new("live-every", 180, window, cx);
        let name = t(k::REFRESH_INTERVAL, cx);
        let shown = format!("{every} {}", t(k::SECONDS, cx));
        let edge = mix(colors.border, colors.border_strong, hot.t);
        let picker = hot
            .bind(ui::row())
            .role(Role::ComboBox)
            .aria_label(format!("{name} {shown}"))
            .on_click(cx.listener(|this, _, window, cx| this.open(Which::Every, window, cx)))
            .relative()
            .w(px(61.0))
            .h(px(40.0))
            .pl(px(10.0))
            .pr(px(3.0))
            .justify_between()
            .rounded(px(8.0))
            .border_1()
            .border_color(if hot.focused { colors.accent } else { edge })
            .bg(mix(colors.select, colors.select_hover, hot.t))
            .child(label(shown, 11.0, ui::REGULAR, colors.text))
            .child(icon("chevron-down", 11.0, colors.text))
            .child(ui::remember(self.boxes[Which::Every as usize].clone()))
            .children(hot.outer_ring(8.0, cx));
        ui::column()
            .pt(px(8.0))
            .gap(px(8.0))
            .border_t_1()
            .border_dashed()
            .border_color(colors.border)
            .child(
                ui::row()
                    .justify_between()
                    .child(label(name, 12.0, ui::REGULAR, colors.secondary))
                    .child(picker),
            )
            .child(
                ui::column()
                    .mt(px(-4.0))
                    .gap(px(6.0))
                    .child(
                        // 每秒都會改變，不能選取。
                        ui::row()
                            .child(select::solid())
                            .h(px(16.0))
                            .gap(px(6.0))
                            .child(div().size(px(8.0)).rounded_full().bg(colors.red))
                            .child(label(status, 11.0, ui::REGULAR, colors.secondary).cut()),
                    )
                    .child(
                        div()
                            .h(px(3.0))
                            .rounded(px(1.5))
                            .bg(colors.is(color(0xffffff, 0.05), color(0x0f172a, 0.06)))
                            .when(passed > 0.0, |track| {
                                track.child(
                                    div()
                                        .h_full()
                                        .w(gpui_kit::relative(passed))
                                        .rounded(px(1.5))
                                        .bg(colors.red),
                                )
                            }),
                    ),
            )
    }
}
