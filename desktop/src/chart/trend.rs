//! Token 消耗（長條）加上會話數或 Turn 數（折線）：一個項目可以是一天、一個月或一個會話。

use super::{
    Align, CONTEXT, Drawn, Earlier, Later, OnPick, Reset, Tween, Type, ease_out_quart,
    frame::{Fonts, Frame, Room, Scale, Side, curve},
    hover_color,
    legend::{Item, legend},
    pointer::{Pointer, Pose},
    tip::{Row, Tip},
};
use crate::{
    calc::{format, labels},
    i18n::{k, t},
    select,
    theme::{color, mix, palette},
    ui,
};
use gpui_kit::{
    App, BorderStyle, Bounds, ClickEvent, ContentMask, Context, Corners, Edges, FocusHandle,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, canvas, component::live_region::LiveRegion, div, point, prelude::FluentBuilder as _,
    px, quad, size,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const TOTAL: usize = 0;
const CACHE: usize = 1;
const LINE: usize = 2;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// 每一天，折線是會話數。
    Days,
    /// 每個月，折線是會話數。整欄一起選取，三組的數量同時顯示。
    Months,
    /// 每個會話，折線是 Turn 數，長條上方標示費用。
    Sessions,
}

#[derive(Default)]
pub struct Data {
    pub labels: Vec<SharedString>,
    /// 總量、快取，以及折線的數量。
    pub series: [Vec<u64>; 3],
    /// 每個會話的費用；其他圖是空的。
    pub costs: Vec<String>,
}

impl Kind {
    fn is_sessions(self) -> bool {
        self == Self::Sessions
    }

    fn is_months(self) -> bool {
        self == Self::Months
    }

    fn height(self) -> f32 {
        if self.is_sessions() { 340.0 } else { 300.0 }
    }

    /// 折線的粗細。
    fn line(self) -> f32 {
        if self.is_months() { 3.0 } else { 2.0 }
    }

    /// 圖例上方與右側的留白。
    fn padding(self) -> (f32, f32) {
        if self.is_sessions() {
            (18.0, 8.0)
        } else {
            (0.0, 0.0)
        }
    }

    fn tension(self) -> f32 {
        match self {
            Self::Days => 0.2,
            Self::Months => 0.35,
            Self::Sessions => 0.3,
        }
    }

    fn name(self, series: usize, cx: &App) -> &'static str {
        let keys = match self {
            Self::Days => [
                k::CHART_MONTHLY_TOKEN_LABEL,
                k::CHART_CACHE_LABEL,
                k::CHART_MONTHLY_SESSION_LABEL,
            ],
            Self::Months => [
                k::CHART_YEARLY_TOKEN_LABEL,
                k::CHART_CACHE_LABEL,
                k::CHART_YEARLY_SESSION_LABEL,
            ],
            Self::Sessions => [
                k::CHART_TOKEN_LABEL,
                k::CHART_CACHE_LABEL,
                k::CHART_TURN_LABEL,
            ],
        };
        t(keys[series], cx)
    }

    /// 右軸的刻度。
    fn counts(self, highest: u64, height: f32, most: f32) -> Scale {
        match self {
            Self::Days => Scale::counts(highest, height, most, 12.0),
            Self::Months => Scale::nice(highest as f64),
            Self::Sessions => Scale::turns(highest, height, most, 12.0),
        }
    }
}

/// 第幾組資料的第幾天。[`Kind::Months`] 整欄一起選取，固定記成總量那一組。
type Mark = (usize, usize);
type Tops = [Vec<f32>; 3];

pub struct Trend {
    kind: Kind,
    data: Rc<Data>,
    hidden: [bool; 3],
    pointer: Pointer<Mark>,
    grow: Tween,
    drawn: Rc<RefCell<Tops>>,
    from: Rc<Tops>,
    legend: Rc<Cell<f32>>,
    frame: Drawn,
    focus: FocusHandle,
    open: OnPick,
}

struct Look {
    fill: Hsla,
    stroke: Hsla,
}

fn look(series: usize) -> Look {
    let (hex, alpha) = [(0x2fb8c5, 0.24), (0x8997ac, 0.62), (0xf6be4f, 0.14)][series];
    Look {
        fill: color(hex, alpha),
        stroke: color(hex, 1.0),
    }
}

