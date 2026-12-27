//! Usage per day or month, stacked by agent.
use super::{CONTEXT, Earlier, Later, Reset, frame::Frame};
use crate::{
    calc::format,
    i18n::{k, t},
};
use gpui_kit::{
    AnyElement, App, Bounds, Context, ElementId, FocusHandle, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Point, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, h_flex,
        live_region::LiveRegion,
        plot::{
            IntoPlot, Plot,
            shape::Bar,
            tooltip::{CrossLine, Tooltip, TooltipState},
        },
        v_flex,
    },
    div, point,
    prelude::FluentBuilder as _,
    px,
};
use std::rc::Rc;

pub struct Agent {
    /// Such as `claude`; decides the order of equal totals.
    pub id: SharedString,
    pub name: SharedString,
    pub color: Hsla,
    /// One value per bucket.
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

    fn tick(self) -> fn(f64) -> String {
        match self {
            Self::Cost => format::compact_cost,
            Self::Tokens => format::token,
        }
    }
}

/// `renderAgentTrendChart` on the web page: the agent with the largest total is at
/// the bottom, and equal totals sort by id.
pub fn sort_agents(agents: &mut [Agent]) {
    let total = |agent: &Agent| agent.values.iter().sum::<f64>();
    agents.sort_by(|a, b| total(b).total_cmp(&total(a)).then_with(|| a.id.cmp(&b.id)));
}

pub struct AgentTrend {
    labels: Rc<[SharedString]>,
    agents: Rc<[Agent]>,
    metric: Metric,
    /// Switched off in the legend.
    hidden: Vec<bool>,
    selected: Option<usize>,
    focus: FocusHandle,
}

impl AgentTrend {
    pub fn new(
        labels: Vec<SharedString>,
        mut agents: Vec<Agent>,
        metric: Metric,
        cx: &mut Context<Self>,
    ) -> Self {
        sort_agents(&mut agents);
        Self {
            labels: labels.into(),
            hidden: vec![false; agents.len()],
            agents: agents.into(),
            metric,
            selected: None,
            focus: cx.focus_handle(),
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.labels.len().saturating_sub(1);
        self.selected = Some(
            self.selected
                .map_or(last, |ix| ix.saturating_add_signed(by).min(last)),
        );
        cx.notify();
    }

    fn plot(&self) -> StackPlot {
        let agents = (0..self.agents.len())
            .filter(|&ix| !self.hidden[ix])
            .collect();
        StackPlot {
            labels: self.labels.clone(),
            agents: self.agents.clone(),
            shown: agents,
            metric: self.metric,
            selected: self.selected,
            frame: Frame::default(),
        }
    }
}

impl Render for AgentTrend {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let plot = self.plot();
        let status: SharedString = match self.selected.filter(|&ix| ix < self.labels.len()) {
            Some(ix) => {
                let rows = plot.rows(ix).into_iter().map(|(agent, value)| {
                    format!("{} {}", self.agents[agent].name, self.metric.text(value))
                });
                let rows: Vec<_> = rows.collect();
                format!(
                    "{} · {} · {} {}",
                    self.labels[ix],
                    rows.join(" · "),
                    t(k::AGENT_SHARE_TOTAL_ROW, cx),
                    self.metric.text(plot.total(ix))
                )
                .into()
            }
            None => "← →".into(),
        };
        let ring = cx.theme().ring;
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .children(self.agents.iter().enumerate().map(|(ix, agent)| {
                        let shown = !self.hidden[ix];
                        h_flex()
                            .id(("agent", ix))
                            .test_support()
                            .role(Role::Switch)
                            .aria_label(agent.name.clone())
                            .aria_toggled(shown.into())
                            .tab_index(0)
                            .gap_1()
                            .text_xs()
                            .rounded_sm()
                            .cursor_pointer()
                            .focus_visible(|style| style.bg(ring.opacity(0.3)))
                            .when(!shown, |item| item.line_through().opacity(0.6))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hidden[ix] = !this.hidden[ix];
                                cx.notify();
                            }))
                            .child(div().size_3().rounded_xs().bg(agent.color))
                            .child(agent.name.clone())
                    })),
            )
            .child(
                div()
                    .id("agent-trend")
                    .test_support()
                    .role(Role::Figure)
                    .aria_label(t(k::AGENT_TREND_CHART_ARIA, cx))
                    .key_context(CONTEXT)
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .h(px(260.0))
                    .rounded_md()
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .focus_visible(|style| style.border_color(ring))
                    .on_action(cx.listener(|this, _: &Earlier, _, cx| this.step(-1, cx)))
                    .on_action(cx.listener(|this, _: &Later, _, cx| this.step(1, cx)))
                    .on_action(cx.listener(|this, _: &Reset, _, cx| {
                        this.selected = None;
                        cx.notify();
                    }))
                    .child(plot),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(LiveRegion::new("agent-trend-selection", status)),
            )
    }
}

