//! 選取並複製報表上的文字，和網頁一樣可以跨越表格與卡片。
//!
//! 文字畫出來時記下內容與位置，拖曳滑鼠時由這裡決定選到哪些。位置都換算成捲動內容裡的
//! 座標，捲動後仍指著同樣的文字；報表的內容改變時要呼叫 [`Ground::clear`]。

use crate::theme::palette;
use gpui_kit::{
    App, Bounds, CursorStyle, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollHandle, SharedString, Styled as _, Window, WindowId, canvas,
    fill, point, px, size,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    rc::Rc,
};

/// 移動超過這個距離才算拖曳，手抖不會變成選取。
const SLACK: f32 = 4.0;

/// 每個字的起點：在文字裡的位置與離左緣的距離，最後一個是結尾。
pub type Stops = Rc<dyn Fn() -> Vec<(usize, f32)>>;

/// 畫出來的一行文字。
#[derive(Clone)]
struct Line {
    text: SharedString,
    place: Bounds<Pixels>,
    /// 沒有被裁掉的部分。
    seen: Bounds<Pixels>,
    stops: Stops,
    /// 段落折行，下一行接在後面，中間沒有換行。
    flows: bool,
}

impl Line {
    fn x(&self, at: usize) -> f32 {
        let stops = (self.stops)();
        let found = stops.iter().find(|stop| stop.0 >= at);
        found.or(stops.last()).map_or(0.0, |stop| stop.1)
    }

