//! What both charts share: the value axis, the grid and the category labels.
//! Values stay `f64` until they become a pixel.
use gpui_kit::{
    App, Bounds, Pixels, SharedString, TextAlign, Window,
    component::{
        ActiveTheme as _,
        plot::{
            Grid, PlotLabel,
            label::{TEXT_SIZE, Text, measure_text_width},
        },
    },
    point, px,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

pub struct Frame {
    /// The plot area, relative to the element.
    pub area: Rect,
    low: f64,
    high: f64,
    ticks: Vec<(f64, SharedString)>,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            area: Rect::default(),
            low: 0.0,
            high: 1.0,
            ticks: Vec::new(),
        }
    }
}

impl Frame {
    /// Measures text, so call it from `Plot::prepaint`.
    pub fn new(
        bounds: Bounds<Pixels>,
        (low, high): (f64, f64),
        text: fn(f64) -> String,
        window: &mut Window,
    ) -> Self {
        let ticks: Vec<_> = ticks(low, high, 5)
            .into_iter()
            .map(|tick| (tick, SharedString::from(text(tick))))
            .collect();
        let widest = ticks
            .iter()
            .map(|tick| measure_text_width(&tick.1, px(TEXT_SIZE), window))
            .fold(0.0, f32::max);
        let (left, top) = (f64::from(widest) + 8.0, 16.0);
        let area = Rect {
            left,
            top,
            width: (f64::from(bounds.size.width) - left - 8.0).max(0.0),
            height: (f64::from(bounds.size.height) - top - 18.0).max(0.0),
        };
        Self {
            area,
            low,
            high,
            ticks,
        }
    }

    pub fn bottom(&self) -> f64 {
        self.area.top + self.area.height
    }

    pub fn y(&self, value: f64) -> f64 {
        self.bottom() - (value - self.low) / (self.high - self.low) * self.area.height
    }

    /// The centre of slot `ix` of `count`.
    pub fn x(&self, ix: usize, count: usize) -> f64 {
        self.area.left + self.area.width / count as f64 * (ix as f64 + 0.5)
    }

    /// The slot under `x`, which is relative to the element.
    pub fn slot_at(&self, x: f64, count: usize) -> Option<usize> {
        let share = (x - self.area.left) / self.area.width;
        (0.0..1.0)
            .contains(&share)
            .then(|| ((share * count as f64) as usize).min(count - 1))
    }

    pub fn contains_y(&self, y: f64) -> bool {
        (self.area.top..=self.bottom()).contains(&y)
    }

    /// The grid, the value labels, and as many of `labels` as fit.
    pub fn paint(
        &self,
        bounds: Bounds<Pixels>,
        labels: &[SharedString],
        window: &mut Window,
        cx: &mut App,
    ) {
        let color = cx.theme().muted_foreground;
        let area = self.area;
        let plot = Bounds {
            origin: bounds.origin + point(px(area.left as f32), px(0.0)),
            size: gpui_kit::size(px(area.width as f32), bounds.size.height),
        };
        Grid::new()
            .y(self.ticks.iter().map(|tick| self.y(tick.0) as f32))
            .stroke(cx.theme().border)
            .paint(&plot, window);

        let half_line = f64::from(TEXT_SIZE) / 2.0;
        let mut texts: Vec<Text> = self
            .ticks
            .iter()
            .map(|(tick, text)| {
                let at = point(
                    px(area.left as f32 - 6.0),
                    px((self.y(*tick) - half_line) as f32),
                );
                Text::new(text.clone(), at, color).align(TextAlign::Right)
            })
            .collect();
        let widest = labels
            .iter()
            .map(|text| measure_text_width(text, px(TEXT_SIZE), window))
            .fold(0.0, f32::max);
        let slot = area.width / labels.len().max(1) as f64;
        let every = ((f64::from(widest) + 12.0) / slot).ceil().max(1.0) as usize;
        texts.extend(labels.iter().enumerate().step_by(every).map(|(ix, text)| {
            let at = point(
                px(self.x(ix, labels.len()) as f32),
                px(self.bottom() as f32 + 4.0),
            );
            Text::new(text.clone(), at, color).align(TextAlign::Center)
        }));
        PlotLabel::new(texts).paint(&bounds, window, cx);
    }
}

/// Round values inside `low..=high`: steps of 1, 2 or 5 times a power of ten.
fn ticks(low: f64, high: f64, count: usize) -> Vec<f64> {
    let rough = (high - low) / count as f64;
    if !rough.is_finite() || rough <= 0.0 {
        return Vec::new();
    }
    let power = 10f64.powf(rough.log10().floor());
    let step = power
        * [1.0, 2.0, 5.0]
            .into_iter()
            .find(|step| step * power >= rough)
            .unwrap_or(10.0);
    ((low / step).ceil() as i64..=(high / step).floor() as i64)
        .map(|n| n as f64 * step)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::ticks;

    #[test]
    fn ticks_are_round_and_inside_the_range() {
        assert_eq!(ticks(0.0, 100.0, 5), [0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
        assert_eq!(ticks(1_234.0, 1_790.0, 5), [1_400.0, 1_600.0]);
        assert!(ticks(3.0, 3.0, 5).is_empty());
        assert!(ticks(0.0, f64::NAN, 5).is_empty());
    }
}
