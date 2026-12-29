//! 每日或每月各 Agent 用量堆疊圖。

use super::{
    CONTEXT, Drawn, Earlier, Later, OnPick, Reset, Tween, ease_out_quart,
    frame::{Fonts, Frame, Room, Scale, Side},
    hover_color,
    legend::{Item, legend},
    pointer::{Pointer, Pose},
    tip::{Row, Tip},
};
use crate::{
    calc::format,
    i18n::{k, t},
    select,
    theme::{mix, palette},
    ui,
};
use gpui_kit::{
    App, BorderStyle, Bounds, ClickEvent, Context, Corners, Edges, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    canvas, component::live_region::LiveRegion, div, point, prelude::FluentBuilder as _, px, quad,
    size,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const HEIGHT: f32 = 320.0;

pub struct Agent {
    /// 例如 `claude`；總計相同時用它決定順序。
    pub id: SharedString,
    pub name: SharedString,
    pub color: Hsla,
    /// 每天或每個月一個值。
    pub values: Vec<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    Cost,
    Tokens,
}

impl Metric {
    fn text(self, value: f64) -> String {
        match self {
            Self::Cost => format::cost(value),
            Self::Tokens => format::token(value),
        }
    }

    fn tick(self, value: f64) -> String {
        match self {
            Self::Cost => format::compact_cost(value),
            Self::Tokens => format::token(value),
        }
    }
}

/// 用量最大的在最下面，相同時依 ID。
pub fn sort_agents(agents: &mut [Agent]) {
    let total = |agent: &Agent| agent.values.iter().sum::<f64>();
    agents.sort_by(|a, b| total(b).total_cmp(&total(a)).then_with(|| a.id.cmp(&b.id)));
}

struct Data {
    labels: Vec<SharedString>,
    agents: Vec<Agent>,
    metric: Metric,
}

pub struct Stacked {
    data: Rc<Data>,
    hidden: Vec<bool>,
    pointer: Pointer<usize>,
    grow: Tween,
    /// 每一段目前畫在哪裡，以及這次動畫的起點。
    drawn: Rc<RefCell<Vec<Vec<[f32; 2]>>>>,
    from: Rc<Vec<Vec<[f32; 2]>>>,
    legend: Rc<Cell<f32>>,
    frame: Drawn,
    focus: FocusHandle,
    open: OnPick,
}

impl Stacked {
    pub fn new(
        labels: Vec<SharedString>,
        mut agents: Vec<Agent>,
        metric: Metric,
        open: OnPick,
        cx: &mut Context<Self>,
    ) -> Self {
        sort_agents(&mut agents);
        Self {
            hidden: vec![false; agents.len()],
            data: Rc::new(Data {
                labels,
                agents,
                metric,
            }),
            pointer: Pointer::new(cx),
            grow: Tween::new(1000, cx),
            drawn: Rc::default(),
            from: Rc::default(),
            legend: Rc::new(Cell::new(32.0)),
            frame: Rc::default(),
            focus: cx.focus_handle().tab_stop(true),
            open,
        }
    }

    pub fn hidden_agents(&self) -> Vec<SharedString> {
        let agents = self.data.agents.iter().zip(&self.hidden);
        let hidden = agents.filter(|(_, hidden)| **hidden);
        hidden.map(|(agent, _)| agent.id.clone()).collect()
    }

    /// 同一份報表有新的資料：從目前的高度移動過去，隱藏的 Agent 保持隱藏。
    pub fn show(
        &mut self,
        labels: Vec<SharedString>,
        mut agents: Vec<Agent>,
        cx: &mut Context<Self>,
    ) {
        sort_agents(&mut agents);
        let old = |agent: &Agent| {
            let mut old = self.data.agents.iter();
            old.position(|old| old.id == agent.id)
        };
        let drawn = self.drawn.borrow();
        let from = agents.iter().map(|agent| {
            let bars = old(agent).and_then(|ix| drawn.get(ix));
            bars.cloned().unwrap_or_default()
        });
        self.from = Rc::new(from.collect());
        let hidden = agents.iter();
        let hidden = hidden.map(|agent| old(agent).is_some_and(|ix| self.hidden[ix]));
        self.hidden = hidden.collect();
        drop(drawn);
        if self.data.labels != labels {
            // 只在後面多了幾天時，指到的仍是同一天。
            if !labels.starts_with(&self.data.labels) {
                self.pointer.set(None, cx);
            }
            // 重畫之前滑鼠還會用舊的版面換算位置，指到已經不存在的項目。
            self.frame.take();
        }
        self.data = Rc::new(Data {
            labels,
            agents,
            metric: self.data.metric,
        });
        self.grow = Tween::new(1000, cx);
        cx.notify();
    }

    fn point_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let slot = self.frame.borrow().as_ref().and_then(|(origin, frame)| {
            let at = at - *origin;
            frame.slot_at(point(at.x.into(), at.y.into()))
        });
        self.point_to(slot, cx);
    }

    fn point_to(&mut self, slot: Option<usize>, cx: &mut Context<Self>) {
        if self.pointer.set(slot, cx) {
            cx.notify();
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.data.labels.len().saturating_sub(1);
        let next = self
            .pointer
            .now()
            .map_or(last, |ix| ix.saturating_add_signed(by).min(last));
        self.point_to(Some(next), cx);
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.hidden[ix] = !self.hidden[ix];
        self.from = Rc::new(self.drawn.borrow().clone());
        self.grow = Tween::new(1000, cx);
        cx.notify();
    }

    /// 給螢幕報讀軟體的一句話，內容和提示框相同。
    fn spoken(&self, cx: &App) -> SharedString {
        let Some(day) = self.pointer.now().filter(|_| !self.data.labels.is_empty()) else {
            return "".into();
        };
        let tip = self.data.tip(&self.shown(), day, point(0.0, 0.0), cx);
        tip.spoken()
    }

    fn shown(&self) -> Vec<usize> {
        (0..self.hidden.len())
            .filter(|&ix| !self.hidden[ix])
            .collect()
    }
}

impl Data {
    /// 直接讀資料，不從長條高度反推：`f32` 放不下 16,777,216 以上的每個整數。
    fn value(&self, agent: usize, day: usize) -> f64 {
        self.agents[agent].values.get(day).copied().unwrap_or(0.0)
    }

    fn tip(&self, shown: &[usize], day: usize, at: Point<f32>, cx: &App) -> Tip {
        let mut rows: Vec<_> = shown
            .iter()
            .map(|&agent| (agent, self.value(agent, day)))
            .filter(|row| row.1 > 0.0)
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        let total: f64 = rows.iter().map(|row| row.1).sum();
        Tip {
            title: self.labels[day].clone(),
            rows: rows
                .into_iter()
                .map(|(agent, value)| {
                    let agent = &self.agents[agent];
                    Row {
                        fill: agent.color.alpha(0.72),
                        stroke: agent.color,
                        edge: 1.0,
                        text: format!("{}: {}", agent.name, self.metric.text(value)),
                    }
                })
                .collect(),
            notes: Vec::new(),
            total: Some(format!(
                "{}: {}",
                t(k::AGENT_SHARE_TOTAL_ROW, cx),
                self.metric.text(total)
            )),
            title_size: 14.0,
            size: 13.0,
            radius: 8.0,
            at,
        }
    }
}

struct Painting {
    data: Rc<Data>,
    shown: Vec<usize>,
    pose: Pose<usize>,
    grown: f32,
    from: Rc<Vec<Vec<[f32; 2]>>>,
    drawn: Rc<RefCell<Vec<Vec<[f32; 2]>>>>,
    scale: Scale,
    side: Side,
}

impl Painting {
    fn frame(&self, area: Bounds<Pixels>, top: f32, window: &Window, cx: &App) -> Frame {
        let room = Room {
            width: area.size.width.into(),
            height: area.size.height.into(),
            top,
            right: 0.0,
        };
        let fonts = Fonts {
            value: 11.0,
            date: 11.0,
        };
        Frame::new(room, fonts, &self.side, None, &self.data.labels, window, cx)
    }

    fn paint(&self, origin: Point<Pixels>, frame: &Frame, window: &mut Window, cx: &mut App) {
        let colors = palette(cx);
        let data = &*self.data;
        let sides = (&self.side, None);
        frame.paint(origin, (&data.labels, false), sides, &colors, window, cx);

        // 長條的起點比 0 的格線高半個像素。
        let ground = frame.y(0.0) - 0.5;
        let days = data.labels.len();
        let mut stacked = vec![0.0; days];
        let mut goals = vec![vec![[ground; 2]; days]; data.agents.len()];
        for &agent in &self.shown {
            for day in 0..days {
                let edge = |sum: f64| frame.y(self.scale.share(sum)).min(ground);
                let base = edge(stacked[day]);
                stacked[day] += data.value(agent, day);
                goals[agent][day] = [edge(stacked[day]), base];
            }
        }
        let mut now = goals.clone();
        for (agent, days) in now.iter_mut().enumerate() {
            for (day, bar) in days.iter_mut().enumerate() {
                let from = self.from.get(agent).and_then(|days| days.get(day));
                let from = from.copied().unwrap_or([ground; 2]);
                for (value, from) in bar.iter_mut().zip(from) {
                    *value = from + (*value - from) * self.grown;
                }
            }
        }
        let width = frame.slot() * 0.9 * 0.82;
        for &agent in self.shown.iter().rev() {
            for (day, &[top, base]) in now[agent].iter().enumerate() {
                if data.value(agent, day) <= 0.0 {
                    continue;
                }
                let is_top = !self
                    .shown
                    .iter()
                    .skip_while(|&&other| other != agent)
                    .skip(1)
                    .any(|&other| data.value(other, day) > 0.0);
                let radius = 3f32.min((base - top) / 2.0).max(0.0);
                let radius = if is_top { px(radius) } else { px(0.0) };
                let border = 1f32.min((base - top) / 2.0).max(0.0);
                let plain = data.agents[agent].color;
                let color = mix(plain, hover_color(plain), self.pose.tint(day));
                let left = frame.x(day) - width / 2.0;
                let area = Bounds {
                    origin: origin + point(px(left), px(top)),
                    size: size(px(width), px(base - top)),
                };
                window.paint_quad(quad(
                    area,
                    Corners {
                        top_left: radius,
                        top_right: radius,
                        ..Default::default()
                    },
                    color.alpha(0.72),
                    Edges {
                        top: px(border),
                        left: px(1.0),
                        right: px(1.0),
                        bottom: px(0.0),
                    },
                    color,
                    BorderStyle::Solid,
                ));
            }
        }
        *self.drawn.borrow_mut() = now;

        if let Some(day) = self.pose.item().filter(|&day| day < days) {
            let tops: f32 = self.shown.iter().map(|&agent| goals[agent][day][0]).sum();
            let y = tops / self.shown.len().max(1) as f32;
            let tip = data.tip(&self.shown, day, point(frame.x(day), y), cx);
            if !tip.rows.is_empty() {
                let shift = self.pose.shift(tip.origin(frame, &colors, window, cx));
                let pose = (shift, self.pose.fade);
                tip.paint(origin, frame, pose, &colors, window, cx);
            }
        }
    }
}

impl Render for Stacked {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (data, shown) = (self.data.clone(), self.shown());
        let highest = (0..data.labels.len())
            .map(|day| shown.iter().map(|&agent| data.value(agent, day)).sum())
            .fold(0.0, f64::max);
        let scale = Scale::nice(highest);
        let side = Side {
            ticks: scale
                .ticks
                .iter()
                .map(|tick| (scale.share(*tick), data.metric.tick(*tick)))
                .collect(),
            title: match data.metric {
                Metric::Cost => t(k::COL_COST, cx),
                Metric::Tokens => t(k::COL_TOTAL, cx),
            }
            .into(),
        };
        let items = data
            .agents
            .iter()
            .zip(&self.hidden)
            .map(|(agent, hidden)| Item {
                name: agent.name.clone(),
                fill: agent.color.alpha(0.72),
                stroke: agent.color,
                edge: 1.0,
                shown: !hidden,
            })
            .collect();
        let view = cx.entity().downgrade();
        let toggle = move |ix, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.toggle(ix, cx)).ok();
        };
        let height = self.legend.clone();
        let legend = legend("agent", items, 12.0, height, Rc::new(toggle), window, cx);
        let painting = Painting {
            data,
            shown,
            pose: self.pointer.pose(window, cx),
            grown: ease_out_quart(self.grow.at(window, cx)),
            from: self.from.clone(),
            drawn: self.drawn.clone(),
            scale,
            side,
        };
        let (top, slot) = (self.legend.clone(), self.frame.clone());
        let spoken = self.spoken(cx);
        div()
            .id("agent-trend")
            .test_support()
            .role(Role::Figure)
            .aria_label(t(k::AGENT_TREND_CHART_ARIA, cx))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .tab_index(0)
            .relative()
            .h(px(HEIGHT))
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
                if let Some(day) = this.pointer.now() {
                    let open = this.open.clone();
                    // 回到這張圖時從頭選起，不留著上次點的那一個。
                    this.point_to(None, cx);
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
                        let frame = painting.frame(area, top.get(), window, cx);
                        (frame, painting)
                    },
                    move |area, (frame, painting), window, cx| {
                        painting.paint(area.origin, &frame, window, cx);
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
                    .child(LiveRegion::new("agent-trend-selection", spoken)),
            )
    }
}