#[derive(IntoPlot)]
struct StackPlot {
    labels: Rc<[SharedString]>,
    agents: Rc<[Agent]>,
    /// The agents to stack, from the bottom.
    shown: Vec<usize>,
    metric: Metric,
    selected: Option<usize>,
    frame: Frame,
}

impl StackPlot {
    /// Read from the data, never back from the bar heights: those are `f32`,
    /// which cannot hold every whole number above 16,777,216.
    fn value(&self, agent: usize, bucket: usize) -> f64 {
        self.agents[agent]
            .values
            .get(bucket)
            .copied()
            .unwrap_or(0.0)
    }

    /// Added up from the largest, in the order of the page's tooltip.
    fn total(&self, bucket: usize) -> f64 {
        self.rows(bucket).iter().map(|row| row.1).sum()
    }

    /// The tooltip's rows: agents with usage, largest first.
    fn rows(&self, bucket: usize) -> Vec<(usize, f64)> {
        let mut rows: Vec<_> = self
            .shown
            .iter()
            .map(|&agent| (agent, self.value(agent, bucket)))
            .collect();
        rows.retain(|row| row.1 > 0.0);
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        rows
    }

    fn slot(&self) -> f64 {
        self.frame.area.width / self.labels.len().max(1) as f64
    }
}

impl Plot for StackPlot {
    fn id(&self) -> Option<ElementId> {
        Some("agent-stack".into())
    }

    fn prepaint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut App,
    ) -> Vec<AnyElement> {
        let highest = (0..self.labels.len())
            .map(|ix| self.total(ix))
            .fold(0.0, f64::max);
        let highest = if highest > 0.0 { highest * 1.05 } else { 1.0 };
        self.frame = Frame::new(bounds, (0.0, highest), self.metric.tick(), window);
        Vec::new()
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        self.frame.paint(bounds, &self.labels, window, cx);
        let width = (self.slot() * 0.74).clamp(2.0, 48.0);
        let mut stacked = vec![0.0; self.labels.len()];
        for &agent in &self.shown {
            let bars: Vec<[f32; 3]> = (0..self.labels.len())
                .filter(|&ix| self.value(agent, ix) > 0.0)
                .map(|ix| {
                    let base = self.frame.y(stacked[ix]);
                    stacked[ix] += self.value(agent, ix);
                    let top = self.frame.y(stacked[ix]);
                    // A thin gap keeps neighbours apart without colour.
                    let gap = if base - top > 3.0 { 1.0 } else { 0.0 };
                    [
                        (self.frame.x(ix, self.labels.len()) - width / 2.0) as f32,
                        base as f32,
                        (top + gap) as f32,
                    ]
                })
                .collect();
            let color = self.agents[agent].color;
            Bar::new()
                .data(bars)
                .band_width(width as f32)
                .cross(|bar| Some(bar[0]))
                .base(|bar| bar[1])
                .value(|bar| Some(bar[2]))
                .fill(move |_, _, _| color)
                .paint(&bounds, window, cx);
        }
        if let Some(ix) = self.selected {
            let area = self.frame.area;
            let left = self.frame.x(ix, self.labels.len()) - self.slot() / 2.0;
            let column = Bounds {
                origin: bounds.origin + point(px(left as f32), px(area.top as f32)),
                size: gpui_kit::size(px(self.slot() as f32), px(area.height as f32)),
            };
            window.paint_quad(gpui_kit::outline(
                column,
                cx.theme().ring,
                Default::default(),
            ));
        }
    }

    fn tooltip_state(
        &self,
        position: Point<Pixels>,
        _: Bounds<Pixels>,
        _: &App,
    ) -> Option<TooltipState> {
        if self.labels.is_empty() || !self.frame.contains_y(position.y.into()) {
            return None;
        }
        let ix = self.frame.slot_at(position.x.into(), self.labels.len())?;
        let line = point(px(self.frame.x(ix, self.labels.len()) as f32), position.y);
        Some(TooltipState::new(ix, line, Vec::new()))
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let area = self.frame.area;
        let band = CrossLine::new(state.cross_line)
            .span(area.top as f32, area.height as f32)
            .band(px(self.slot() as f32));
        let mut tooltip = Tooltip::new(cursor, bounds.size)
            .gap(px(8.0))
            .cross_line(band)
            .title(self.labels.get(state.index)?.clone());
        for (agent, value) in self.rows(state.index) {
            let agent = &self.agents[agent];
            tooltip = tooltip.row(agent.color, agent.name.clone(), self.metric.text(value));
        }
        Some(
            tooltip
                .plain_row(
                    t(k::AGENT_SHARE_TOTAL_ROW, cx),
                    self.metric.text(self.total(state.index)),
                )
                .into_any_element(),
        )
    }
}