impl Trend {
    pub fn new(kind: Kind, open: OnPick, cx: &mut Context<Self>) -> Self {
        Self {
            kind,
            data: Rc::default(),
            hidden: [false; 3],
            pointer: Pointer::new(cx),
            grow: Tween::new(0, cx),
            drawn: Rc::default(),
            from: Rc::default(),
            legend: Rc::new(Cell::new(32.0)),
            frame: Rc::default(),
            focus: cx.focus_handle().tab_stop(true),
            open,
        }
    }

    /// 換資料時從目前的高度移動過去。
    pub fn show(&mut self, data: Data, cx: &mut Context<Self>) {
        if self.data.labels != data.labels {
            // 只在後面多了幾天時，指到的仍是同一天。
            if !data.labels.starts_with(&self.data.labels) {
                self.pointer.set(None, cx);
            }
            // 重畫之前滑鼠還會用舊的版面換算位置，指到已經不存在的項目。
            self.frame.take();
        }
        self.data = Rc::new(data);
        self.restart(cx);
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        self.from = Rc::new(self.drawn.borrow().clone());
        self.grow = Tween::new(1000, cx);
        cx.notify();
    }

    fn point_to(&mut self, mark: Option<Mark>, cx: &mut Context<Self>) {
        if self.pointer.set(mark, cx) {
            cx.notify();
        }
    }

    /// 滑鼠底下的項目；重疊時選中心最近的，和 Chart.js 的 `nearest` 相同。
    fn point_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let found = self.frame.borrow().as_ref().and_then(|(origin, frame)| {
            let at = at - *origin;
            let (x, y): (f32, f32) = (at.x.into(), at.y.into());
            if self.kind.is_months() {
                let month = frame.slot_at(point(x, y))?;
                return self.hidden.contains(&false).then_some((TOTAL, month));
            }
            let day = frame.slot_at(point(x, y.clamp(frame.top, frame.bottom)))?;
            let drawn = self.drawn.borrow();
            let middle = frame.x(day);
            let mut nearest: Option<(f32, Mark)> = None;
            for series in (0..3).filter(|&series| !self.hidden[series]) {
                let top = *drawn[series].get(day)?;
                let (center, inside) = if series == LINE {
                    let away = (x - middle).hypot(y - top);
                    (top, away < 5.0)
                } else {
                    let half = frame.slot() * 0.32;
                    let inside = (x - middle).abs() <= half && (top..=frame.bottom).contains(&y);
                    ((top + frame.bottom) / 2.0, inside)
                };
                let away = (x - middle).hypot(y - center);
                if inside && nearest.is_none_or(|(best, _)| away < best) {
                    nearest = Some((away, (series, day)));
                }
            }
            nearest.map(|found| found.1)
        });
        self.point_to(found, cx);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(last) = self.data.labels.len().checked_sub(1) else {
            return;
        };
        let next = self
            .pointer
            .now()
            .map_or(last, |mark| mark.1.saturating_add_signed(by).min(last));
        self.point_to(Some((TOTAL, next)), cx);
    }
}

impl Data {
    /// 年報把沒有隱藏的三組放在同一個提示框。
    fn month_tip(
        &self,
        kind: Kind,
        hidden: [bool; 3],
        month: usize,
        at: Point<f32>,
        cx: &App,
    ) -> Tip {
        let row = |series: usize| {
            let value = self.series[series][month];
            let look = look(series);
            let (fill, stroke, text) = if series == LINE {
                let text = format!("{} Sessions", format::number(value));
                (look.stroke, color(0xffffff, 1.0), text)
            } else {
                (look.fill, look.stroke, format::token(value as f64))
            };
            Row {
                fill,
                stroke,
                edge: 1.5,
                text: format!("{}: {text}", kind.name(series, cx)),
            }
        };
        let rows = (0..3).filter(|&series| !hidden[series]).map(row).collect();
        Tip {
            title_size: 14.0,
            size: 13.0,
            radius: 8.0,
            ..Tip::new(self.labels[month].clone(), rows, at)
        }
    }

    fn tip(
        &self,
        kind: Kind,
        hidden: [bool; 3],
        (series, day): Mark,
        at: Point<f32>,
        cx: &App,
    ) -> Tip {
        if kind.is_months() {
            return self.month_tip(kind, hidden, day, at, cx);
        }
        let value = self.series[series][day];
        let label = kind.name(series, cx);
        let number = format::number(value);
        let text = if series == LINE {
            format!("{label}: {number}")
        } else {
            format!("{label}: {} ({number})", format::token(value as f64))
        };
        let look = look(series);
        let row = Row {
            fill: look.fill,
            stroke: look.stroke,
            edge: if kind.is_sessions() && series != LINE {
                1.5
            } else {
                1.0
            },
            text,
        };
        let cost = self.costs.get(day);
        Tip {
            notes: cost
                .map(|cost| format!("{}: {cost}", t(k::ESTIMATED_COST_LABEL, cx)))
                .into_iter()
                .collect(),
            ..Tip::new(self.labels[day].clone(), vec![row], at)
        }
    }
}

