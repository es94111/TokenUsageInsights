//! 各頁共用的小元件：單行文字、圖示、標誌，以及滑過與鍵盤焦點的狀態。

use crate::{
    agents, assets, i18n, select,
    text::spans::Spans,
    theme::{MONO, SANS, color, palette},
};
use gpui_kit::{
    AnyElement, AnyView, App, Bounds, Div, Element, ElementId, Entity, FocusHandle, FontWeight,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, Img, InspectorElementId,
    InteractiveElement as _, IntoElement, LayoutId, ListOffset, ListState, ParentElement as _,
    Pixels, ScrollEvent, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _,
    Style, Styled as _, StyledImage as _, Svg, TestSupportExt as _, TextRun, WeakFocusHandle,
    Window, WindowId,
    base::{ObservedElement, Transition, animation::cubic_bezier, transition},
    canvas,
    component::tooltip::Tooltip,
    div, fill, img, point, px, size, svg,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher as _},
    rc::Rc,
    time::{Duration, Instant},
};

pub const REGULAR: FontWeight = FontWeight::NORMAL;
pub const MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const SEMIBOLD: FontWeight = FontWeight::SEMIBOLD;
pub const BOLD: FontWeight = FontWeight::BOLD;

/// 用來比較內容有沒有改變。
pub fn print(content: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

/// 原版幾乎所有轉場都用的曲線。
pub fn quart(t: f32) -> f32 {
    cubic_bezier(0.25, 1.0, 0.5, 1.0)(t)
}

/// Tab 依這個順序走過各區，和畫面疊放的先後無關。
#[derive(Clone, Copy)]
pub enum Stop {
    Toggle = 1,
    Sidebar,
    Header,
    Content,
}

pub fn stops<E: gpui_kit::InteractiveElement>(element: E, stop: Stop) -> E {
    element.tab_index(stop as isize).tab_stop(false).tab_group()
}

pub fn row() -> Div {
    div().flex().items_center()
}

pub fn column() -> Div {
    div().flex().flex_col()
}

/// 一行文字。GPUI 沒有字距，行高也只能是整數，所以自己排。
///
/// 基線的算法和 Chrome 相同：字型的上下緣各自取整數；有指定行高時，上方的留白
/// 無條件捨去；沒有指定時，中文字型會把行撐高。
pub struct Label {
    text: SharedString,
    family: &'static str,
    size: f32,
    weight: FontWeight,
    color: Hsla,
    spacing: f32,
    /// `None` 由字型決定，等於 CSS 的 `line-height: normal`。
    height: Option<f32>,
    cut: bool,
    strike: bool,
}

pub fn label(text: impl Into<SharedString>, size: f32, weight: FontWeight, color: Hsla) -> Label {
    Label {
        text: text.into(),
        family: SANS,
        size,
        weight,
        color,
        spacing: 0.0,
        height: None,
        cut: false,
        strike: false,
    }
}

pub fn mono(text: impl Into<SharedString>, size: f32, weight: FontWeight, color: Hsla) -> Label {
    Label {
        family: MONO,
        height: Some(size * 1.25),
        ..label(text, size, weight, color)
    }
}

impl Label {
    pub fn spacing(self, spacing: f32) -> Self {
        Self { spacing, ..self }
    }

    pub fn height(self, height: f32) -> Self {
        let height = Some(height);
        Self { height, ..self }
    }

    pub fn natural(self) -> Self {
        let height = None;
        Self { height, ..self }
    }

    /// 行高，以及基線離行頂多遠。沒有指定行高時，和 Chrome 一樣由用到的字型決定。
    fn line(&self, language: i18n::Lang) -> (f32, f32) {
        // Chrome 把剛好一半的值往下取。
        let edge = |em: f32| (self.size * em - 0.001).round();
        let (ascent, descent) = (edge(i18n::PLEX.0), edge(i18n::PLEX.1));
        if let Some(height) = self.height {
            let lead = (height - ascent - descent) / 2.0;
            return (height, lead.floor() + ascent);
        }
        let Some((above, below, gap)) = i18n::edges(&self.text, language) else {
            return (ascent + descent, ascent);
        };
        let (above, below) = (edge(above), edge(below));
        // 行距平均分在上下兩側。
        let whole = (above + below + self.size * gap).round();
        let above = above + ((whole - above - below) / 2.0).floor();
        let below = whole - above;
        let ascent = ascent.max(above);
        (ascent + descent.max(below), ascent)
    }

    /// 這一行會有多高。
    pub fn tall(&self, cx: &App) -> f32 {
        self.line(i18n::lang(cx)).0
    }

    /// 放不下時縮短並加上「…」。
    pub fn cut(self) -> Self {
        Self { cut: true, ..self }
    }

    pub fn strike(self, strike: bool) -> Self {
        Self { strike, ..self }
    }

    fn shape(&self, text: SharedString, window: &Window, cx: &App) -> Shaped {
        let shown = text.clone();
        let run = TextRun {
            len: text.len(),
            font: i18n::font(self.family, self.weight, cx),
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text, px(self.size), &[run], None);
        let glyphs: usize = line.runs.iter().map(|run| run.glyphs.len()).sum();
        let width = f32::from(line.width) + self.spacing * glyphs as f32;
        let (height, baseline) = self.line(i18n::lang(cx));
        Shaped {
            text: shown,
            line,
            width,
            height,
            baseline,
        }
    }

    pub fn width(&self, window: &Window, cx: &App) -> f32 {
        // 內附的等寬字型每個字都是 0.6em，不用排版就知道寬度。
        if self.family == MONO && self.text.is_ascii() {
            return self.text.len() as f32 * (self.size * 0.6 + self.spacing);
        }
        self.shape(self.text.clone(), window, cx).width
    }

    fn paint_at(&self, shaped: &Shaped, bounds: Bounds<Pixels>, window: &mut Window) {
        let baseline = bounds.origin + point(px(0.0), px(shaped.baseline));
        window.paint_layer(|window| {
            let mut drawn = 0.0;
            for run in &shaped.line.runs {
                for glyph in run.glyphs.iter() {
                    let at = baseline + glyph.position + point(px(drawn * self.spacing), px(0.0));
                    let (font, size) = (run.font_id, px(self.size));
                    // 單一個字畫不出來時略過，不影響其他文字。
                    let _ = if glyph.is_emoji {
                        window.paint_emoji(at, font, glyph.id, size)
                    } else {
                        window.paint_glyph(at, font, glyph.id, size, self.color)
                    };
                    drawn += 1.0;
                }
            }
        });
        if self.strike {
            let line = Bounds {
                origin: baseline - point(px(0.0), px(self.size * 0.35)),
                size: size(px(shaped.width), px(1.0)),
            };
            window.paint_quad(fill(line, self.color));
        }
    }
}

pub struct Shaped {
    /// 實際畫出來的文字，太長時已經縮短。
    text: SharedString,
    line: gpui_kit::ShapedLine,
    width: f32,
    height: f32,
    baseline: f32,
}

impl Shaped {
    /// 每個字的左右緣。縮短過的文字，看不到的部分都算在「…」的位置。
    fn letters(&self, whole: SharedString, spacing: f32) -> select::Letters {
        let line = self.line.clone();
        let kept = (self.text != whole).then(|| self.text.trim_end_matches('…').len());
        Rc::new(move || {
            let spans = Spans::new(&line, spacing);
            match kept {
                Some(kept) => spans.cut(kept, whole.len()),
                None => spans,
            }
        })
    }
}

impl Element for Label {
    type RequestLayoutState = Shaped;
    type PrepaintState = ();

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
    ) -> (LayoutId, Shaped) {
        let shaped = self.shape(self.text.clone(), window, cx);
        let mut style = Style::default();
        style.size.width = px(shaped.width).into();
        style.size.height = px(shaped.height).into();
        style.flex_shrink = 0.0;
        if self.cut {
            style.flex_shrink = 1.0;
            style.min_size.width = px(0.0).into();
            style.max_size.width = gpui_kit::relative(1.0).into();
        }
        (window.request_layout(style, [], cx), shaped)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shaped: &mut Shaped,
        window: &mut Window,
        cx: &mut App,
    ) {
        let room = f32::from(bounds.size.width);
        if self.cut && shaped.width > room + 0.6 {
            let keep = room - self.shape("…".into(), window, cx).width;
            let mut end = shaped.line.index_for_x(px(keep.max(0.0))).unwrap_or(0);
            let cut = |end: usize| format!("{}…", &self.text[..end]).into();
            let mut short = self.shape(cut(end), window, cx);
            // 由右到左的文字不能用位置推算長度，量過仍然太寬就再縮短。
            while short.width > room + 0.6 && end > 0 {
                let fewer = (end as f32 * (keep.max(0.0) / short.width).min(0.9)) as usize;
                end = self.text.floor_char_boundary(fewer);
                short = self.shape(cut(end), window, cx);
            }
            // 截短後可能只剩英文，位置仍照原本的文字。
            *shaped = Shaped {
                height: shaped.height,
                baseline: shaped.baseline,
                ..short
            };
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shaped: &mut Shaped,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let place = Bounds {
            origin: bounds.origin,
            size: size(px(shaped.width), px(shaped.height)),
        };
        // 縮短的文字也要能複製完整的內容。
        let whole = &self.text;
        let letters = || shaped.letters(whole.clone(), self.spacing);
        select::note(whole, place, false, letters, window, cx);
        self.paint_at(shaped, bounds, window);
    }
}

pub fn icon(name: &str, side: f32, color: Hsla) -> Svg {
    svg()
        .path(format!("{}icons/{name}.svg", assets::PREFIX))
        .size(px(side))
        .flex_none()
        .text_color(color)
}

/// `side` 要是有備好的大小：12、14、16、24、30、40、56。
pub fn logo(agent: &str, side: u32, cx: &App) -> Img {
    let file = agents::logo(agent, palette(cx).dark);
    let (stem, kind) = file.rsplit_once('.').unwrap();
    img(SharedString::from(format!(
        "{}logos/{stem}@{side}.{kind}",
        assets::PREFIX
    )))
    .size(px(side as f32))
    .flex_none()
    .object_fit(gpui_kit::ObjectFit::Contain)
}

/// 可以展開的項目前面的三角形，和瀏覽器畫的相同。
pub fn triangle(open: bool, height: f32, tint: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |area, _, window, _| {
            let (w, h) = if open { (8.4, 7.3) } else { (7.3, 8.5) };
            let left = area.origin + point(px(0.0), (area.size.height - px(h)) / 2.0);
            let mut path = gpui_kit::PathBuilder::fill();
            path.move_to(left);
            if open {
                path.line_to(left + point(px(w), px(0.0)));
                path.line_to(left + point(px(w / 2.0), px(h)));
            } else {
                path.line_to(left + point(px(w), px(h / 2.0)));
                path.line_to(left + point(px(0.0), px(h)));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, tint);
            }
        },
    )
    .w(px(14.1))
    .h(px(height))
    .flex_none()
}

