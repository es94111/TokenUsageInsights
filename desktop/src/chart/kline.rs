//! 單日 Token K 線：每一根接在前一根上面，左右可以平移。

use super::{
    Align, CONTEXT, Drawn, Earlier, First, Last, Later, Reset, Tween, Type, ease_out_quart,
    frame::{Frame, Room, Scale, Side, curve},
    hover_color,
    pointer::{Pointer, Pose},
    tip::{Row, Tip},
};
use crate::{
    calc::{
        candles::{Candle, PERIODS, Slope, Use, View, averages, candles, range},
        format, time,
    },
    i18n::{self, k, m, t},
    select,
    theme::{Palette, color, mix, palette},
    ui::{self, Hot, Place, label, mono},
};
use chrono::NaiveDate;
use gpui_kit::{
    App, BorderStyle, Bounds, ClickEvent, ContentMask, Context, CursorStyle, DispatchPhase, Div,
    ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, Role,
    ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, canvas, component::live_region::LiveRegion, div, fill, point,
    prelude::FluentBuilder as _, px, quad, size,
};
use std::{cell::Cell, cmp::Ordering, rc::Rc};

const HEIGHT: f32 = 340.0;
/// 圖例上方與右側的留白。
const ABOVE: f32 = 16.0;
const AFTER: f32 = 8.0;
/// 滑桿的圓鈕。
const KNOB: f32 = 15.0;

pub struct Data {
    pub candles: Vec<Candle>,
    values: Vec<Option<f64>>,
    pub minutes: u32,
    /// 整天的坡度，不受平移影響。
    pub slope: Option<Slope>,
}

impl Data {
    pub fn new(uses: &[Use], minutes: u32, day: NaiveDate) -> Self {
        let candles = candles(uses, minutes, day, time::now());
        let values = averages(&candles);
        let slope = Slope::new(&values, minutes, 0, candles.len() - 1);
        Self {
            candles,
            values,
            minutes,
            slope,
        }
    }

    pub fn total(&self) -> u64 {
        self.candles.last().map_or(0, |candle| candle.close)
    }

    /// 有用量的根數、費用、其中推估的部分，以及沒有價格的 Token。
    pub fn sums(&self) -> (usize, f64, f64, u64) {
        let used = || self.candles.iter().map(|candle| candle.used);
        (
            used().filter(|used| used.total() > 0).count(),
            used().map(|used| used.cost).sum(),
            used().map(|used| used.estimated).sum(),
            used().map(|used| used.unpriced).sum(),
        )
    }
}

/// 只能推估的費用標示「推估」，只有一部分時是「含推估」。
pub fn guess(cost: f64, estimated: f64, cx: &App) -> Option<&'static str> {
    // 加總會有極小的誤差，差不到 0.01% 就視為全部。
    let name = if estimated >= cost * 0.9999 {
        k::ESTIMATED_ALL
    } else {
        k::ESTIMATED_SOME
    };
    (estimated > 0.0).then(|| t(name, cx))
}

/// 只有一部分沒有價格時，金額後面加上「+未計價」。
pub fn missing(cost: f64, unpriced: u64, cx: &App) -> Option<String> {
    (cost > 0.0 && unpriced > 0).then(|| format!("+{}", t(k::UNPRICED, cx)))
}

/// 沒有官方價格的用量不可以看起來像免費。
pub fn cost_label(cost: f64, unpriced: u64, cx: &App) -> String {
    if cost <= 0.0 && unpriced > 0 {
        t(k::UNPRICED, cx).to_string()
    } else {
        format::chart_cost(cost)
    }
}

pub fn interval(minutes: u32) -> String {
    if minutes < 60 {
        format!("{minutes}min")
    } else {
        format!("{}hr", minutes / 60)
    }
}

/// 按住滑鼠拖曳的起點。
#[derive(Clone, Copy)]
enum Drag {
    Chart(Pixels, usize),
    Slider,
}