struct Painting {
    kind: Kind,
    data: Rc<Data>,
    hidden: [bool; 3],
    pose: Pose<Mark>,
    grown: f32,
    from: Rc<Tops>,
    drawn: Rc<RefCell<Tops>>,
    tokens: Scale,
    left: Side,
    right_title: SharedString,
}

impl Painting {
    fn sides(
        &self,
        area: Bounds<Pixels>,
        top: f32,
        window: &Window,
        cx: &App,
    ) -> (Frame, Scale, Side) {
        let (above, right) = self.kind.padding();
        let room = Room {
            width: area.size.width.into(),
            height: area.size.height.into(),
            top: top + above,
            right,
        };
        let fonts = || {
            let (value, date) = if self.kind.is_months() {
                (11.0, 11.0)
            } else {
                (12.0, 10.0)
            };
            Fonts { value, date }
        };
        // 會話圖的上限是另外指定的，隱藏折線也不會變；其他兩張圖只看畫出來的資料。
        let hidden = self.hidden[LINE] && !self.kind.is_sessions();
        let line = self.data.series[LINE].iter().copied();
        let highest = line.max().filter(|_| !hidden);
        let right = |height: f32| {
            let most = room.height - room.top;
            let scale = self.kind.counts(highest.unwrap_or(0), height, most);
            let ticks = scale
                .ticks
                .iter()
                .map(|tick| (scale.share(*tick), format::count(*tick)))
                .collect();
            let title = self.right_title.clone();
            (scale, Side { ticks, title })
        };
        // 刻度的數量要看高度，高度又要看日期需要多少空間，所以先試排一次。
        let labels = &self.data.labels;
        let (_, side) = right(room.height - room.top);
        let draft = Frame::new(room, fonts(), &self.left, Some(&side), labels, window, cx);
        let (scale, side) = right(draft.bottom - draft.top);
        let frame = Frame::new(room, fonts(), &self.left, Some(&side), labels, window, cx);
        (frame, scale, side)
    }

    fn paint(
        &self,
        origin: Point<Pixels>,
        (frame, counts, right): (&Frame, &Scale, &Side),
        window: &mut Window,
        cx: &mut App,
    ) {
        let colors = palette(cx);
        let data = &*self.data;
        let sides = (&self.left, Some(right));
        // 年報沒有直格線。
        let columns = !self.kind.is_months();
        frame.paint(origin, (&data.labels, columns), sides, &colors, window, cx);

        let ground = frame.y(0.0) - 0.5;
        let goals: Tops = std::array::from_fn(|series| {
            let (scale, floor) = if series == LINE {
                (counts, frame.y(0.0))
            } else {
                (&self.tokens, ground)
            };
            let top = |value: &u64| frame.y(scale.share(*value as f64)).min(floor);
            data.series[series].iter().map(top).collect()
        });
        let now: Tops = std::array::from_fn(|series| {
            let from = |day: usize| self.from[series].get(day).copied().unwrap_or(ground);
            let goal = goals[series].iter().enumerate();
            goal.map(|(day, goal)| from(day) + (goal - from(day)) * self.grown)
                .collect()
        });

        // 和原版一樣，折線在最後面，總量在最前面。
        if !self.hidden[LINE] {
            self.line(origin, frame, &now[LINE], window);
        }
        let width = frame.slot() * 0.8 * 0.8;
        for series in [CACHE, TOTAL] {
            if self.hidden[series] {
                continue;
            }
            let look = look(series);
            for (day, &top) in now[series].iter().enumerate() {
                let height = ground - top;
                if data.series[series][day] == 0 || height <= 0.0 {
                    continue;
                }
                let tint = self.tint(series, day);
                let radius = px(6f32.min(width / 2.0).min(height / 2.0));
                let area = Bounds {
                    origin: origin + point(px(frame.x(day) - width / 2.0), px(top)),
                    size: size(px(width), px(height)),
                };
                window.paint_quad(quad(
                    area,
                    Corners {
                        top_left: radius,
                        top_right: radius,
                        ..Default::default()
                    },
                    mix(look.fill, hover_color(look.fill), tint),
                    Edges {
                        top: px(1.5f32.min(height / 2.0)),
                        left: px(1.5),
                        right: px(1.5),
                        bottom: px(0.0),
                    },
                    mix(look.stroke, hover_color(look.stroke), tint),
                    BorderStyle::Solid,
                ));
            }
        }
        self.costs(origin, frame, &now, window, cx);
        *self.drawn.borrow_mut() = now;

        if let Some(mark) = self.pose.item() {
            // 整欄選取時，箭頭指向三組頂端的平均高度。
            let pointed = |series: &usize| {
                let whole = self.kind.is_months() && !self.hidden[*series];
                whole || (!self.kind.is_months() && *series == mark.0)
            };
            let ends: Vec<f32> = (0..3)
                .filter(pointed)
                .filter_map(|series| goals[series].get(mark.1).copied())
                .collect();
            if ends.is_empty() {
                return;
            }
            let y = ends.iter().sum::<f32>() / ends.len() as f32;
            let at = point(frame.x(mark.1), y);
            let tip = data.tip(self.kind, self.hidden, mark, at, cx);
            let shift = self.pose.shift(tip.origin(frame, &colors, window, cx));
            let pose = (shift, self.pose.fade);
            tip.paint(origin, frame, pose, &colors, window, cx);
        }
    }

