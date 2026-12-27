//! 每日 Token 消耗（長條）與會話數（折線）。

use super::{
    CONTEXT, Drawn, Earlier, Later, OnPick, Reset, Tween, ease_out_quart,
    frame::{Fonts, Frame, Scale, Side},
    hover_color,
    legend::{Item, legend},
    pointer::{Pointer, Pose},
    tip::{Row, Tip},
};
use crate::{
    calc::format,
    i18n::{k, t},
    theme::{color, mix, palette},
};
use gpui_kit::{
    App, BorderStyle, Bounds, ClickEvent, Context, Corners, Edges, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels, Point, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    canvas, component::live_region::LiveRegion, div, point, prelude::FluentBuilder as _, px, quad,
    size,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const HEIGHT: f32 = 300.0;
const TOTAL: usize = 0;
const CACHE: usize = 1;
const SESSIONS: usize = 2;

#[derive(Default)]
pub struct Data {
    pub labels: Vec<SharedString>,
    /// 總量、快取、會話數。
    pub series: [Vec<u64>; 3],
}

/// 第幾組資料的第幾天。
type Mark = (usize, usize);
type Tops = [Vec<f32>; 3];

pub struct Trend {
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

fn name(series: usize, cx: &App) -> &'static str {
    let key = [
        k::CHART_MONTHLY_TOKEN_LABEL,
        k::CHART_CACHE_LABEL,
        k::CHART_MONTHLY_SESSION_LABEL,
    ][series];
    t(key, cx)
}

impl Trend {
    pub fn new(open: OnPick, cx: &mut Context<Self>) -> Self {
        Self {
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
        self.data = Rc::new(data);
        self.pointer.set(None, cx);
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
            let day = frame.slot_at(point(x, y.clamp(frame.top, frame.bottom)))?;
            let drawn = self.drawn.borrow();
            let middle = frame.x(day);
            let mut nearest: Option<(f32, Mark)> = None;
            for series in (0..3).filter(|&series| !self.hidden[series]) {
                let top = *drawn[series].get(day)?;
                let (center, inside) = if series == SESSIONS {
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
    fn tip(&self, (series, day): Mark, at: Point<f32>, cx: &App) -> Tip {
        let value = self.series[series][day];
        let label = name(series, cx);
        let number = format::number(value);
        let text = if series == SESSIONS {
            format!("{label}: {number}")
        } else {
            format!("{label}: {} ({number})", format::token(value as f64))
        };
        let look = look(series);
        Tip {
            title: self.labels[day].clone(),
            rows: vec![Row {
                fill: look.fill,
                stroke: look.stroke,
                text,
            }],
            total: None,
            title_size: 12.0,
            size: 12.0,
            radius: 6.0,
            at,
        }
    }
}

struct Painting {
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
        let size = (area.size.width.into(), area.size.height.into(), top);
        let fonts = || Fonts {
            value: 12.0,
            date: 10.0,
        };
        let highest = self.data.series[SESSIONS].iter().copied().max();
        let right = |height: f32| {
            let room = f32::from(area.size.height) - top;
            let scale = Scale::counts(highest.unwrap_or(0), height, room, 12.0);
            let ticks = scale
                .ticks
                .iter()
                .map(|tick| (scale.share(*tick), format::number(*tick as u64)))
                .collect();
            let title = self.right_title.clone();
            (scale, Side { ticks, title })
        };
        // 刻度的數量要看高度，高度又要看日期需要多少空間，所以先試排一次。
        let labels = &self.data.labels;
        let (_, side) = right(size.1 - top);
        let draft = Frame::new(size, fonts(), &self.left, Some(&side), labels, window, cx);
        let (scale, side) = right(draft.bottom - draft.top);
        let frame = Frame::new(size, fonts(), &self.left, Some(&side), labels, window, cx);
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
        frame.paint(origin, (&data.labels, true), sides, &colors, window, cx);

        let ground = frame.y(0.0) - 0.5;
        let goals: Tops = std::array::from_fn(|series| {
            let (scale, floor) = if series == SESSIONS {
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
        if !self.hidden[SESSIONS] {
            self.line(origin, frame, &now[SESSIONS], window);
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
                let tint = self.pose.tint((series, day));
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
        *self.drawn.borrow_mut() = now;

        if let Some(mark) = self.pose.item() {
            let Some(&y) = goals[mark.0].get(mark.1) else {
                return;
            };
            let tip = data.tip(mark, point(frame.x(mark.1), y), cx);
            let shift = self.pose.shift(tip.origin(frame, &colors, window, cx));
            let pose = (shift, self.pose.fade);
            tip.paint(origin, frame, pose, &colors, window, cx);
        }
    }

    fn line(&self, origin: Point<Pixels>, frame: &Frame, tops: &[f32], window: &mut Window) {
        let points: Vec<(f32, f32)> = (tops.iter().enumerate())
            .map(|(day, top)| (frame.x(day), *top))
            .collect();
        let at = |(x, y): (f32, f32)| origin + point(px(x), px(y));
        let stroke = look(SESSIONS).stroke;
        if points.len() > 1 {
            let mut path = PathBuilder::stroke(px(2.0));
            path.move_to(at(points[0]));
            let bends = bends(&points, 0.2, frame);
            for (ix, pair) in points.windows(2).enumerate() {
                path.cubic_bezier_to(at(pair[1]), at(bends[ix].1), at(bends[ix + 1].0));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, stroke);
            }
        }
        for (day, center) in points.into_iter().enumerate() {
            let tint = self.pose.tint((SESSIONS, day));
            // 半徑 4 加上線寬 2 的一半；滑過時線寬變成 1。
            let radius = 5.0 - tint * 0.5;
            let area = Bounds {
                origin: at((center.0 - radius, center.1 - radius)),
                size: size(px(radius * 2.0), px(radius * 2.0)),
            };
            window.paint_quad(quad(
                area,
                px(radius),
                mix(stroke, hover_color(stroke), tint),
                px(0.0),
                stroke,
                BorderStyle::Solid,
            ));
        }
    }
}

/// `splineCurve`：每個點前後的控制點，限制在繪圖區內。
fn bends(points: &[(f32, f32)], tension: f32, frame: &Frame) -> Vec<((f32, f32), (f32, f32))> {
    let limit = |(x, y): (f32, f32)| {
        (
            x.clamp(frame.left, frame.right),
            y.clamp(frame.top, frame.bottom),
        )
    };
    let far = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1);
    (0..points.len())
        .map(|ix| {
            let now = points[ix];
            let before = points[ix.saturating_sub(1)];
            let after = points[(ix + 1).min(points.len() - 1)];
            let (back, ahead) = (far(before, now), far(now, after));
            let all = (back + ahead).max(f32::EPSILON);
            let (dx, dy) = (after.0 - before.0, after.1 - before.1);
            let (a, b) = (tension * back / all, tension * ahead / all);
            (
                limit((now.0 - a * dx, now.1 - a * dy)),
                limit((now.0 + b * dx, now.1 + b * dy)),
            )
        })
        .collect()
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
        let tokens = Scale::nice(highest.unwrap_or(0) as f64);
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
                    name: name(series, cx).into(),
                    fill: look.fill,
                    stroke: look.stroke,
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
        let legend = legend(
            "trend",
            items,
            (40.0, 1.5),
            height,
            Rc::new(toggle),
            window,
            cx,
        );
        let spoken: SharedString = match self.pointer.now() {
            Some(mark) => {
                let tip = data.tip(mark, point(0.0, 0.0), cx);
                format!("{} · {}", tip.title, tip.rows[0].text).into()
            }
            None => "".into(),
        };
        let painting = Painting {
            data,
            hidden,
            pose: self.pointer.pose(window, cx),
            grown: ease_out_quart(self.grow.at(window, cx)),
            from: self.from.clone(),
            drawn: self.drawn.clone(),
            tokens,
            left,
            right_title: t(k::COL_SESSIONS_COUNT, cx).into(),
        };
        let (top, slot) = (self.legend.clone(), self.frame.clone());
        let accent = palette(cx).accent;
        div()
            .id("monthly-trend")
            .test_support()
            .role(Role::Figure)
            .aria_label(t(k::CHART_MONTHLY_TITLE, cx))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .tab_index(0)
            .relative()
            .h(px(HEIGHT))
            .rounded(px(6.0))
            .focus_visible(|style| style.bg(accent.alpha(0.06)))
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
                    open(day, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Earlier, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Later, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Reset, _, cx| this.point_to(None, cx)))
            .child(legend)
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
                    .child(LiveRegion::new("monthly-trend-selection", spoken)),
            )
    }
}