/// 瀏覽器畫的勾選方塊。
pub fn check(on: bool, side: f32, cx: &App) -> impl IntoElement + use<> {
    let colors = palette(cx);
    let ink = colors.is(color(0x3b3b3b, 1.0), color(0xffffff, 1.0));
    let (ground, edge) = if on {
        (colors.accent, colors.accent)
    } else {
        (ink, colors.is(color(0x858585, 1.0), color(0x767676, 1.0)))
    };
    let mark = canvas(
        |_, _, _| {},
        move |area, _, window, _| {
            let at =
                |x: f32, y: f32| area.origin + point(area.size.width * x, area.size.height * y);
            let mut path = gpui_kit::PathBuilder::stroke(px(side * 0.125));
            path.move_to(at(0.19, 0.52));
            path.line_to(at(0.4, 0.73));
            path.line_to(at(0.82, 0.27));
            if let Ok(path) = path.build() {
                window.paint_path(path, ink);
            }
        },
    )
    .absolute()
    .inset_0();
    div()
        .relative()
        .size(px(side))
        .flex_none()
        .rounded(px(2.0))
        .border_1()
        .border_color(edge)
        .bg(ground)
        .children(on.then_some(mark))
}

/// 表格與徽章裡的小標誌，外圍有一圈很淡的框。
pub fn framed_logo(agent: &str, side: u32, cx: &App) -> Div {
    div()
        .size(px(side as f32))
        .flex_none()
        .rounded(px(3.0))
        .border_1()
        .border_color(color(0xffffff, 0.15))
        .child(logo(agent, side - 2, cx).rounded(px(2.0)))
}

