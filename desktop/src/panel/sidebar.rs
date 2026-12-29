//! 側欄：Agent、期間、電腦、日期或月份，以及當日彙整。

use super::{Click, GUTTER, Kind, Panel, SIDEBAR, popup::Which, scrollbar, spin};
use crate::{
    agents,
    calc::{format, time},
    i18n::{self, Key, k, m, t},
    report::{self, Body, Period, is_all},
    select,
    theme::{color, mix, palette},
    ui::{self, Hot, Label, Place, icon, label, logo, mono},
};
use gpui_kit::{
    AnyElement, App, BoxShadow, Context, Div, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Transformation, Window, base::ObservedElement, deferred, div, point,
    prelude::FluentBuilder as _, px, radians,
};
use std::f32::consts::PI;
use token_usage_insights::{
    APP_BUILD_DATE, APP_VERSION,
    sync::{DeviceScope, auto::AutoSyncStatus, report::DeviceUsage},
};

const INNER: f32 = 251.0;

fn title(text: &str, cx: &App) -> Label {
    label(text.to_uppercase(), 10.88, ui::BOLD, palette(cx).muted)
        .spacing(0.65)
        .height(11.968)
}

/// 選取的 Agent 在淺色主題有一圈光暈。
///
/// 陰影會畫在整個元件底下，所以先墊一層側欄的底色，不讓它透進半透明的按鈕。
fn lifted(chosen: bool, dark: bool) -> Div {
    let base = div().rounded(px(6.0));
    if dark || !chosen {
        return base;
    }
    base.bg(color(0xffffff, 1.0)).shadow(vec![BoxShadow {
        color: color(0x0284c7, 0.15),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(4.0),
        spread_radius: px(0.0),
        inset: false,
    }])
}