    /// 滑過的項目變色的程度。
    fn tint(&self, series: usize, day: usize) -> f32 {
        let series = if self.kind.is_months() { TOTAL } else { series };
        self.pose.tint((series, day))
    }

    fn line(&self, origin: Point<Pixels>, frame: &Frame, tops: &[f32], window: &mut Window) {
        let points: Vec<(f32, f32)> = (tops.iter().enumerate())
            .map(|(day, top)| (frame.x(day), *top))
            .collect();
        let at = |(x, y): (f32, f32)| origin + point(px(x), px(y));
        let stroke = look(LINE).stroke;
        let place = (origin, frame);
        let (tension, width) = (self.kind.tension(), self.kind.line());
        curve(&points, tension, width, place, stroke, window);
        for (day, center) in points.into_iter().enumerate() {
            let tint = self.tint(LINE, day);
            let between = |from: f32, to: f32| from + (to - from) * tint;
            let fill = mix(stroke, hover_color(stroke), tint);
            let (radius, border, edge) = if self.kind.is_months() {
                // 半徑 4、白框 1.5，滑過時是 6 與 1。框線以圓周為中心。
                let border = between(1.5, 1.0);
                let white = mix(color(0xffffff, 1.0), color(0xe6e6e6, 1.0), tint);
                (between(4.0, 6.0) + border / 2.0, border, white)
            } else {
                // 半徑 4 加上線寬 2 的一半；滑過時線寬變成 1。
                (between(5.0, 4.5), 0.0, stroke)
            };
            let area = Bounds {
                origin: at((center.0 - radius, center.1 - radius)),
                size: size(px(radius * 2.0), px(radius * 2.0)),
            };
            window.paint_quad(quad(
                area,
                px(radius),
                fill,
                px(border),
                edge,
                BorderStyle::Solid,
            ));
        }
    }

    /// 長條上方的費用，外圍描邊才不會被折線蓋住。
    fn costs(
        &self,
        origin: Point<Pixels>,
        frame: &Frame,
        now: &Tops,
        window: &mut Window,
        cx: &mut App,
    ) {
        let bars: Vec<_> = [TOTAL, CACHE]
            .into_iter()
            .filter(|&series| !self.hidden[series])
            .collect();
        if bars.is_empty() || self.data.costs.is_empty() {
            return;
        }
        let colors = palette(cx);
        let turned = frame.slot() < labels::TURN_BELOW;
        let size = if turned { 9.0 } else { 10.0 };
        let text = Type::mono(size, FontWeight::SEMIBOLD, colors.chart_cost);
        let items: Vec<_> = (self.data.costs.iter().enumerate())
            .map(|(ix, cost)| labels::Item {
                x: frame.x(ix),
                top: bars
                    .iter()
                    .map(|&bar| now[bar][ix])
                    .fold(f32::MAX, f32::min),
                dot: (!self.hidden[LINE]).then(|| now[LINE][ix]),
                width: text.width(cost, window, cx),
            })
            .collect();
        let area = labels::Area {
            left: frame.left,
            right: frame.right,
            top: frame.top,
            bottom: frame.bottom,
        };
        let places = labels::place(&items, &area, turned, size + 2.0);
        let turn = if turned {
            -std::f32::consts::FRAC_PI_2
        } else {
            0.0
        };
        let bounds = frame.plot(origin);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (cost, place) in self.data.costs.iter().zip(places) {
                let Some((x, y)) = place else { continue };
                let at = origin + point(px(x), px(y));
                let halo = text.color(colors.tag);
                halo.paint_halo(cost, at, turn, 3.5, window, cx);
                if turned {
                    text.paint_turned(cost, at, turn, window, cx);
                } else {
                    text.paint(cost, at, Align::Center, window, cx);
                }
            }
        });
    }
}