/// 一個可以點的元件目前的狀態。`t` 從 0（平常）到 1（滑過），中間是轉場。
pub struct Hot {
    id: ElementId,
    pub t: f32,
    pub on: bool,
    /// 用鍵盤移到這裡，要畫出外框。
    pub focused: bool,
    holds: bool,
    hovered: Entity<bool>,
    edge: Rc<Edge>,
    focus: FocusHandle,
}

/// 滑過時會上移的元件。滑鼠停在最下緣時，上移就會離開滑鼠，移回來又碰到，畫面會抖個
/// 不停；從那裡進入時就不上移。
#[derive(Default)]
struct Edge {
    /// 沒有上移時的下緣。
    bottom: Cell<f32>,
    /// 這次畫面上移了多少。
    lift: Cell<f32>,
    still: Cell<bool>,
}

impl Hot {
    /// 清單的一列。自動更新改變順序時，焦點會跟著同一筆內容，不會停在原本的位置。
    pub fn row(
        id: (&'static str, usize),
        ms: u64,
        content: &impl Hash,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let key = ElementId::from((id.0, print(content) as usize));
        // 換了內容就換成那筆內容自己的焦點。
        let focus = window.use_keyed_state((key, "row-focus"), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        });
        let focus = focus.read(cx).clone();
        Self::with_focus(id.into(), ms, focus, window, cx)
    }