    /// 離 `x` 最近的字與字之間。
    fn index(&self, x: Pixels) -> usize {
        let x = f32::from(x - self.place.left());
        let stops = (self.stops)();
        let near = stops
            .iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()));
        near.map_or(0, |stop| stop.0)
    }

    fn middle(&self) -> f32 {
        f32::from(self.place.center().y)
    }

    /// 同一行文字在每一格畫面都相同，用來避免重複。
    fn key(&self) -> (i32, i32) {
        let at = |value: Pixels| (f32::from(value) * 2.0).round() as i32;
        (at(self.place.top()), at(self.place.left()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Letter,
    /// 連按兩下。
    Word,
    /// 連按三下。
    Line,
}

#[derive(Clone, Copy)]
struct Range {
    from: Point<Pixels>,
    to: Point<Pixels>,
    unit: Unit,
}

impl Range {
    /// 這一行選到的文字範圍。
    fn within(&self, line: &Line) -> Option<(usize, usize)> {
        if self.unit != Unit::Letter {
            let inside = line.seen.contains(&self.from);
            return inside.then(|| around(&line.text, line.index(self.from.x), self.unit));
        }
        let (from, to) = if (self.from.y, self.from.x) <= (self.to.y, self.to.x) {
            (self.from, self.to)
        } else {
            (self.to, self.from)
        };
        let (top, bottom) = (line.place.top(), line.place.bottom());
        let level = |spot: Point<Pixels>| (top..bottom).contains(&spot.y);
        let end = line.text.len();
        let found = match (level(from), level(to)) {
            // 起點與終點在同一行時，只看左右。
            (true, true) => {
                let (left, right) = (from.x.min(to.x), from.x.max(to.x));
                (line.index(left), line.index(right))
            }
            (true, false) => (line.index(from.x), end),
            (false, true) => (0, line.index(to.x)),
            (false, false) if from.y < top && to.y >= bottom => (0, end),
            _ => return None,
        };
        (found.0 < found.1).then_some(found)
    }
}

fn around(text: &str, at: usize, unit: Unit) -> (usize, usize) {
    use unicode_segmentation::UnicodeSegmentation as _;
    if unit == Unit::Line {
        return (0, text.len());
    }
    let mut words = text.split_word_bound_indices();
    let word = words.find(|(ix, word)| (*ix..ix + word.len()).contains(&at));
    let word = word.or_else(|| text.split_word_bound_indices().next_back());
    word.map_or((at, at), |(ix, word)| (ix, ix + word.len()))
}

#[derive(Default)]
struct State {
    scroll: ScrollHandle,
    width: Pixels,
    /// 這一格畫面正在收集的，以及上一格完整的。
    lines: Vec<Line>,
    shown: Vec<Line>,
    /// 按鈕與圖表：裡面的文字不能選，也不能從這裡開始拖曳。
    solid: Vec<Bounds<Pixels>>,
    blocked: Vec<Bounds<Pixels>>,
    range: Option<Range>,
    /// 選到的每一行。長表格只畫看得到的列，捲出去的也要能複製。
    kept: BTreeMap<(i32, i32), Line>,
    /// 滑鼠還按著，以及有沒有移動過。
    pressed: bool,
    dragged: bool,
    /// 滑鼠在文字上面。
    over: bool,
}

impl State {
    /// 真的選到東西的範圍；只是按下時還沒有。
    fn chosen(&self) -> Option<&Range> {
        let range = self.range.as_ref();
        range.filter(|range| self.dragged || range.unit != Unit::Letter)
    }

    fn drop_range(&mut self) -> bool {
        let had = self.chosen().is_some();
        self.range = None;
        self.dragged = false;
        self.kept.clear();
        had
    }

    /// 由上到下，同一列的各欄用 Tab 隔開，貼到試算表會分成各欄。
    fn text(&self) -> String {
        let Some(range) = self.chosen() else {
            return String::new();
        };
        let mut found: Vec<_> = (self.kept.values())
            .filter_map(|line| {
                let (from, to) = range.within(line)?;
                let part = line.text.get(from..to)?;
                let flows = line.flows && to == line.text.len();
                (!part.trim().is_empty()).then_some((line, part, flows))
            })
            .collect();
        found.sort_by(|a, b| a.0.middle().total_cmp(&b.0.middle()));
        // 中心高度相近的算同一列。
        let mut rows: Vec<Vec<(&Line, &str, bool)>> = Vec::new();
        for item in found {
            let row = rows.last_mut().filter(|row| {
                let first = row[0].0;
                let height = f32::from(first.place.size.height);
                (first.middle() - item.0.middle()).abs() < height * 0.5
            });
            match row {
                Some(row) => row.push(item),
                None => rows.push(vec![item]),
            }
        }
        let mut text = String::new();
        for mut row in rows {
            let left = |line: &Line| f32::from(line.place.left());
            row.sort_by(|a, b| left(a.0).total_cmp(&left(b.0)));
            let parts: Vec<_> = row.iter().map(|item| item.1).collect();
            text.push_str(&parts.join("\t"));
            if !(row.len() == 1 && row[0].2) {
                text.push('\n');
            }
        }
        text.trim_end_matches('\n').to_string()
    }
}

/// 一個可以選取文字的區域，例如報表內容或側欄。
#[derive(Clone, Default)]
pub struct Ground(Rc<RefCell<State>>);

thread_local! {
    /// 正在畫哪一個區域；不在區域裡的文字不能選。
    static NOW: RefCell<Vec<Ground>> = const { RefCell::new(Vec::new()) };
    /// 剛剛是拖曳的視窗，放開滑鼠時不算點擊。
    static DRAGGED: RefCell<HashSet<WindowId>> = RefCell::default();
}

/// 這次放開滑鼠是選取文字的結束，不要當成點擊。
pub fn was_dragged(window: &Window) -> bool {
    let id = window.window_handle().window_id();
    DRAGGED.with_borrow(|dragged| dragged.contains(&id))
}

fn now() -> Option<Ground> {
    NOW.with_borrow(|now| now.last().cloned())
}

/// 記下一行文字並畫出選取的底色。要在畫文字之前呼叫。
pub fn note(
    text: &SharedString,
    bounds: Bounds<Pixels>,
    flows: bool,
    stops: impl FnOnce() -> Stops,
    window: &mut Window,
    cx: &App,
) {
    let Some(ground) = now().filter(|_| !text.is_empty()) else {
        return;
    };
    let mut state = ground.0.borrow_mut();
    let scroll = state.scroll.offset();
    let place = bounds - scroll;
    let middle = place.center();
    if state.solid.iter().any(|solid| solid.contains(&middle)) {
        return;
    }
    let line = Line {
        text: text.clone(),
        place,
        seen: bounds.intersect(&window.content_mask().bounds) - scroll,
        stops: stops(),
        flows,
    };
    let chosen = state.chosen().and_then(|range| range.within(&line));
    if let Some((from, to)) = chosen {
        let (left, right) = (line.x(from), line.x(to));
        let area = Bounds {
            origin: bounds.origin + point(px(left), px(0.0)),
            size: size(px(right - left), bounds.size.height),
        };
        window.paint_quad(fill(area, palette(cx).accent.alpha(0.32)));
        state.kept.insert(line.key(), line.clone());
    }
    state.lines.push(line);
}

/// 放在按鈕或圖表的最前面：這一塊不能選取文字。
pub fn solid() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |bounds, _, _, _| {
            if let Some(ground) = now() {
                let mut state = ground.0.borrow_mut();
                let scroll = state.scroll.offset();
                state.solid.push(bounds - scroll);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// 區域的結尾。
pub fn leave() -> impl IntoElement {
    let done = |_, _, _: &mut Window, _: &mut App| {
        NOW.with_borrow_mut(|now| now.pop());
    };
    canvas(|_, _, _| {}, done).absolute()
}

impl Ground {
    pub fn clear(&self) {
        self.0.borrow_mut().drop_range();
    }

    /// 正在拖曳，這時不要更換內容。
    pub fn is_busy(&self) -> bool {
        self.0.borrow().pressed
    }

    /// 選到的文字；沒有選取時是 `None`。
    pub fn text(&self) -> Option<String> {
        Some(self.0.borrow().text()).filter(|text| !text.is_empty())
    }

    /// 放在區域內容的最前面，到 [`leave`] 為止的文字都可以選。範圍是放進去的那個元件。
    pub fn enter(&self, scroll: &ScrollHandle) -> impl IntoElement + use<> {
        self.0.borrow_mut().scroll = scroll.clone();
        Enter(self.clone())
    }
}

struct Enter(Ground);

impl Element for Enter {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = gpui_kit::Style {
            position: gpui_kit::Position::Absolute,
            inset: gpui_kit::Edges::all(px(0.0).into()),
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Hitbox {
        // 排在內容之前，按鈕與圖表會蓋在它上面。
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        area: &mut Hitbox,
        window: &mut Window,
        _: &mut App,
    ) {
        NOW.with_borrow_mut(|now| now.push(self.0.clone()));
        let mut state = self.0.0.borrow_mut();
        state.shown = std::mem::take(&mut state.lines);
        state.blocked = std::mem::take(&mut state.solid);
        // 寬度改變後文字會重新排列，原本的位置就不對了。
        if std::mem::replace(&mut state.width, bounds.size.width) != bounds.size.width {
            state.drop_range();
        }
        // 可以點的地方畫在後面，維持原本的游標。
        if state.over {
            window.set_cursor_style(CursorStyle::IBeam, area);
        }
        drop(state);
        self.listen(area, window);
    }
}

impl Enter {
    fn listen(&self, area: &Hitbox, window: &mut Window) {
        let id = window.window_handle().window_id();
        let (state, inside) = (self.0.0.clone(), area.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
            if event.button != MouseButton::Left {
                return;
            }
            let mut state = state.borrow_mut();
            if phase.capture() {
                DRAGGED.with_borrow_mut(|dragged| dragged.remove(&id));
                // 按在任何地方都會取消原本的選取；按住 Shift 是延伸。
                if !event.modifiers.shift && state.drop_range() {
                    window.refresh();
                }
                return;
            }
            let spot = event.position - state.scroll.offset();
            let blocked = state.blocked.iter().any(|solid| solid.contains(&spot));
            // 可以聚焦的列也會處理這個事件，所以只看是不是按在按鈕或圖表上。
            if blocked || !inside.is_hovered(window) {
                return;
            }
            state.pressed = true;
            if let Some(range) = state.range.as_mut().filter(|_| event.modifiers.shift) {
                (range.to, range.unit) = (spot, Unit::Letter);
                state.dragged = true;
                window.refresh();
                return;
            }
            let unit = match event.click_count {
                0 | 1 => Unit::Letter,
                2 => Unit::Word,
                _ => Unit::Line,
            };
            state.range = Some(Range {
                from: spot,
                to: spot,
                unit,
            });
            if unit != Unit::Letter {
                window.refresh();
            }
        });

        let (state, inside) = (self.0.0.clone(), area.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
            if !phase.capture() {
                return;
            }
            let mut state = state.borrow_mut();
            let spot = event.position - state.scroll.offset();
            let over = inside.is_hovered(window)
                && state.shown.iter().any(|line| line.seen.contains(&spot));
            if std::mem::replace(&mut state.over, over) != over {
                window.refresh();
            }
            if !state.pressed || event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            let dragged = state.dragged;
            let Some(range) = state.range.as_mut() else {
                return;
            };
            let moved = (spot.x - range.from.x)
                .abs()
                .max((spot.y - range.from.y).abs());
            if !dragged && f32::from(moved) < SLACK {
                return;
            }
            (range.to, range.unit) = (spot, Unit::Letter);
            state.dragged = true;
            DRAGGED.with_borrow_mut(|dragged| dragged.insert(id));
            window.refresh();
        });

        let state = self.0.0.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
            if phase.capture() {
                state.borrow_mut().pressed = false;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, left: f32, top: f32) -> Line {
        let stops: Vec<_> = (0..=text.len())
            .filter(|ix| text.is_char_boundary(*ix))
            .map(|ix| (ix, ix as f32 * 10.0))
            .collect();
        let place = Bounds {
            origin: point(px(left), px(top)),
            size: size(px(text.len() as f32 * 10.0), px(20.0)),
        };
        Line {
            text: text.to_string().into(),
            place,
            seen: place,
            stops: Rc::new(move || stops.clone()),
            flows: false,
        }
    }

    fn chosen(lines: Vec<Line>, from: (f32, f32), to: (f32, f32), unit: Unit) -> String {
        let spot = |(x, y)| point(px(x), px(y));
        let state = State {
            kept: lines.into_iter().map(|line| (line.key(), line)).collect(),
            range: Some(Range {
                from: spot(from),
                to: spot(to),
                unit,
            }),
            dragged: unit == Unit::Letter,
            ..State::default()
        };
        state.text()
    }

    fn table() -> Vec<Line> {
        vec![
            line("Date", 0.0, 0.0),
            line("Cost", 200.0, 1.0),
            line("12-01", 0.0, 40.0),
            line("$1.50", 200.0, 40.0),
            line("12-02", 0.0, 80.0),
        ]
    }

    #[test]
    fn a_drag_follows_the_reading_order() {
        let drag = |from, to| chosen(table(), from, to, Unit::Letter);
        // 從第一列中間拖到第二列的金額，往回拖的結果相同。
        assert_eq!(drag((20.0, 10.0), (230.0, 50.0)), "te\tCost\n12-01\t$1.");
        assert_eq!(drag((230.0, 50.0), (20.0, 10.0)), "te\tCost\n12-01\t$1.");
        assert_eq!(drag((0.0, 50.0), (20.0, 50.0)), "12");
        assert_eq!(drag((0.0, 30.0), (0.0, 110.0)), "12-01\t$1.50\n12-02");
        assert_eq!(drag((0.0, 200.0), (50.0, 300.0)), "");
    }

    #[test]
    fn two_clicks_take_a_word_and_three_the_line() {
        let click = |at, unit| chosen(table(), at, at, unit);
        assert_eq!(click((5.0, 50.0), Unit::Word), "12");
        assert_eq!(click((5.0, 50.0), Unit::Line), "12-01");
        assert_eq!(click((500.0, 50.0), Unit::Word), "");
    }

    #[test]
    fn a_wrapped_paragraph_stays_one_line() {
        let mut first = line("one two ", 0.0, 0.0);
        first.flows = true;
        let lines = vec![first, line("three", 0.0, 20.0), line("next", 0.0, 60.0)];
        let text = chosen(lines, (0.0, 5.0), (40.0, 70.0), Unit::Letter);
        assert_eq!(text, "one two three\nnext");
    }
}