pub struct Kline {
    day: NaiveDate,
    data: Rc<Data>,
    /// `None` 代表停在最新的位置，有新資料時會跟著移動。
    start: Option<usize>,
    pointer: Pointer<usize>,
    grow: Tween,
    legend: Rc<Cell<f32>>,
    frame: Drawn,
    drag: Option<Drag>,
    /// 觸控板還沒湊滿一格的距離。
    wheel: f32,
    track: Place,
    focus: FocusHandle,
    slider: FocusHandle,
}

impl Kline {
    pub fn new(day: NaiveDate, data: Data, cx: &mut Context<Self>) -> Self {
        Self {
            day,
            data: Rc::new(data),
            start: None,
            pointer: Pointer::new(cx),
            grow: Tween::new(180, cx),
            legend: Rc::new(Cell::new(35.0)),
            frame: Rc::default(),
            drag: None,
            wheel: 0.0,
            track: Default::default(),
            focus: cx.focus_handle().tab_stop(true),
            slider: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn data(&self) -> &Data {
        &self.data
    }

    /// 同一天、同樣的刻度時留在原本的位置，也不重播動畫。
    pub fn show(&mut self, day: NaiveDate, data: Data, cx: &mut Context<Self>) {
        if self.day != day || self.data.minutes != data.minutes {
            self.start = None;
            self.pointer.set(None, cx);
            self.grow = Tween::new(180, cx);
            // 重畫之前滑鼠還會用舊的版面換算位置，指到已經不存在的項目。
            self.frame.take();
        }
        self.day = day;
        self.data = Rc::new(data);
        cx.notify();
    }

    pub fn to_latest(&mut self, cx: &mut Context<Self>) {
        self.start = None;
        cx.notify();
    }

    fn view(&self) -> View {
        View::new(&self.data.candles, self.start)
    }

    fn pan_to(&mut self, start: usize, cx: &mut Context<Self>) {
        let last = self.view().last;
        let start = (start < last).then_some(start);
        if self.start != start {
            self.start = start;
            cx.notify();
        }
    }

    fn pan_by(&mut self, by: isize, cx: &mut Context<Self>) {
        self.pan_to(self.view().start.saturating_add_signed(by), cx);
    }

    fn point_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let slot = self.frame.borrow().as_ref().and_then(|(origin, frame)| {
            let at = at - *origin;
            frame.slot_at(point(at.x.into(), at.y.into()))
        });
        let ix = slot.map(|slot| slot + self.view().start);
        self.point_to(ix, cx);
    }

    fn point_to(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        let past = |ix: &usize| {
            let candle = self.data.candles.get(*ix);
            candle.is_some_and(|candle| !candle.future)
        };
        let ix = ix.filter(past);
        if self.pointer.set(ix, cx) {
            cx.notify();
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let ix = match self.pointer.now() {
            Some(ix) => ix.saturating_add_signed(by),
            None => self.view().end,
        };
        self.go_to(ix, cx);
    }

    /// 用鍵盤移動，超出畫面時跟著平移。
    fn go_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(last) = self.data.candles.iter().rposition(|candle| !candle.future) else {
            return;
        };
        let (view, ix) = (self.view(), ix.min(last));
        if ix < view.start {
            self.pan_to(ix, cx);
        } else if ix > view.end {
            self.pan_to(view.start + ix - view.end, cx);
        }
        self.point_to(Some(ix), cx);
    }

    fn press(&mut self, drag: Drag, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.view().last > 0 {
            self.drag = Some(drag);
            self.drag_to(at, cx);
            cx.notify();
        }
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Chart(from, start)) => {
                let slot = (self.frame.borrow().as_ref()).map(|(_, frame)| frame.slot());
                let Some(slot) = slot else { return };
                let by = (f32::from(from - at.x) / slot).round() as isize;
                self.pan_to(start.saturating_add_signed(by), cx);
                self.point_at(at, cx);
            }
            Some(Drag::Slider) => {
                let track = self.track.get();
                let room = f32::from(track.size.width) - KNOB;
                let share = (f32::from(at.x - track.origin.x) - KNOB / 2.0) / room.max(1.0);
                let last = self.view().last as f32;
                self.pan_to((share.clamp(0.0, 1.0) * last).round() as usize, cx);
            }
            None => {}
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Pixels(by) => point(by.x.into(), by.y.into()),
            ScrollDelta::Lines(by) => by,
        };
        let by: f32 = if delta.x.abs() > delta.y.abs() {
            delta.x
        } else if event.modifiers.shift {
            delta.y
        } else {
            0.0
        };
        // 一般的上下捲動仍然捲動頁面。
        if by == 0.0 || self.view().last == 0 {
            return;
        }
        cx.stop_propagation();
        if let ScrollDelta::Lines(_) = event.delta {
            self.pan_by(if by > 0.0 { -1 } else { 1 }, cx);
            return;
        }
        // 觸控板一次滑動有很多小事件，湊滿一格的寬度才移動一根。
        let slot = (self.frame.borrow().as_ref()).map_or(1.0, |(_, frame)| frame.slot());
        self.wheel -= by;
        let steps = (self.wheel / slot).trunc();
        self.wheel -= steps * slot;
        self.pan_by(steps as isize, cx);
    }

    fn legend(&self, cx: &App) -> Div {
        let colors = palette(cx);
        let average = m::chart_ma_label(i18n::lang(cx), PERIODS);
        let part = |ix: usize| (PARTS[ix].1, 0.0, t(PARTS[ix].0, cx).to_string());
        let items = [
            (colors.average.alpha(0.1), 2.0, average),
            part(0),
            part(1),
            part(2),
        ];
        let height = self.legend.clone();
        div()
            .relative()
            .flex()
            .flex_wrap()
            .gap(px(14.0))
            .pt(px(13.5))
            .pb(px(10.5))
            .pl(px(14.0))
            .child(
                canvas(
                    move |bounds, _, _| height.set(bounds.size.height.into()),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(items.map(|(ground, edge, name)| {
                let out = px(-edge / 2.0);
                let symbol = div()
                    .absolute()
                    .top(out)
                    .left(out)
                    .right(out)
                    .bottom(out)
                    .bg(ground)
                    .border(px(edge))
                    .border_color(colors.average);
                ui::row()
                    .h(px(11.0))
                    .gap(px(5.5))
                    .child(div().relative().size(px(10.0)).flex_none().child(symbol))
                    .child(label(name, 11.0, ui::REGULAR, colors.chart_text).height(11.0))
            }))
    }

    /// 超過一個畫面時才出現的平移工具。
    fn navigator(&self, view: View, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let all = &self.data.candles;
        let status = m::chart_pan_status(
            i18n::lang(cx),
            &all[view.end].end,
            &all[view.start].start,
            all.len(),
            view.count(),
        );
        let share = view.start as f32 / view.last.max(1) as f32;
        let (rail, rail_edge, done_edge) = (
            colors.is(color(0x3b3b3b, 1.0), color(0xefefef, 1.0)),
            colors.is(color(0x858585, 1.0), color(0xb2b2b2, 1.0)),
            colors.is(color(0x858585, 1.0), color(0x4f7a84, 1.0)),
        );
        let track = self.track.get();
        let left = (f32::from(track.size.width) - KNOB).max(0.0) * share;
        let slider = div()
            .id("pan-slider")
            .test_support()
            .role(Role::Slider)
            .aria_label(format!("{} {status}", t(k::CHART_PAN_SLIDER_LABEL, cx)))
            .key_context(CONTEXT)
            .track_focus(&self.slider)
            .tab_index(0)
            .cursor(CursorStyle::ResizeLeftRight)
            .relative()
            .flex_1()
            .min_w(px(120.0))
            .h(px(20.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.press(Drag::Slider, event.position, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &Earlier, _, cx| this.pan_by(-1, cx)))
            .on_action(cx.listener(|this, _: &Later, _, cx| this.pan_by(1, cx)))
            .on_action(cx.listener(|this, _: &First, _, cx| this.pan_to(0, cx)))
            .on_action(cx.listener(|this, _: &Last, _, cx| this.to_latest(cx)))
            .child(select::solid())
            .child(ui::remember(self.track.clone()))
            .child(
                div()
                    .absolute()
                    .top(px(6.0))
                    .w_full()
                    .h(px(8.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(rail_edge)
                    .bg(rail),
            )
            .child(
                div()
                    .absolute()
                    .top(px(6.0))
                    .w(px(left + KNOB / 2.0))
                    .h(px(8.0))
                    .rounded_l(px(4.0))
                    .border_1()
                    .border_r_0()
                    .border_color(done_edge)
                    .bg(colors.accent),
            )
            .child(
                div()
                    .absolute()
                    .top(px((20.0 - KNOB) / 2.0))
                    .left(px(left))
                    .size(px(KNOB))
                    .rounded_full()
                    .bg(colors.accent),
            )
            .children(ui::focus_marks(&self.slider, 6.0, window, cx));
        let previous = self.pan_button("pan-earlier", -1, view.start > 0, window, cx);
        let next = self.pan_button("pan-later", 1, view.start < view.last, window, cx);
        div().flex().justify_center().mt(px(8.0)).child(
            ui::row()
                .w_full()
                .max_w(px(760.0))
                .gap(px(8.0))
                .child(previous)
                .child(slider)
                .child(next)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_end()
                        .min_w(px(190.0))
                        .child(mono(status, 10.88, ui::REGULAR, colors.muted)),
                ),
        )
    }

    fn pan_button(
        &self,
        id: &'static str,
        by: isize,
        able: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let hot = Hot::new(id, 0, window, cx);
        let lit = if able { hot.t } else { 0.0 };
        let (glyph, name) = if by < 0 {
            ("←", k::CHART_PAN_EARLIER)
        } else {
            ("→", k::CHART_PAN_LATER)
        };
        let face = if able {
            hot.bind(div())
        } else {
            hot.watch(div()).opacity(0.35)
        };
        let name = t(name, cx);
        face.role(Role::Button)
            .aria_label(name)
            .tooltip(ui::hint(name.into()))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pan_by(by, cx)))
            .relative()
            .w(px(32.0))
            .h(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(mix(colors.border, colors.accent.alpha(0.38), lit))
            .bg(colors.surface_2)
            .child(mono(
                glyph,
                10.88,
                ui::REGULAR,
                mix(colors.secondary, colors.accent, lit),
            ))
            .when(able, |button| button.children(hot.outer_ring(6.0, cx)))
    }
}

/// 由下往上疊的三個部分。
const PARTS: [(i18n::Key, Hsla); 3] = [
    (k::CHART_INPUT_LABEL, part(0x2f, 0xb8, 0xc5, 0.82)),
    (k::CHART_OUTPUT_LABEL, part(0xa7, 0x8b, 0xfa, 0.82)),
    (k::CHART_CACHE_COMBINED_LABEL, part(0xf6, 0xbe, 0x4f, 0.84)),
];

const fn part(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    // 常數裡不能呼叫 `rgb().into()`，所以自己換算。
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let (sum, gap) = (max + min, max - min);
    let l = sum / 2.0;
    let s = if l > 0.5 {
        gap / (2.0 - sum)
    } else {
        gap / sum
    };
    let h = if max == r {
        (g - b) / gap / 6.0
    } else if max == g {
        ((b - r) / gap + 2.0) / 6.0
    } else {
        ((r - g) / gap + 4.0) / 6.0
    };
    Hsla {
        h: if h < 0.0 { h + 1.0 } else { h },
        s,
        l,
        a,
    }
}

struct Painting {
    data: Rc<Data>,
    view: View,
    pose: Pose<usize>,
    grown: f32,
    scale: Scale,
    side: Side,
    labels: Vec<SharedString>,
}

impl Painting {
    fn x(&self, frame: &Frame, ix: usize) -> f32 {
        frame.left + frame.slot() * (ix as f32 - self.view.start as f32 + 0.5)
    }

    fn y(&self, frame: &Frame, value: f64) -> f32 {
        frame.y(self.scale.share(value))
    }

    fn shown(&self) -> impl Iterator<Item = (usize, &Candle)> {
        let all = self.data.candles.iter().enumerate();
        all.skip(self.view.start)
            .take(self.view.count())
            .filter(|(_, candle)| !candle.future)
    }

    fn stroke(&self, candle: &Candle, colors: &Palette) -> Hsla {
        if candle.used.total() == 0 {
            return colors.vacant;
        }
        match candle.trend {
            Ordering::Greater => colors.up,
            Ordering::Less => colors.down,
            Ordering::Equal => colors.flat,
        }
    }

    /// 三個部分各自的頂端與底端。
    fn parts(&self, frame: &Frame, candle: &Candle) -> [Option<[f32; 2]>; 3] {
        let used = candle.used;
        let mut sum = candle.open;
        // 從 0 開始的長條比 0 的格線高半個像素。
        let ground = self.y(frame, 0.0) - 0.5;
        [used.input, used.output, used.cache].map(|value| {
            let base = self.y(frame, sum as f64).min(ground);
            sum += value;
            (value > 0).then(|| [self.y(frame, sum as f64).min(ground), base])
        })
    }

    fn paint(&self, origin: Point<Pixels>, frame: &Frame, window: &mut Window, cx: &mut App) {
        let colors = palette(cx);
        let sides = (&self.side, None);
        frame.paint(origin, (&self.labels, false), sides, &colors, window, cx);
        let bounds = frame.plot(origin);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.wicks(origin, frame, &colors, window);
            self.bars(origin, frame, window);
        });
        // 線的一半可以超出繪圖區，貼著邊緣時才不會變細。
        let bounds = bounds.dilate(px(1.0));
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.average(origin, frame, &colors, window);
        });
        let bounds = frame.plot(origin);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.outlines(origin, frame, &colors, window);
            self.costs(origin, frame, &colors, window, cx);
            self.tag(origin, frame, &colors, window, cx);
        });
        if let Some(ix) = self.pose.item()
            && (self.view.start..=self.view.end).contains(&ix)
        {
            let tip = self.tip(ix, frame, &colors, cx);
            let shift = self.pose.shift(tip.origin(frame, &colors, window, cx));
            let pose = (shift, self.pose.fade);
            tip.paint(origin, frame, pose, &colors, window, cx);
        }
    }

    fn wicks(&self, origin: Point<Pixels>, frame: &Frame, colors: &Palette, window: &mut Window) {
        for (ix, candle) in self.shown() {
            let (top, base) = (
                self.y(frame, candle.close as f64),
                self.y(frame, candle.open as f64),
            );
            let out = if candle.used.total() == 0 { 7.0 } else { 4.0 };
            let (top, base) = ((top - out).max(frame.top), (base + out).min(frame.bottom));
            let line = Bounds {
                origin: origin + point(px(self.x(frame, ix) - 0.5), px(top)),
                size: size(px(1.0), px(base - top)),
            };
            window.paint_quad(fill(line, self.stroke(candle, colors)));
        }
    }

    fn bars(&self, origin: Point<Pixels>, frame: &Frame, window: &mut Window) {
        let width = frame.slot() * 0.9 * 0.72;
        for (ix, candle) in self.shown() {
            let tint = self.pose.tint(ix);
            for (part, look) in self.parts(frame, candle).into_iter().zip(PARTS) {
                let Some([top, base]) = part else { continue };
                let grow = |y: f32| frame.bottom + (y - frame.bottom) * self.grown;
                let bar = Bounds {
                    origin: origin + point(px(self.x(frame, ix) - width / 2.0), px(grow(top))),
                    size: size(px(width), px(grow(base) - grow(top))),
                };
                window.paint_quad(fill(bar, mix(look.1, hover_color(look.1), tint)));
            }
        }
    }

    fn average(&self, origin: Point<Pixels>, frame: &Frame, colors: &Palette, window: &mut Window) {
        // 多畫左右各兩點，曲線在畫面邊緣才會和平移前相同。
        let from = self.view.start.saturating_sub(2);
        let points: Vec<_> = (self.data.values.iter().enumerate())
            .skip(from)
            .take(self.view.end + 3 - from)
            .filter_map(|(ix, value)| Some((self.x(frame, ix), self.y(frame, (*value)?))))
            .collect();
        let place = (origin, frame);
        curve(&points, 0.24, 2.0, place, colors.average, window);
    }

    fn outlines(
        &self,
        origin: Point<Pixels>,
        frame: &Frame,
        colors: &Palette,
        window: &mut Window,
    ) {
        let width = (frame.slot() * 0.68).clamp(2.0, 18.0);
        for (ix, candle) in self.shown() {
            let top = self.y(frame, candle.close as f64);
            let (top, height, line) = if candle.used.total() == 0 {
                let height = (width * 0.7).clamp(8.0, 12.0);
                let top = (top - height / 2.0).max(frame.top);
                (top.min(frame.bottom - height), height, 1.25)
            } else {
                let base = self.y(frame, candle.open as f64);
                (top, (base - top).max(2.0), 1.5)
            };
            let area = Bounds {
                origin: origin + point(px(self.x(frame, ix) - width / 2.0), px(top)),
                size: size(px(width), px(height)),
            };
            window.paint_quad(quad(
                area.dilate(px(line / 2.0)),
                px(0.0),
                gpui_kit::transparent_black(),
                px(line),
                self.stroke(candle, colors),
                BorderStyle::Solid,
            ));
        }
    }

    fn costs(
        &self,
        origin: Point<Pixels>,
        frame: &Frame,
        colors: &Palette,
        window: &mut Window,
        cx: &mut App,
    ) {
        let slot = frame.slot();
        let size = if slot < 10.0 { 8.0 } else { 9.0 };
        let kind = Type::mono(size, FontWeight::SEMIBOLD, colors.chart_cost);
        for (ix, candle) in self.shown().filter(|(_, candle)| candle.used.total() > 0) {
            let text = cost_label(candle.used.cost, candle.used.unpriced, cx);
            // 相鄰的文字高低錯開。
            let lift = 7.0 + (candle.active % 3) as f32 * 9.0;
            let bottom = (self.y(frame, candle.close as f64) - lift).max(frame.top + 8.0);
            let at = |y: f32| origin + point(px(self.x(frame, ix)), px(y));
            if slot < 12.0 {
                let middle = bottom - kind.width(&text, window, cx) / 2.0;
                let turn = -std::f32::consts::FRAC_PI_2;
                kind.paint_turned(&text, at(middle), turn, window, cx);
            } else {
                kind.paint(&text, at(bottom - size * 0.65), Align::Center, window, cx);
            }
        }
    }

    /// 移動平均最後一點旁邊的坡度。
    fn tag(
        &self,
        origin: Point<Pixels>,
        frame: &Frame,
        colors: &Palette,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (view, data) = (self.view, &self.data);
        let Some(slope) = Slope::new(&data.values, data.minutes, view.start, view.end) else {
            return;
        };
        let Some(value) = data.values[slope.at] else {
            return;
        };
        let arrow = match slope.rate.total_cmp(&0.0) {
            Ordering::Greater => "↗",
            Ordering::Less => "↘",
            Ordering::Equal => "→",
        };
        let rate = format::token_rate(slope.rate).replace(" Token", "");
        let text = format!("MA{PERIODS} {arrow} {rate}");
        let kind = Type::mono(10.0, FontWeight::SEMIBOLD, colors.average);
        let (width, height) = (kind.width(&text, window, cx) + 14.0, 22.0);
        let left = (self.x(frame, slope.at) + 9.0).max(frame.left + 2.0);
        let left = left.min(frame.right - width - 2.0);
        let top = (self.y(frame, value) - height - 9.0).max(frame.top + 2.0);
        let top = top.min(frame.bottom - height - 2.0);
        let area = Bounds {
            origin: origin + point(px(left), px(top)),
            size: size(px(width), px(height)),
        };
        window.paint_quad(quad(
            area.dilate(px(0.5)),
            px(5.5),
            colors.tag,
            px(1.0),
            colors.average,
            BorderStyle::Solid,
        ));
        let at = origin + point(px(left + 7.0), px(top + height / 2.0));
        kind.paint(&text, at, Align::Left, window, cx);
    }

    fn tip(&self, ix: usize, frame: &Frame, colors: &Palette, cx: &App) -> Tip {
        let candle = &self.data.candles[ix];
        let average = self.data.values[ix];
        // Chart.js 把沒有用量的部分算在圖的底部。
        let parts = self.parts(frame, candle);
        let mut ends: Vec<f32> = parts
            .iter()
            .map(|part| part.map_or(frame.bottom, |part| part[0]))
            .collect();
        ends.extend(average.map(|value| self.y(frame, value)));
        let y = ends.iter().sum::<f32>() / ends.len() as f32;
        describe(candle, average, colors, point(self.x(frame, ix), y), cx)
    }
}