    pub fn new(id: impl Into<ElementId>, ms: u64, window: &mut Window, cx: &mut App) -> Self {
        let id = id.into();
        let key = ElementId::from((id.clone(), "focus"));
        let focus = window.use_keyed_state(key, cx, |_, cx| cx.focus_handle().tab_stop(true));
        let focus = focus.read(cx).clone();
        Self::with_focus(id, ms, focus, window, cx)
    }

    fn with_focus(
        id: ElementId,
        ms: u64,
        focus: FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let key = |part: &'static str| ElementId::from((id.clone(), part));
        let hovered = window.use_keyed_state(key("hover"), cx, |_, _| false);
        let edge = window.use_keyed_state(key("edge"), cx, |_, _| Rc::<Edge>::default());
        let edge = edge.read(cx).clone();
        let on = *hovered.read(cx);
        let policy = Transition::new(Duration::from_millis(ms)).ease(quart);
        let target = if on { 1.0 } else { 0.0 };
        let t = transition(key("t"), target, policy, window, cx);
        let holds = focus.is_focused(window);
        let focused = holds && by_keyboard(window);
        Self {
            id,
            t,
            on,
            focused,
            holds,
            hovered,
            edge,
            focus,
        }
    }

    /// 按鈕：可以點、可以用鍵盤移到，裡面的文字不能選取。
    pub fn bind(&self, element: Div) -> ObservedElement<Stateful<Div>> {
        self.bind_row(element.child(select::solid()))
    }