impl Panel {
    pub(super) fn sidebar(
        &self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        if width <= 0.0 {
            return div();
        }
        let mut version = format!("v{APP_VERSION}");
        // 不是從 Git 建置時沒有日期。
        if !APP_BUILD_DATE.is_empty() {
            version += &format!(" ({})", APP_BUILD_DATE.replace('-', "/"));
        }
        ui::stops(div(), ui::Stop::Sidebar)
            .relative()
            .w(px(width))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .bg(colors.sidebar)
            .border_r_1()
            .border_color(colors.border)
            .child(
                ui::column()
                    .w(px(SIDEBAR - 1.0))
                    .h_full()
                    .pt(px(20.0))
                    .pb(px(20.0))
                    .gap(px(20.0))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("sidebar")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&self.side_scroll)
                                    .child(ui::enter(ui::Area::Page(self.side_scroll.clone(), 0.0)))
                                    .child(
                                        ui::column()
                                            .relative()
                                            .w(px(INNER + 16.0))
                                            .pl(px(16.0))
                                            .gap(px(20.0))
                                            .child(self.grounds[1].enter(&self.side_scroll, 0.0))
                                            .child(self.brand(cx))
                                            .child(self.agent_picker(window, cx))
                                            .child(self.period(window, cx))
                                            .children(self.device_picker(window, cx))
                                            .child(self.when_picker(window, cx))
                                            .children(self.summary(cx))
                                            .child(select::leave()),
                                    )
                                    .child(ui::leave()),
                            )
                            .child(scrollbar("sidebar-bar", &self.side_scroll, true, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .child(mono(version, 11.0, ui::MEDIUM, colors.muted).height(11.0)),
                    ),
            )
    }

    fn brand(&self, cx: &App) -> Div {
        let colors = palette(cx);
        ui::row()
            .h(px(51.0))
            .pb(px(16.0))
            .gap(px(12.0))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .size(px(34.0))
                    .p(px(2.0))
                    .child(logo(&self.wanted.agent, 30, cx).rounded(px(6.0))),
            )
            .child(label(t(k::BRAND_TITLE, cx), 17.28, ui::BOLD, colors.text).height(19.872))
    }

    /// 視窗很窄時蓋在內容上的側欄，以及底下的遮罩。`shown` 從 0 到 1。
    pub(super) fn drawer(
        &self,
        shown: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let colors = palette(cx);
        let shade = div()
            .id("drawer-shade")
            .test_support()
            .absolute()
            .inset_0()
            .occlude()
            .bg(color(0x000000, 0.55 * shown))
            .on_click(cx.listener(|this, _, window, cx| this.dismiss(window, cx)));
        let hot = Hot::new("drawer-close", 200, window, cx);
        let close = hot
            .bind(div())
            .role(Role::Button)
            .aria_label(t(k::SIDEBAR_TOGGLE_COLLAPSE, cx))
            .on_click(cx.listener(|this, _, window, cx| this.dismiss(window, cx)))
            .absolute()
            .top(px(21.0))
            .left(px(235.0))
            .size(px(32.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(mix(colors.border, colors.accent, hot.t))
            .bg(mix(colors.surface_2, colors.surface_hover, hot.t))
            .child(icon(
                "close",
                14.0,
                mix(colors.secondary, colors.accent, hot.t),
            ))
            .children(hot.outer_ring(16.0, cx));
        let sheet = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(SIDEBAR * (shown - 1.0)))
            .w(px(SIDEBAR))
            .occlude()
            // 側欄的底色有一點透明，墊一層才不會透出後面的文字。
            .bg(colors.app)
            .shadow(vec![BoxShadow {
                color: color(0x020810, 0.22),
                offset: point(px(6.0), px(0.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .child(self.sidebar(SIDEBAR, window, cx))
            .child(close);
        [shade.into_any_element(), sheet.into_any_element()]
    }

    /// 收合後留在標題列的左邊，所以不放在側欄裡。
    pub(super) fn sidebar_toggle(
        &self,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let collapsed = self.collapsed || narrow;
        let goal = if collapsed { 1.0 } else { 0.0 };
        let ease = gpui_kit::base::Transition::new(std::time::Duration::from_millis(300));
        let turn = gpui_kit::base::transition("toggle-turn", goal, ease, window, cx);
        let hot = Hot::new("sidebar-toggle", 180, window, cx);
        let name = t(
            if collapsed {
                k::SIDEBAR_TOGGLE_OPEN
            } else {
                k::SIDEBAR_TOGGLE_COLLAPSE
            },
            cx,
        );
        let glyph = icon(
            "chevron-left",
            16.8,
            mix(colors.muted, colors.accent, hot.t),
        )
        .with_transformation(Transformation::rotate(radians(PI * turn)))
        // 原版的圖示在按鈕中偏上 2，轉 180 度後變成偏下 2。
        .relative()
        .top(px(-2.0 + 4.0 * turn));
        let button = hot
            .bind(div())
            .role(Role::Button)
            .aria_label(name)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)))
            .absolute()
            .top(px(21.0 - hot.t))
            .left(px(236.0 + (16.0 - 236.0) * turn))
            .size(px(30.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(colors.surface_hover.opacity(hot.t))
            .active(|style| style.top(px(21.0)))
            .child(glyph)
            .children(hot.ring(6.0, cx));
        ui::stops(div(), ui::Stop::Toggle)
            .absolute()
            .top_0()
            .left_0()
            .child(button)
    }

    fn agent_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let all = is_all(&self.wanted.agent);
        let hot = Hot::new("agent-all", 250, window, cx);
        let lit = if all { 1.0 } else { hot.t };
        let mut ground = colors.accent.alpha(0.12);
        if all && !colors.dark {
            ground = mix(ground, color(0x0284c7, 0.18), hot.t);
        }
        let everything = hot
            .bind(ui::row())
            .role(Role::RadioButton)
            .aria_label(t(k::ALL_AGENTS_BADGE_TITLE, cx))
            .aria_toggled(all.into())
            .on_click(cx.listener(|this, _, _, cx| this.show_agent(agents::ALL, cx)))
            .relative()
            .h(px(44.0))
            .px(px(12.0))
            .gap(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(mix(colors.border, colors.accent.alpha(0.42), lit))
            .bg(mix(gpui_kit::transparent_black(), ground, lit))
            .child(icon("layers", 20.0, colors.accent))
            .child(label(
                t(k::ALL_AGENTS_LABEL, cx),
                12.8,
                ui::BOLD,
                mix(colors.secondary, colors.text, lit),
            ))
            .children(hot.outer_ring(6.0, cx));
        let everything = lifted(all, colors.dark).child(everything);
        let ids: Vec<_> = agents::ids().collect();
        let rows: Vec<_> = ids
            .chunks(4)
            .map(|ids| {
                let cells: Vec<_> = ids
                    .iter()
                    .map(|id| self.agent_cell(id, window, cx).into_any_element())
                    .collect();
                let empty = (ids.len()..4).map(|_| div().flex_1());
                div().flex().gap(px(8.0)).children(cells).children(empty)
            })
            .collect();
        ui::column()
            .pb(px(8.0))
            .gap(px(12.0))
            .child(title(t(k::SELECT_ASSISTANT_LABEL, cx), cx))
            .child(ui::column().gap(px(8.0)).child(everything).children(rows))
    }

    fn agent_cell(
        &self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let chosen = self.wanted.agent == id;
        let hot = Hot::new((ElementId::from("agent"), id), 250, window, cx);
        let lit = if chosen { 1.0 } else { hot.t };
        let name = agents::name(id);
        let shown = hot.on || hot.focused;
        let cell = hot
            .bind(div())
            .role(Role::RadioButton)
            .aria_label(name.clone())
            .aria_toggled(chosen.into())
            .on_click(cx.listener(move |this, _, _, cx| this.show_agent(id, cx)))
            .relative()
            .h(px(44.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .bg(colors.accent.alpha(0.12 * lit))
            .child(logo(id, 24, cx).rounded(px(6.0)))
            .children(hot.ring(6.0, cx))
            .when(shown, |cell| {
                cell.child(
                    deferred(
                        div()
                            .absolute()
                            .top(px(52.0))
                            .left(px(-60.0))
                            .w(px(176.75))
                            .flex()
                            .justify_center()
                            .child(
                                ui::row()
                                    .h(px(28.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(colors.border_strong)
                                    .bg(colors.surface_1.alpha(0.96))
                                    .shadow(colors.floating())
                                    .child(label(name, 11.52, ui::SEMIBOLD, colors.text)),
                            ),
                    )
                    .with_priority(1),
                )
            });
        lifted(chosen, colors.dark).flex_1().child(cell)
    }

    fn period(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let periods = [
            ("period-daily", k::TAB_DAILY),
            ("period-monthly", k::TAB_MONTHLY),
            ("period-yearly", k::TAB_YEARLY),
            ("period-range", k::TAB_RANGE),
        ];
        let buttons = periods.map(|(id, name)| {
            let chosen = id
                == match self.wanted.period {
                    Period::Day(_) => "period-daily",
                    Period::Month(_) => "period-monthly",
                    Period::Year(_) => "period-yearly",
                    Period::Range(..) => "period-range",
                };
            let hot = Hot::new(id, 0, window, cx);
            let name = t(name, cx);
            let (ground, tint) = if chosen {
                (colors.surface_selected, colors.accent)
            } else {
                (
                    colors.surface_hover.opacity(hot.t),
                    mix(colors.secondary, colors.text, hot.t),
                )
            };
            hot.bind(div())
                .role(Role::Button)
                .aria_label(name)
                .aria_toggled(chosen.into())
                .on_click(cx.listener(move |this, _, _, cx| match id {
                    _ if chosen => {}
                    // 切回日報時看今天，和原版相同。
                    "period-daily" => {
                        this.show_period(Period::Day(Some(time::today())), cx);
                    }
                    // 切回月報或年報時留在剛才看的月份或年份。
                    "period-monthly" => {
                        this.show_period(Period::Month(this.month.clone()), cx);
                    }
                    "period-yearly" => {
                        this.show_period(Period::Year(this.year.clone()), cx);
                    }
                    // 日期不正確時欄位會留著，這時回到本週。
                    _ => {
                        let (start, end) = this.range;
                        let range = Period::range(start, end).unwrap_or(Period::week(0));
                        this.show_period(range, cx);
                    }
                }))
                .relative()
                .flex_1()
                .h(px(44.0))
                .flex()
                .items_center()
                .justify_center()
                .pb(px(1.0))
                .rounded(px(6.0))
                .bg(ground)
                .child(label(name, 12.0, ui::SEMIBOLD, tint))
                .when(chosen, |button| {
                    button.child(
                        div()
                            .absolute()
                            .bottom(px(4.0))
                            .left(gpui_kit::relative(0.28))
                            .right(gpui_kit::relative(0.28))
                            .h(px(2.0))
                            .rounded(px(1.0))
                            .bg(colors.accent),
                    )
                })
                .children(hot.ring(6.0, cx))
        });
        div()
            .flex()
            .w(px(INNER))
            .h(px(52.0))
            .p(px(3.0))
            .gap(px(3.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_1)
            .children(buttons)
    }

    /// 有其他電腦的資料，或開啟自動同步時才出現；樣式沿用月份選單。
    fn device_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let page = self.page.as_ref()?;
        let sync = self.sync_status(page.sync.as_ref(), cx);
        if page.devices.is_empty() {
            let name = title(t(k::DEVICE_FILTER_TITLE, cx), cx);
            return sync.map(|sync| ui::column().gap(px(12.0)).child(name).child(sync));
        }
        let shown = self
            .devices(cx)
            .into_iter()
            .find(|device| device.1 == self.wanted.device)
            .map_or_else(|| t(k::DEVICE_UNKNOWN, cx).into(), |device| device.0);
        let picker = select(
            "device",
            shown,
            t(k::DEVICE_FILTER_TITLE, cx),
            self.boxes[Which::Device as usize].clone(),
            Box::new(cx.listener(|this, _, window, cx| this.open(Which::Device, window, cx))),
            window,
            cx,
        );
        let usage = page.body.as_ref().map_or(&[][..], Body::devices);
        let usage = if page.query.device == DeviceScope::All {
            usage
        } else {
            &[]
        };
        Some(
            ui::column()
                .gap(px(12.0))
                .child(title(t(k::DEVICE_FILTER_TITLE, cx), cx))
                .child(picker)
                .children(self.device_usage(usage, cx))
                .children(sync),
        )
    }

    /// 自動同步的結果。失敗時一定要看得到，否則會以為資料還在更新。
    fn sync_status(&self, status: Option<&AutoSyncStatus>, cx: &App) -> Option<AnyElement> {
        let status = status?;
        let colors = palette(cx);
        let language = i18n::lang(cx);
        let (text, tint) = match (&status.error, &status.last_success) {
            (Some(error), _) => {
                let error = super::cloud::why_failed(error, &status.causes, cx);
                (m::device_sync_failed(language, error), colors.red)
            }
            (None, Some(time)) => {
                let time = sync_time(time).unwrap_or_default();
                (m::device_sync_ok(language, time), colors.muted)
            }
            (None, None) => (t(k::DEVICE_SYNC_PENDING, cx).into(), colors.muted),
        };
        let line = div()
            .id("sync-status")
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .w_full()
            .text_size(px(11.0))
            .line_height(px(16.5))
            .child(super::notice::prose(&text, tint, cx));
        Some(line.into_any_element())
    }

    fn device_usage(&self, usage: &[DeviceUsage], cx: &App) -> Vec<Div> {
        let colors = palette(cx);
        let devices = self.page.as_ref().map_or(&[][..], |page| &page.devices);
        let total: u64 = usage.iter().map(|device| device.total_tokens).sum();
        let mut rows: Vec<_> = usage.iter().collect();
        rows.sort_by_key(|device| std::cmp::Reverse(device.total_tokens));
        rows.into_iter()
            .enumerate()
            .map(|(ix, usage)| {
                let known = devices.iter().find(|device| match &usage.device_id {
                    Some(id) => device.id == *id,
                    None => device.is_local,
                });
                let name = known.map_or_else(
                    || usage.device_id.clone().unwrap_or_default(),
                    |device| ui::one_line(&device.name),
                );
                let share = usage.total_tokens as f32 / total.max(1) as f32;
                let sessions = m::device_sessions(i18n::lang(cx), usage.total_sessions as u64);
                let (cost, estimated) = (usage.cost_usd, usage.estimated_cost_usd);
                let cost = super::table::Cost::new(cost, estimated, usage.unpriced_tokens, cx);
                let tokens = format::token(usage.total_tokens as f64);
                let stale = known
                    .and_then(|device| device.published_at.as_deref())
                    .and_then(|time| stale_since(time, cx));
                let faint = |text: String| label(text, 11.0, ui::REGULAR, colors.muted);
                let (id, amount) = (("device-cost", ix), faint(cost.text()));
                ui::column()
                    .gap(px(2.0))
                    .child(
                        ui::row()
                            .justify_between()
                            .gap(px(8.0))
                            .child(label(name, 12.0, ui::SEMIBOLD, colors.text).cut())
                            .child(label(tokens, 12.0, ui::REGULAR, colors.text)),
                    )
                    .child(
                        div().h(px(4.0)).rounded(px(2.0)).bg(colors.border).child(
                            div()
                                .h_full()
                                .w(gpui_kit::relative(share))
                                .rounded(px(2.0))
                                .bg(colors.accent),
                        ),
                    )
                    .child(
                        ui::row()
                            .flex_wrap()
                            .gap_x(px(3.0))
                            .child(cost.line(id, amount, 12.48, true, cx))
                            .child(faint(format!("· {sessions}")).cut()),
                    )
                    .children(stale.map(|text| label(text, 11.0, ui::REGULAR, colors.red).cut()))
            })
            .collect()
    }

    /// 日報下方的自動刷新與當日彙整。
    fn summary(&self, cx: &App) -> Option<Div> {
        self.wanted.period.is_day().then(|| {
            ui::column()
                .mb(px(14.0))
                .gap(px(12.0))
                .child(title(t(k::QUICK_STATS_TITLE, cx), cx))
                .child(self.quick_stats(cx))
        })
    }

    /// 日期、月份或年份：選單、前後切換與重新整理。
    fn when_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.wanted.period.is_range() {
            return self.range_picker(window, cx);
        }
        let (daily, yearly) = (self.wanted.period.is_day(), self.wanted.period.is_year());
        let locked = self.live.is_on();
        let (name, picker) = if daily {
            let name = t(k::SELECT_DATE, cx);
            let day = self.wanted.period.text();
            let field = self.date_box(Which::Date, name, day, locked, window, cx);
            (name, field.into_any_element())
        } else {
            let (id, name, nothing) = if yearly {
                ("year-select", k::SELECT_YEAR, k::NO_YEAR_LOGS)
            } else {
                ("month-select", k::SELECT_MONTH, k::NO_MONTH_LOGS)
            };
            let name = t(name, cx);
            let shown = match self.wanted.period.text() {
                Some(period) => period.into(),
                None if self.is_loading() => t(k::LOADING, cx).into(),
                // 讀取失敗不等於沒有資料。
                None if self.error.is_some() => "-".into(),
                None => t(nothing, cx).into(),
            };
            let open = cx.listener(|this, _, window, cx| this.open(Which::Period, window, cx));
            let place = self.boxes[Which::Period as usize].clone();
            let picker = select(id, shown, name, place, Box::new(open), window, cx);
            (name, picker.into_any_element())
        };
        let names = if daily {
            [k::PREV_DAY_BTN, k::TODAY_BTN, k::NEXT_DAY_BTN]
        } else if yearly {
            [k::PREV_YEAR_BTN, k::THIS_YEAR_BTN, k::NEXT_YEAR_BTN]
        } else {
            [k::PREV_MONTH_BTN, k::THIS_MONTH_BTN, k::NEXT_MONTH_BTN]
        };
        ui::column()
            .gap(px(if daily { 9.0 } else { 12.0 }))
            .child(title(name, cx))
            .child(
                ui::column()
                    .gap(px(7.0))
                    .child(picker)
                    .child(self.steps(names, locked, window, cx)),
            )
            .when(daily, |column| column.child(self.live_box(window, cx)))
    }

    /// 自訂區間：兩個日期、四個常用的範圍，以及整段平移。
    fn range_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let mut fields = Vec::new();
        for (kind, name, day) in [
            (Which::Start, k::RANGE_START_LABEL, self.range.0),
            (Which::End, k::RANGE_END_LABEL, self.range.1),
        ] {
            let name = t(name, cx);
            let field = self.date_box(kind, name, Some(day.to_string()), false, window, cx);
            fields.push(
                ui::column()
                    .gap(px(6.0))
                    .child(label(name, 12.0, ui::REGULAR, colors.secondary).height(17.0))
                    .child(field),
            );
        }
        let mut choices = Vec::new();
        for (id, name, period) in [
            ("this-week", k::RANGE_THIS_WEEK_BTN, Period::week(0)),
            ("last-week", k::RANGE_LAST_WEEK_BTN, Period::week(-1)),
            ("last-2w", k::RANGE_LAST_2W_BTN, Period::weeks(2)),
            ("last-4w", k::RANGE_LAST_4W_BTN, Period::weeks(4)),
        ] {
            let name = t(name, cx);
            let (face, tint) = side_button(id, name, false, window, cx);
            choices.push(
                face.w(px((INNER - 6.0) / 2.0))
                    .h(px(36.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_period(period.clone(), cx);
                    }))
                    .child(label(name, 12.5, ui::SEMIBOLD, tint).cut()),
            );
        }
        let names = [k::RANGE_PREV_BTN, k::RANGE_APPLY_BTN, k::RANGE_NEXT_BTN];
        ui::column()
            .gap(px(12.0))
            .child(title(t(k::SELECT_RANGE, cx), cx))
            .child(
                ui::column()
                    .gap(px(7.0))
                    .children(fields)
                    .child(ui::row().flex_wrap().gap(px(6.0)).children(choices))
                    .child(self.steps(names, false, window, cx)),
            )
    }

    /// 前後切換、中間的按鈕與重新整理。
    fn steps(
        &self,
        names: [Key; 3],
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let names = names.map(|name| t(name, cx));
        let (older, tint) = side_button("older", names[0], locked, window, cx);
        let older = older
            .flex_1()
            .tooltip(ui::hint(names[0].into()))
            .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx)))
            .child(icon("chevron-left", 16.0, tint));
        let (now, tint) = side_button("now", names[1], locked, window, cx);
        // 原版是 1 : 2 : 1，但各自先扣掉 7 的內距。
        let now = now
            .w(px(89.5))
            .on_click(cx.listener(|this, _, _, cx| this.show_now(cx)))
            .child(label(names[1], 12.5, ui::SEMIBOLD, tint));
        let (newer, tint) = side_button("newer", names[2], locked, window, cx);
        let newer = newer
            .flex_1()
            .tooltip(ui::hint(names[2].into()))
            .on_click(cx.listener(|this, _, _, cx| this.step(1, cx)))
            .child(icon("chevron-right", 16.0, tint));

        let hot = Hot::new("reload", 180, window, cx);
        let glyph = icon("refresh", 16.0, mix(colors.secondary, colors.accent, hot.t));
        let busy = self.is_busy() && self.quiet;
        let reload = hot
            .bind(div())
            .role(Role::Button)
            .aria_label(t(k::RELOAD_DATA, cx))
            .tooltip(ui::hint(t(k::RELOAD_DATA, cx).into()))
            .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
            .relative()
            .top(px(-hot.lift()))
            .w(px(38.0))
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .border_1()
            .border_color(mix(colors.border, colors.accent, hot.t))
            .bg(mix(colors.surface_1, colors.surface_hover, hot.t))
            .active(|style| style.top(px(0.0)))
            .child(if busy {
                spin(glyph, 1500).opacity(0.6)
            } else {
                glyph
            })
            .children(hot.outer_ring(8.0, cx));
        div()
            .flex()
            .w(px(INNER))
            .gap(px(6.0))
            .child(older)
            .child(now)
            .child(newer)
            .child(reload)
    }

    fn show_now(&mut self, cx: &mut Context<Self>) {
        // 自動刷新時本來就是今天。
        if self.live.is_on() {
            return;
        }
        let (name, period) = match self.wanted.period {
            Period::Day(_) => (k::TODAY_BTN, Period::Day(Some(time::today()))),
            Period::Month(_) => (k::THIS_MONTH_BTN, Period::Month(Some(report::this_month()))),
            Period::Year(_) => (k::THIS_YEAR_BTN, Period::Year(Some(report::this_year()))),
            // 中間的按鈕是「套用區間」。
            Period::Range(..) => {
                let (start, end) = self.range;
                self.set_range(start, end, cx);
                return;
            }
        };
        let text = format!("{} {}", t(name, cx), period.text().unwrap_or_default());
        self.show_period(period, cx);
        self.notify(Kind::Done, text, cx);
    }

    fn date_box(
        &self,
        kind: Which,
        name: &'static str,
        day: Option<String>,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let id = match kind {
            Which::Start => "range-start",
            Which::End => "range-end",
            _ => "date-select",
        };
        let hot = Hot::new(id, 180, window, cx);
        let shown = day.map_or_else(|| "----/--/--".into(), |day| day.replace('-', "/"));
        let lit = if locked { 0.0 } else { hot.t };
        let edge = if hot.focused && !locked {
            colors.accent
        } else {
            mix(colors.border, colors.border_strong, lit)
        };
        let face = if locked {
            hot.watch(ui::row()).opacity(0.6)
        } else {
            hot.bind(ui::row())
                .on_click(cx.listener(move |this, _, window, cx| this.open(kind, window, cx)))
        };
        face.role(Role::ComboBox)
            .aria_label(format!("{name}: {shown}"))
            .relative()
            .w(px(INNER))
            .h(px(40.0))
            .pl(px(13.0))
            .pr(px(12.0))
            .justify_between()
            .rounded(px(8.0))
            .border_1()
            .border_color(edge)
            .bg(mix(colors.select, colors.select_hover, lit))
            // 瀏覽器的日期欄在年、月、日兩側各有一點空間。
            .child(label(shown, 16.0, ui::MEDIUM, colors.text).spacing(0.4))
            .when(!locked, |field| {
                // 原版深色主題的圖示是黑色，幾乎看不到。
                let tint = colors.text.alpha(0.7 + 0.3 * lit);
                field.child(icon("calendar", 14.0, tint))
            })
            .child(ui::remember(self.boxes[kind as usize].clone()))
            .children(hot.outer_ring(8.0, cx))
    }
}

/// 側欄的按鈕與上面文字的顏色。
fn side_button(
    id: &'static str,
    name: &'static str,
    locked: bool,
    window: &mut Window,
    cx: &mut App,
) -> (ObservedElement<Stateful<Div>>, gpui_kit::Hsla) {
    let colors = palette(cx);
    let accent = colors.is(color(0x00d2e0, 0.18), color(0x0284c7, 0.18));
    let ground = colors.is(colors.surface_selected, color(0x0284c7, 0.08));
    let raised = colors.is(colors.surface_hover, color(0x0284c7, 0.12));
    let hot = Hot::new(id, 180, window, cx);
    let lit = if locked { 0.0 } else { hot.t };
    let tint = mix(colors.text, colors.accent, lit);
    let face = if locked {
        hot.watch(div()).opacity(0.5)
    } else {
        hot.bind(div())
    };
    let face = face
        .role(Role::Button)
        .aria_label(name)
        .relative()
        .top(px(if locked { 0.0 } else { -hot.lift() }))
        .h(px(40.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(mix(accent, colors.accent, lit))
        .bg(mix(ground, raised, lit))
        .active(|style| style.top(px(0.0)))
        .children(hot.outer_ring(8.0, cx));
    (face, tint)
}

/// 今天只寫時間，其他天加上日期。
fn sync_time(at: &str) -> Option<String> {
    let day = time::local(at, "%Y-%m-%d")?;
    let today = time::local(&time::now().to_rfc3339(), "%Y-%m-%d")?;
    let format = if day == today {
        "%H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    time::local(at, format)
}

/// 太久沒收到某一台的資料時要標示，否則舊數字看起來和最新的一樣。
fn stale_since(published: &str, cx: &App) -> Option<String> {
    let days = chrono::DateTime::parse_from_rfc3339(published)
        .map(|time| (time::now() - time.to_utc()).num_days())
        .ok()?;
    let time = sync_time(published)?;
    (days >= 3).then(|| m::device_last_published(i18n::lang(cx), time))
}

fn select(
    id: &'static str,
    shown: SharedString,
    name: &'static str,
    place: Place,
    open: Click,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let colors = palette(cx);
    let hot = Hot::new(id, 180, window, cx);
    let edge = if hot.focused {
        colors.accent
    } else {
        mix(colors.border, colors.border_strong, hot.t)
    };
    hot.bind(ui::row())
        .role(Role::ComboBox)
        .aria_label(format!("{name}: {shown}"))
        .on_click(open)
        .relative()
        .w(px(INNER))
        .h(px(46.0))
        .pl(px(16.0))
        .pr(px(16.0))
        .justify_between()
        .gap(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(edge)
        .bg(mix(colors.select, colors.select_hover, hot.t))
        .child(label(shown, 16.0, ui::MEDIUM, colors.text).cut())
        .child(icon("select-chevron", 16.0, colors.chart_text))
        .child(ui::remember(place))
        .when(hot.focused, |select| {
            select.child(
                div()
                    .absolute()
                    .top(px(-4.0))
                    .left(px(-4.0))
                    .right(px(-4.0))
                    .bottom(px(-4.0))
                    .rounded(px(11.0))
                    .border(px(3.0))
                    .border_color(colors.border_focus),
            )
        })
        .children(hot.outer_ring(8.0, cx))
}

const _: () = assert!(INNER + 32.0 + GUTTER + 1.0 == SIDEBAR);