/// 提示框的內容。
fn describe(
    candle: &Candle,
    average: Option<f64>,
    colors: &Palette,
    at: Point<f32>,
    cx: &App,
) -> Tip {
    let used = candle.used;
    let both = |value: u64| {
        let short = format::token(value as f64);
        format!("{short} ({})", format::number(value))
    };
    let mut rows = Vec::new();
    if let Some(value) = average {
        let name = m::chart_ma_label(i18n::lang(cx), PERIODS);
        rows.push(Row {
            fill: colors.average.alpha(0.1),
            stroke: colors.average,
            edge: 2.0,
            text: format!("{name}: {} Token", format::token(value)),
        });
    }
    let values = [used.input, used.output, used.cache];
    rows.extend(PARTS.iter().zip(values).map(|((name, ground), value)| Row {
        fill: *ground,
        stroke: color(0x000000, 0.1),
        edge: 1.0,
        text: format!("{}: {}", t(*name, cx), both(value)),
    }));
    let change = match (candle.trend, candle.change) {
        (_, None) => t(k::CHART_USAGE_FLAT, cx).to_string(),
        (trend, Some(change)) => {
            let name = match trend {
                Ordering::Greater => k::CHART_USAGE_UP,
                Ordering::Less => k::CHART_USAGE_DOWN,
                Ordering::Equal => k::CHART_USAGE_FLAT,
            };
            format!("{} {}%", t(name, cx), format::to_fixed(change.abs(), 1))
        }
    };
    let mut cost = cost_label(used.cost, used.unpriced, cx);
    let guess = guess(used.cost, used.estimated, cx).map(str::to_string);
    for mark in guess
        .into_iter()
        .chain(missing(used.cost, used.unpriced, cx))
    {
        cost = format!("{cost} {mark}");
    }
    let short = |value: u64| format::token(value as f64);
    let line = |name, value: String| format!("{}: {value}", t(name, cx));
    let sums = format!("{} → {}", short(candle.open), short(candle.close));
    Tip {
        notes: vec![
            line(k::CHART_INTERVAL_TOTAL, both(used.total())),
            line(k::CHART_ACCUMULATED_LABEL, sums),
            line(k::CHART_INTERVAL_COST, cost),
            line(k::CHART_USAGE_CHANGE, change),
        ],
        ..Tip::new(format!("{}–{}", candle.start, candle.end).into(), rows, at)
    }
}