    /// 整列都能點的表格列，文字仍可以選取。
    pub fn bind_row(&self, element: Div) -> ObservedElement<Stateful<Div>> {
        self.watch(element.children(self.holds.then(|| reveal(&self.focus))))
            .track_focus(&self.focus)
            .tab_index(0)
            .cursor_pointer()
    }

    /// 只需要知道滑鼠在不在上面，不能點也不能聚焦。
    pub fn watch(&self, element: Div) -> ObservedElement<Stateful<Div>> {
        element
            .child(self.mark())
            .id(self.id.clone())
            .test_support()
            .on_hover(self.listener())
    }

    /// 自己處理 `on_hover` 的元件，要另外呼叫這個並放入 [`Hot::mark`]。
    pub fn listener(&self) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let (hovered, edge) = (self.hovered.clone(), self.edge.clone());
        move |on, window, cx| {
            if *on {
                let mouse = f32::from(window.mouse_position().y);
                edge.still.set(mouse > edge.bottom.get() - 1.0);
            }
            hovered.update(cx, |state, cx| {
                if *state != *on {
                    *state = *on;
                    cx.notify();
                }
            })
        }
    }

    /// 上移多少，最多 1。
    pub fn lift(&self) -> f32 {
        self.raise(self.t)
    }

    /// 沒有動畫，滑過就直接上移 1。
    pub fn jump(&self) -> f32 {
        self.raise(if self.on { 1.0 } else { 0.0 })
    }

    fn raise(&self, by: f32) -> f32 {
        let by = if self.edge.still.get() { 0.0 } else { by };
        self.edge.lift.set(by);
        by
    }

    /// 記住沒有上移時的下緣。
    pub fn mark(&self) -> impl IntoElement + use<> {
        let edge = self.edge.clone();
        canvas(
            move |bounds, _, _| {
                edge.bottom
                    .set(f32::from(bounds.bottom()) + edge.lift.get())
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// 鍵盤焦點：元件外 2px 處的 2px 主色線。
    pub fn ring(&self, radius: f32, cx: &App) -> Option<Div> {
        self.focused.then(|| ring(radius, cx))
    }

    /// 有框線的元件從框線內側起算，要再往外 1。
    pub fn outer_ring(&self, radius: f32, cx: &App) -> Option<Div> {
        self.ring(radius, cx).map(|ring| ring.m(px(-1.0)))
    }
}

pub fn ring(radius: f32, cx: &App) -> Div {
    div()
        .absolute()
        .top(px(-4.0))
        .left(px(-4.0))
        .right(px(-4.0))
        .bottom(px(-4.0))
        .rounded(px(radius + 4.0))
        .border_2()
        .border_color(palette(cx).accent)
}

/// 外框畫在元件裡面，用在周圍會被裁掉的地方。
pub fn inner_ring(radius: f32, cx: &App) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_2()
        .border_color(palette(cx).accent)
}

/// 記住父元件畫在視窗的哪裡，下拉清單要貼著它。
pub fn remember(place: Place) -> impl gpui_kit::IntoElement {
    canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

pub type Place = Rc<Cell<Bounds<Pixels>>>;

/// 滑鼠停留時顯示完整內容。
pub fn hint(text: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let colors = palette(cx);
        // 和標題列按鈕的說明同一個樣子。
        Tooltip::new(text.clone())
            .max_w(px(560.0))
            .py(px(6.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .border_color(color(0xffffff, 0.12))
            .bg(color(0x111827, 1.0))
            .shadow(colors.floating())
            .text_size(px(12.0))
            .line_height(px(18.0))
            .text_color(color(0xf8fafc, 1.0))
            .build(window, cx)
    }
}

/// 可以捲動的區域。鍵盤焦點移到看不到的元件時，要把它捲進畫面。
#[derive(Clone)]
pub enum Area {
    /// 上下捲動，以及頂端被標題列蓋住的高度。
    Page(ScrollHandle, f32),
    /// 左右捲動的表格。
    Table(ScrollHandle),
    List(ListState),
}

/// 最近是用鍵盤操作，還是按下滑鼠。只移動滑鼠不算，和瀏覽器的 `:focus-visible` 相同。
pub fn by_keyboard(window: &Window) -> bool {
    let id = window.window_handle().window_id();
    window.last_input_was_keyboard() || TRACK.with_borrow(|track| track.keyboard.contains(&id))
}

/// 要放在視窗裡，每次重畫都會更新。
pub fn note_input() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            let id = window.window_handle().window_id();
            if window.last_input_was_keyboard() {
                TRACK.with_borrow_mut(|track| track.keyboard.insert(id));
            }
            // 直接聽視窗的事件，清單或抽屜蓋在上面時也收得到。
            window.on_mouse_event(move |_: &gpui_kit::MouseDownEvent, phase, window, _| {
                let mine = phase.capture();
                if mine && TRACK.with_borrow_mut(|track| track.keyboard.remove(&id)) {
                    window.refresh();
                }
            });
        },
    )
    .absolute()
}