impl Render for Trend {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.data.clone();
        let hidden = self.hidden;
        let highest = [TOTAL, CACHE]
            .into_iter()
            .filter(|&series| !hidden[series])
            .flat_map(|series| data.series[series].iter().copied())
            .max();
        // 會話圖的上方要留空間給費用。
        let roomy = if self.kind.is_sessions() { 1.275 } else { 1.0 };
        let tokens = Scale::nice(highest.unwrap_or(0) as f64 * roomy);
        let left = Side {
            ticks: tokens
                .ticks
                .iter()
                .map(|tick| (tokens.share(*tick), format::token(*tick)))
                .collect(),
            title: t(k::COL_TOTAL, cx).into(),
        };
        let items = (0..3)
            .map(|series| {
                let look = look(series);
                Item {
                    name: self.kind.name(series, cx).into(),
                    fill: look.fill,
                    stroke: look.stroke,
                    edge: if series == LINE {
                        self.kind.line()
                    } else {
                        1.5
                    },
                    shown: !hidden[series],
                }
            })
            .collect();
        let view = cx.entity().downgrade();
        let toggle = move |ix: usize, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.hidden[ix] = !this.hidden[ix];
                this.restart(cx);
            })
            .ok();
        };
        let height = self.legend.clone();
        let legend = legend("trend", items, 40.0, height, Rc::new(toggle), window, cx);
        let spoken: SharedString = match self.pointer.now() {
            Some(mark) => {
                let at = point(0.0, 0.0);
                data.tip(self.kind, hidden, mark, at, cx).spoken()
            }
            None => "".into(),
        };
        let kind = self.kind;
        let painting = Painting {
            kind,
            data,
            hidden,
            pose: self.pointer.pose(window, cx),
            grown: ease_out_quart(self.grow.at(window, cx)),
            from: self.from.clone(),
            drawn: self.drawn.clone(),
            tokens,
            left,
            right_title: if kind.is_sessions() {
                t(k::COL_TURNS, cx).into()
            } else {
                t(k::COL_SESSIONS_COUNT, cx).into()
            },
        };
        let (id, name) = match kind {
            Kind::Days => ("monthly-trend", k::CHART_MONTHLY_TITLE),
            Kind::Months => ("yearly-trend", k::CHART_YEARLY_TITLE),
            Kind::Sessions => ("session-trend", k::CHART_TREND_ARIA),
        };
        let (above, after) = kind.padding();
        let (top, slot) = (self.legend.clone(), self.frame.clone());
        div()
            .id(id)
            .test_support()
            .role(Role::Figure)
            .aria_label(t(name, cx))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .tab_index(0)
            .relative()
            .h(px(kind.height()))
            .rounded(px(6.0))
            .child(select::solid())
            .children(ui::focus_marks(&self.focus, 6.0, window, cx))
            .when(self.pointer.now().is_some(), |chart| chart.cursor_pointer())
            .on_mouse_move(
                cx.listener(|this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    this.point_at(event.position, cx)
                }),
            )
            .on_hover(cx.listener(|this, on, _, cx| {
                if !on {
                    this.point_to(None, cx);
                }
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                if let Some((_, day)) = this.pointer.now() {
                    let open = this.open.clone();
                    // 回到這張圖時從頭選起，不留著上次點的那一個。
                    this.point_to(None, cx);
                    open(day, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Earlier, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Later, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Reset, _, cx| this.point_to(None, cx)))
            .child(div().pt(px(above)).pr(px(after)).child(legend))
            .child(
                canvas(
                    move |area, window, cx| {
                        let sides = painting.sides(area, top.get(), window, cx);
                        (sides, painting)
                    },
                    move |area, ((frame, counts, right), painting), window, cx| {
                        let sides = (&frame, &counts, &right);
                        painting.paint(area.origin, sides, window, cx);
                        *slot.borrow_mut() = Some((area.origin, frame));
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
                    .child(LiveRegion::new((id, 0usize), spoken)),
            )
    }
}