impl Render for Kline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (data, view) = (self.data.clone(), self.view());
        let colors = palette(cx);
        let (low, high) = range(&data.candles, &data.values, view);
        let top = ABOVE + self.legend.get();
        let room = Room {
            width: 0.0,
            height: HEIGHT,
            top,
            right: AFTER,
        };
        let scale = Scale::between(low, high, Frame::flat_bottom(room) - top, 12.0);
        let ticks = scale.ticks.iter();
        let side = Side {
            ticks: ticks
                .map(|tick| (scale.share(*tick), format::token(*tick)))
                .collect(),
            title: t(k::CHART_DAY_TOTAL, cx).into(),
        };
        let spoken: SharedString = match self.pointer.now() {
            Some(ix) => {
                let average = data.values[ix];
                describe(&data.candles[ix], average, &colors, point(0.0, 0.0), cx).spoken()
            }
            None => "".into(),
        };
        let total = format::number(data.total());
        let name = m::chart_kline_aria(i18n::lang(cx), interval(data.minutes), total);
        let labels = data.candles[view.start..=view.end].iter();
        let painting = Painting {
            labels: labels.map(|candle| candle.label.clone().into()).collect(),
            data,
            view,
            pose: self.pointer.pose(window, cx),
            grown: ease_out_quart(self.grow.at(window, cx)),
            scale,
            side,
        };
        let (slot, dragging) = (self.frame.clone(), self.drag.is_some());
        let entity = cx.entity().downgrade();
        let cursor = if dragging {
            CursorStyle::ClosedHand
        } else if view.last > 0 {
            CursorStyle::OpenHand
        } else if self.pointer.now().is_some() {
            CursorStyle::Crosshair
        } else {
            CursorStyle::Arrow
        };
        let chart = div()
            .id("kline")
            .test_support()
            .role(Role::Figure)
            .aria_label(name)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .tab_index(0)
            .cursor(cursor)
            .relative()
            .h(px(HEIGHT))
            .rounded(px(6.0))
            .child(select::solid())
            .children(ui::focus_marks(&self.focus, 6.0, window, cx))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() {
                    this.point_at(event.position, cx);
                }
            }))
            .on_hover(cx.listener(|this, on, _, cx| {
                if !on && this.drag.is_none() {
                    this.point_to(None, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let drag = Drag::Chart(event.position.x, this.view().start);
                    this.press(drag, event.position, cx);
                }),
            )
            .on_scroll(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
            .on_action(cx.listener(|this, _: &Earlier, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Later, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &First, _, cx| this.go_to(0, cx)))
            .on_action(cx.listener(|this, _: &Last, _, cx| this.go_to(usize::MAX, cx)))
            .on_action(cx.listener(|this, _: &Reset, _, cx| this.point_to(None, cx)))
            .child(div().pt(px(ABOVE)).pr(px(AFTER)).child(self.legend(cx)))
            .child(
                canvas(
                    move |area, window, cx| {
                        let room = Room {
                            width: area.size.width.into(),
                            ..room
                        };
                        let frame = Frame::flat(room, &painting.side, &painting.labels, window, cx);
                        (frame, painting)
                    },
                    move |area, (frame, painting), window, cx| {
                        painting.paint(area.origin, &frame, window, cx);
                        *slot.borrow_mut() = Some((area.origin, frame));
                        if dragging {
                            follow(entity, window);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .size(px(1.0))
                    .overflow_hidden()
                    .opacity(0.0)
                    .child(LiveRegion::new(ElementId::from("kline-selection"), spoken)),
            );
        ui::column().child(chart).when(view.last > 0, |column| {
            column.child(self.navigator(view, window, cx))
        })
    }
}

/// 拖曳時滑鼠可以離開圖表，所以要聽整個視窗的事件。
fn follow(chart: gpui_kit::WeakEntity<Kline>, window: &mut Window) {
    let moved = chart.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            moved
                .update(cx, |chart, cx| {
                    // 在視窗外放開按鍵時收不到放開的事件。
                    if event.pressed_button == Some(MouseButton::Left) {
                        chart.drag_to(event.position, cx);
                    } else {
                        chart.drag = None;
                        cx.notify();
                    }
                })
                .ok();
        }
    });
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            chart
                .update(cx, |chart, cx| {
                    chart.drag = None;
                    cx.notify();
                })
                .ok();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_colours_match_their_hex_values() {
        for ((_, ours), (hex, alpha)) in
            PARTS
                .iter()
                .zip([(0x2fb8c5, 0.82), (0xa78bfa, 0.82), (0xf6be4f, 0.84)])
        {
            let theirs = color(hex, alpha);
            for (a, b) in [(ours.h, theirs.h), (ours.s, theirs.s), (ours.l, theirs.l)] {
                assert!((a - b).abs() < 0.001, "{hex:06x} {ours:?} {theirs:?}");
            }
        }
    }
}