#[derive(Default)]
struct Track {
    /// 目前以鍵盤操作的視窗。
    keyboard: HashSet<WindowId>,
    /// 目前正在排版的元件在哪些區域裡，由外到內。
    areas: Vec<Area>,
    /// 下一個焦點一定要捲進畫面的視窗，即使剛才是用滑鼠。
    show: HashSet<WindowId>,
    /// 每個視窗上次捲到的焦點。共用一份的話，兩個視窗會互相蓋掉，永遠重畫不完。
    last: HashMap<WindowId, WeakFocusHandle>,
}

thread_local! {
    static TRACK: RefCell<Track> = RefCell::default();
}

/// 放在捲動內容的最前面，之後到 [`leave`] 為止的元件都屬於這個區域。
pub fn enter(area: Area) -> impl IntoElement {
    canvas(
        move |_, _, _| TRACK.with_borrow_mut(|track| track.areas.push(area)),
        |_, _, _, _| {},
    )
    .absolute()
}

pub fn leave() -> impl IntoElement {
    canvas(
        |_, _, _| {
            TRACK.with_borrow_mut(|track| track.areas.pop());
        },
        |_, _, _, _| {},
    )
    .absolute()
}

/// 上一次滾輪的時間，以及捲的是不是裡面的清單。
pub type Wheel = Rc<Cell<Option<(Instant, bool)>>>;

/// 整頁裡面還有會捲動的清單時，同一次滾輪只捲其中一個，和瀏覽器相同：從哪一個開始，停下來
/// 之前就一直是它。捲整頁時經過清單不會卡住，清單捲到底也不會突然捲動整頁。
///
/// 要放在清單的前面，讓清單先處理事件。
pub fn hold_wheel(list: ListState, last: Wheel) -> impl IntoElement {
    /// 隔多久沒有動才算另一次，和 Chrome 相同。
    const PAUSE: Duration = Duration::from_millis(500);
    let listen = move |_: Bounds<Pixels>, area: Hitbox, window: &mut Window, _: &mut App| {
        let before = Cell::new(ListOffset::default());
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            let by = event.delta.pixel_delta(px(20.0)).y;
            if by == px(0.0) {
                return;
            }
            if phase.capture() {
                before.set(list.logical_scroll_top());
                let now = cx.background_executor().now();
                let over = area.should_handle_scroll(window);
                // 滑鼠離開清單就換成捲整頁。
                let going = last.get().filter(|(at, inside)| {
                    now.saturating_duration_since(*at) < PAUSE && (over || !inside)
                });
                let inside = going.map_or_else(
                    || {
                        let at = -list.scroll_px_offset_for_scrollbar().y;
                        let room = list.max_offset_for_scrollbar().y - at;
                        over && if by < px(0.0) { room } else { at } > px(0.5)
                    },
                    |last| last.1,
                );
                last.set(Some((now, inside)));
            } else if last.get().is_some_and(|last| last.1) {
                cx.stop_propagation();
            } else if list.logical_scroll_top() != before.get() {
                list.scroll_to(before.get());
            }
        });
    };
    let area = |bounds, window: &mut Window, _: &mut App| {
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    };
    canvas(area, listen).absolute().inset_0()
}

/// 清單是不是已經捲到底。[`ListState::is_scrolled_to_end`] 要每一列都量過才知道，很長的
/// 清單量不完，所以只看目前位置以下的列。
pub fn is_at_end(list: &ListState) -> bool {
    let bottom = list.viewport_bounds().bottom() + px(1.0);
    (list.logical_scroll_top().item_ix..list.item_count()).all(|ix| {
        let row = list.bounds_for_item(ix);
        row.is_some_and(|row| row.bottom() <= bottom)
    })
}

/// 程式自己移動焦點時使用，例如指出填錯的欄位：不管剛才用什麼操作，都捲進畫面。
pub fn show_focus(window: &Window) {
    let id = window.window_handle().window_id();
    TRACK.with_borrow_mut(|track| {
        track.last.remove(&id);
        track.show.insert(id);
    });
}

/// 焦點移到這個元件時，把它捲進畫面。用滑鼠點的本來就看得到。
pub fn reveal(focus: &FocusHandle) -> impl IntoElement + use<> {
    let focus = focus.clone();
    canvas(
        move |bounds, window, cx| {
            let id = window.window_handle().window_id();
            let areas = TRACK.with_borrow_mut(|track| {
                if track.last.get(&id).is_some_and(|last| *last == focus) {
                    return Vec::new();
                }
                track.last.insert(id, focus.downgrade());
                let show = track.show.remove(&id);
                if show || window.last_input_was_keyboard() || track.keyboard.contains(&id) {
                    track.areas.clone()
                } else {
                    Vec::new()
                }
            });
            if !areas.is_empty() {
                window.defer(cx, move |window, _| {
                    scroll_into_view(bounds, areas);
                    window.refresh();
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// 要移動多少，`start..end` 才會在 `from..to` 裡；放不下時對齊開頭。
fn shift((start, end): (Pixels, Pixels), (from, to): (Pixels, Pixels)) -> Pixels {
    if start < from || end - start > to - from {
        from - start
    } else if end > to {
        to - end
    } else {
        px(0.0)
    }
}

fn scroll_into_view(mut target: Bounds<Pixels>, areas: Vec<Area>) {
    /// 和邊緣保持的距離。
    const SPACE: Pixels = px(16.0);
    /// 表格的內距；第一欄的文字才不會貼著外框。
    const EDGE: Pixels = px(12.0);
    for area in areas.into_iter().rev() {
        let view = match area {
            Area::Page(scroll, covered) => {
                let view = scroll.bounds();
                let (top, end) = (view.top() + px(covered), view.bottom());
                let by = shift((target.top() - SPACE, target.bottom() + SPACE), (top, end));
                let mut offset = scroll.offset();
                let y = (offset.y + by).clamp(-scroll.max_offset().y, px(0.0));
                target.origin.y += y - offset.y;
                offset.y = y;
                scroll.set_offset(offset);
                view
            }
            Area::Table(scroll) => {
                let view = scroll.bounds();
                let by = shift(
                    (target.left() - EDGE, target.right() + EDGE),
                    (view.left(), view.right()),
                );
                let mut offset = scroll.offset();
                let x = (offset.x + by).clamp(-scroll.max_offset().x, px(0.0));
                target.origin.x += x - offset.x;
                offset.x = x;
                scroll.set_offset(offset);
                view
            }
            Area::List(list) => {
                let view = list.viewport_bounds();
                let by = shift((target.top(), target.bottom()), (view.top(), view.bottom()));
                list.scroll_by(-by);
                target.origin.y += by;
                view
            }
        };
        // 外層只需要顯示在內層裡看得到的部分。
        target = target.intersect(&view);
    }
}

/// 自己管理焦點的元件：捲進畫面，並在用鍵盤操作時畫出外框。
pub fn focus_marks(focus: &FocusHandle, radius: f32, window: &Window, cx: &App) -> Vec<AnyElement> {
    let mut marks = Vec::new();
    if focus.is_focused(window) {
        marks.push(reveal(focus).into_any_element());
        if by_keyboard(window) {
            marks.push(ring(radius, cx).into_any_element());
        }
    }
    marks
}

/// 名稱來自記錄檔。換行會讓文字排版出錯，過長則拖慢畫面；看不見的字元要寫出來，否則
/// 改變方向的字元會讓後面的文字反過來，蓋住旁邊的按鈕。
pub fn one_line(text: &str) -> String {
    let plain = |c: char| if c.is_control() { ' ' } else { c };
    let text: String = text.chars().take(200).map(plain).collect();
    crate::text::markdown::visible(&text)
}

/// `start` 之後第 `ix` 列的高度。版面只能對齊到半個像素，逐列各自取整數會讓
/// 長表格越差越多。
pub fn slot(start: f32, height: f32, ix: usize) -> f32 {
    let edge = |ix: usize| ((start + height * ix as f32) * 2.0).round() / 2.0;
    edge(ix + 1) - edge(ix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_in_names_are_written_out() {
        assert_eq!(one_line("a\nb\u{202e}txt.exe"), "a b⟨U+202E⟩txt.exe");
        assert_eq!(one_line(&"字".repeat(300)).chars().count(), 200);
    }

    #[test]
    fn rows_of_a_long_table_add_up() {
        let total: f32 = (0..30).map(|ix| slot(32.891, 35.406, ix)).sum();
        assert_eq!(total, 1062.0);
    }

    #[test]
    fn lines_match_the_boxes_chrome_reports() {
        use i18n::Lang::{En, Ja, Ko, ZhTw};
        let line = |text: &'static str, size, height: Option<f32>, language| {
            let text = label(text, size, REGULAR, Hsla::default());
            Label { height, ..text }.line(language)
        };
        let fixed = line("2026-11", 28.0, Some(32.1875), ZhTw);
        assert_eq!(fixed, (32.1875, 26.0));
        for (text, size, language, expected) in [
            ("Codex", 12.0, ZhTw, (15.0, 12.0)),
            ("當月每日彙總", 15.68, ZhTw, (22.0, 17.0)),
            ("資料載入中…", 13.6, ZhTw, (19.0, 14.0)),
            ("全部 Agent", 12.8, ZhTw, (18.0, 14.0)),
            ("Usage · 5…", 15.68, En, (20.0, 16.0)),
            ("Usage", 20.0, En, (25.0, 20.0)),
            ("用量", 11.0, En, (16.0, 12.0)),
            ("使用量の分布", 10.0, Ja, (15.0, 11.0)),
            ("使用量の分布", 13.12, Ja, (21.0, 15.0)),
            ("使用量の分布", 14.4, Ja, (22.0, 16.0)),
            ("使用量の分布", 15.68, Ja, (24.0, 18.0)),
            ("사용량 분석", 11.0, Ko, (14.0, 11.0)),
            ("사용량 분석", 12.0, Ko, (16.0, 12.0)),
            ("사용량 분석", 15.68, Ko, (21.0, 16.0)),
        ] {
            assert_eq!(line(text, size, None, language), expected, "{text} {size}");
        }
    }

    #[test]
    fn names_from_logs_become_one_short_line() {
        assert_eq!(one_line("a\nb\tc"), "a b c");
        assert_eq!(one_line(&"字".repeat(500)).chars().count(), 200);
    }
}
