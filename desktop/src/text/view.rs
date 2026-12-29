//! 把排好的一頁畫出來，並處理選取、連結與左右捲動。

use super::{
    flow::{self, Piece},
    page::{Page, Placed, Rect, Shape},
};
use crate::{
    chart::Type,
    theme::{color, palette},
};
use gpui_kit::{
    App, Bounds, ContentMask, CursorStyle, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, ScrollEvent, Style, Window, fill,
    outline, point, px, quad, size,
};
use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation as _;

/// 選取的起點與終點：第幾段文字，以及文字裡的位置。
pub type Place = (usize, usize);

/// 同一個視窗裡只有一個選取範圍，可以跨越好幾段文字。
#[derive(Default)]
pub struct Selection {
    start: Option<Place>,
    end: Place,
    dragging: bool,
    /// 目前的滑鼠位置，以及離它最近的文字有多遠。
    moved: Option<Point<Pixels>>,
    away: f32,
    /// 選到的每一段文字，捲出畫面後仍要能複製。
    texts: BTreeMap<usize, Rc<Page>>,
    /// 按下滑鼠時碰到了文字；沒有碰到就取消選取。
    touched: bool,
    /// 這一格畫面捲動過，每一段都要重新和滑鼠比較距離。
    scrolled: bool,
}

pub type Shared = Rc<RefCell<Selection>>;

impl Selection {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn range(&self) -> Option<(Place, Place)> {
        let start = self.start?;
        (start != self.end).then(|| (start.min(self.end), start.max(self.end)))
    }

    /// 第 `ix` 段文字裡選到的範圍。
    fn within(&self, ix: usize, length: usize) -> Range<usize> {
        let Some((from, to)) = self.range().filter(|(a, b)| (a.0..=b.0).contains(&ix)) else {
            return 0..0;
        };
        let start = if from.0 == ix { from.1 } else { 0 };
        let end = if to.0 == ix { to.1 } else { length };
        start.min(length)..end.min(length)
    }

    pub fn text(&self) -> Option<String> {
        self.text_with(|_| Vec::new())
    }

    /// 選到的文字。中間沒有畫過的段落還沒有排版，由 `missing` 提供編號與內容。
    pub fn text_with(
        &self,
        missing: impl FnOnce(Range<usize>) -> Vec<(usize, String)>,
    ) -> Option<String> {
        let (from, to) = self.range()?;
        let mut parts: BTreeMap<_, _> = missing(from.0..to.0 + 1).into_iter().collect();
        for (ix, part) in &mut parts {
            // 起點與終點只選到一部分。
            *part = part[self.within(*ix, part.len())].to_string();
        }
        for (ix, page) in self.texts.range(from.0..=to.0) {
            let range = self.within(*ix, page.text.len());
            parts.insert(*ix, page.text[range].to_string());
        }
        let parts = parts.values().map(|part| part.trim_end_matches('\n'));
        let text = parts.collect::<Vec<_>>().join("\n");
        (!text.is_empty()).then_some(text)
    }

    /// 從第 `from` 段開頭選到 `to`。
    pub fn select(&mut self, from: usize, to: Place) {
        self.clear();
        self.start = Some((from, 0));
        self.end = to;
    }

    /// 正在拖曳時，目前的滑鼠位置。
    pub fn dragging(&self) -> Option<Point<Pixels>> {
        self.moved.filter(|_| self.dragging)
    }

    /// 每一格畫面開始前呼叫。`scrolled` 代表內容移動過。
    pub fn frame(&mut self, scrolled: bool) {
        self.scrolled = scrolled && self.dragging;
        if self.scrolled {
            self.away = f32::MAX;
        }
    }

    /// 按下滑鼠時最先呼叫，最後用 [`Self::is_touched`] 看有沒有按到文字。
    pub fn press(&mut self) {
        self.touched = false;
    }

    pub fn is_touched(&self) -> bool {
        self.touched
    }
}

/// 文字的顏色。
#[derive(Clone, Copy)]
pub struct Ink {
    pub text: Hsla,
    /// 行內程式碼。
    pub strong: Hsla,
}

impl Ink {
    pub fn new(text: Hsla) -> Self {
        Self { text, strong: text }
    }
}

pub type OpenLink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

pub struct View {
    page: Rc<Page>,
    links: Rc<Vec<String>>,
    ix: usize,
    selection: Shared,
    /// 每個可以左右捲動的區域捲了多少。
    slid: Rc<RefCell<Vec<f32>>>,
    ink: Ink,
    open: Option<OpenLink>,
    /// 只顯示，不能選取；滑鼠的動作屬於外層。
    still: bool,
}

impl View {
    pub fn new(
        page: Rc<Page>,
        ix: usize,
        selection: Shared,
        slid: Rc<RefCell<Vec<f32>>>,
        ink: Ink,
    ) -> Self {
        Self {
            page,
            links: Rc::default(),
            ix,
            selection,
            slid,
            ink,
            open: None,
            still: false,
        }
    }

    pub fn still(page: Rc<Page>, ink: Ink) -> Self {
        Self {
            still: true,
            ..Self::new(page, 0, Shared::default(), Rc::default(), ink)
        }
    }

    pub fn links(mut self, links: Rc<Vec<String>>, open: OpenLink) -> Self {
        self.links = links;
        self.open = Some(open);
        self
    }

    fn slide(&self, area: Option<usize>) -> f32 {
        area.and_then(|ix| self.slid.borrow().get(ix).copied())
            .unwrap_or(0.0)
    }

    /// 內容在視窗裡的位置。
    fn bounds(&self, rect: Rect, area: Option<usize>, origin: Point<Pixels>) -> Bounds<Pixels> {
        let corner = point(px(rect.x - self.slide(area)), px(rect.y));
        Bounds {
            origin: origin + corner,
            size: size(px(rect.w), px(rect.h)),
        }
    }

    fn mask(&self, area: Option<usize>, origin: Point<Pixels>) -> Option<ContentMask<Pixels>> {
        let area = &self.page.areas[area?];
        let bounds = self.bounds(area.view, None, origin);
        Some(ContentMask { bounds })
    }

    /// 這一段離滑鼠最近時，把選取的終點移過來。滑鼠在兩段文字之間的空白時也有一段最近。
    fn reach(&self, selection: &mut Selection, at: Point<Pixels>, origin: Point<Pixels>) -> bool {
        let y = f32::from(at.y - origin.y);
        let away = (-y).max(y - self.page.height).max(0.0);
        if away >= selection.away {
            return false;
        }
        selection.away = away;
        let next = (self.ix, self.at(at, origin));
        std::mem::replace(&mut selection.end, next) != next
    }

    /// 滑鼠底下是哪個字；不在文字上時取最近的。
    fn at(&self, at: Point<Pixels>, origin: Point<Pixels>) -> usize {
        let (x, y) = (f32::from(at.x - origin.x), f32::from(at.y - origin.y));
        let texts = self.page.texts.iter().filter(|text| !text.number);
        let mut best: Option<(f32, f32, usize)> = None;
        for text in texts {
            let x = x - text.x + self.slide(text.area);
            for row in &text.flow.rows {
                let top = text.y + row.top;
                let away = (top - y).max(y - top - text.style.height).max(0.0);
                let aside = (-x).max(x - row.width).max(0.0);
                if best.is_none_or(|best| (away, aside) < (best.0, best.1)) {
                    best = Some((away, aside, text.start + index(row, x)));
                }
            }
        }
        best.map_or(0, |best| best.2)
    }

    /// 滑鼠正好在哪一個連結上。
    fn link_at(&self, at: Point<Pixels>, origin: Point<Pixels>) -> Option<usize> {
        let (x, y) = (f32::from(at.x - origin.x), f32::from(at.y - origin.y));
        self.page.texts.iter().find_map(|text| {
            let x = x - text.x + self.slide(text.area);
            let mut rows = text.flow.rows.iter();
            let row = rows.find(|row| {
                let top = text.y + row.top;
                (top..top + text.style.height).contains(&y)
            })?;
            let mut pieces = row.pieces.iter();
            pieces
                .find(|piece| (piece.x..piece.x + piece.width).contains(&x))?
                .look
                .link
        })
    }
}

/// 一行裡離 `x` 最近的字。
fn index(row: &flow::Row, x: f32) -> usize {
    let mut found = row.range.start;
    for piece in &row.pieces {
        if x >= piece.x {
            found = piece.range.start + piece.spans().index(x - piece.x);
        }
    }
    found.min(row.range.end)
}

/// 連按兩下選一個詞，三下選一段。
fn around(text: &str, at: usize, clicks: usize) -> Range<usize> {
    if clicks >= 3 {
        let start = text[..at].rfind('\n').map_or(0, |ix| ix + 1);
        let end = text[at..].find('\n').map_or(text.len(), |ix| at + ix);
        return start..end;
    }
    let mut words = text.split_word_bound_indices();
    let word = words.find(|(ix, word)| (*ix..ix + word.len()).contains(&at));
    word.map_or(at..at, |(ix, word)| ix..ix + word.len())
}

impl Element for View {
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
        let mut style = Style::default();
        style.size.width = px(self.page.width).into();
        style.size.height = px(self.page.height).into();
        style.flex_shrink = 0.0;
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
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let origin = bounds.origin;
        for (rect, shape, area) in &self.page.shapes {
            let at = self.bounds(*rect, *area, origin);
            window.with_content_mask(self.mask(*area, origin), |window| {
                paint_shape(*shape, at, self.ink, window, cx);
            });
        }
        let selected = {
            let mut selection = self.selection.borrow_mut();
            // 按著滑鼠捲動時，滑鼠沒有移動，底下的文字卻換了。
            if let Some(at) = selection.dragging().filter(|_| selection.scrolled)
                && self.reach(&mut selection, at, origin)
            {
                window.refresh();
            }
            let selected = selection.within(self.ix, self.page.text.len());
            if !selected.is_empty() {
                selection.texts.insert(self.ix, self.page.clone());
            }
            selected
        };
        let screen = window.content_mask().bounds;
        for text in &self.page.texts {
            let mask = self.mask(text.area, origin);
            let corner = origin + point(px(text.x - self.slide(text.area)), px(text.y));
            window.with_content_mask(mask, |window| {
                self.paint_text(text, corner, &selected, screen, window, cx);
            });
        }
        self.bars(origin, window, cx);
        if !self.still {
            self.listen(origin, hitbox, window);
        }
    }
}

impl View {
    fn paint_text(
        &self,
        text: &Placed,
        corner: Point<Pixels>,
        selected: &Range<usize>,
        screen: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let colors = palette(cx);
        let wash = colors.accent.alpha(0.32);
        for row in &text.flow.rows {
            let top = corner + point(px(0.0), px(row.top));
            // 很長的程式碼只畫看得到的幾行。
            if top.y > screen.bottom() || top.y + px(text.style.height) < screen.top() {
                continue;
            }
            for piece in &row.pieces {
                self.backdrop(piece, text, top, window, cx);
            }
            let line = text.start + row.range.start..text.start + row.range.end;
            let from = selected.start.max(line.start);
            let to = selected.end.min(line.end);
            if !text.number && selected.start <= line.end && selected.end > line.start {
                let (from, to) = (from.min(line.end), to.max(from));
                let mut areas = areas(row, from - text.start..to - text.start);
                // 換行也選到時，多畫一小段。
                if selected.end > line.end {
                    match areas.last_mut().filter(|area| area.1 >= row.width - 0.01) {
                        Some(area) => area.1 += 5.0,
                        None => areas.push((row.width, row.width + 5.0)),
                    }
                }
                for (left, right) in areas {
                    let area = Bounds {
                        origin: top + point(px(left), px(0.0)),
                        size: size(px(right - left), px(text.style.height)),
                    };
                    window.paint_quad(fill(area, wash));
                }
            }
            for piece in &row.pieces {
                self.paint_piece(piece, top, window, cx);
            }
        }
    }

    /// 行內程式碼與搜尋標示的底色。
    fn backdrop(
        &self,
        piece: &Piece,
        text: &Placed,
        top: Point<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        let colors = palette(cx);
        let (above, below) = flow::edges(piece.size);
        let (pad, ends, ground, radius) = if piece.look.code {
            (piece.pad, 2.0, colors.surface_2, 4.0)
        } else if piece.look.marked {
            let ground = colors.is(color(0x4a4230, 1.0), color(0xe4cfc0, 1.0));
            (1.5, 0.0, ground, 4.0)
        } else if piece.look.found {
            (piece.pad, 0.0, colors.gold.alpha(0.32), 4.0)
        } else {
            return;
        };
        let _ = text;
        let area = Bounds {
            origin: top + point(px(piece.x - pad), px(piece.baseline - above - ends)),
            size: size(px(piece.width + pad * 2.0), px(above + below + ends * 2.0)),
        };
        window.paint_quad(fill(area, ground).corner_radii(px(radius)));
    }

    /// 內附的字型沒有斜體，中文字型也沒有，所以整段推斜，和瀏覽器相同。
    fn paint_slanted(&self, piece: &Piece, base: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let kind = if piece.look.code || piece.look.mono {
            Type::mono(piece.size, weight(piece), self.ink.text)
        } else {
            Type::sans(piece.size, weight(piece), self.ink.text)
        };
        kind.paint_slanted(&piece.line, base, window, cx);
    }

    fn paint_piece(&self, piece: &Piece, top: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let base = top + point(px(piece.x), px(piece.baseline));
        let ink = if piece.look.found {
            palette(cx).text
        } else if piece.look.code {
            self.ink.strong
        } else {
            self.ink.text
        };
        if piece.look.italic {
            self.paint_slanted(piece, base, window, cx);
        } else {
            window.paint_layer(|window| {
                for run in &piece.line.runs {
                    for glyph in run.glyphs.iter() {
                        let at = base + glyph.position;
                        // 單一個字畫不出來時略過，不影響其他文字。
                        let _ = if glyph.is_emoji {
                            window.paint_emoji(at, run.font_id, glyph.id, px(piece.size))
                        } else {
                            window.paint_glyph(at, run.font_id, glyph.id, px(piece.size), ink)
                        };
                    }
                }
            });
        }
        let line = |y: f32| Bounds {
            origin: base + point(px(0.0), px(y)),
            size: size(px(piece.width), px(1.0)),
        };
        if piece.look.link.is_some() {
            window.paint_quad(fill(line(piece.size * 0.16 + 0.5), ink));
        }
        if piece.look.strike {
            window.paint_quad(fill(line(-piece.size * 0.3), ink));
        }
    }

    /// 放不下的程式碼與表格，下方有捲軸。
    fn bars(&self, origin: Point<Pixels>, window: &mut Window, cx: &App) {
        let colors = palette(cx);
        for (ix, area) in self.page.areas.iter().enumerate() {
            let extra = area.width - area.view.w;
            if extra <= 0.02 {
                continue;
            }
            let length = (area.view.w * area.view.w / area.width).max(18.0);
            let share = self.slide(Some(ix)) / extra;
            let rect = Rect {
                x: area.view.x + 1.0 + (area.view.w - 2.0 - length) * share,
                y: area.view.y + area.view.h - 9.0,
                w: length,
                h: 8.0,
            };
            let at = self.bounds(rect, None, origin);
            window.paint_quad(fill(at, colors.scrollbar).corner_radii(px(4.0)));
        }
    }

    fn listen(&self, origin: Point<Pixels>, hitbox: &Hitbox, window: &mut Window) {
        let view = Rc::new(Self {
            page: self.page.clone(),
            links: self.links.clone(),
            ix: self.ix,
            selection: self.selection.clone(),
            slid: self.slid.clone(),
            ink: self.ink,
            open: self.open.clone(),
            still: false,
        });
        let on_link = view.link_at(window.mouse_position(), origin).is_some();
        let cursor = if on_link {
            CursorStyle::PointingHand
        } else {
            CursorStyle::IBeam
        };
        window.set_cursor_style(cursor, hitbox);

        let (this, area) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
            let inside = phase.bubble() && area.is_hovered(window);
            if !inside || event.button != MouseButton::Left {
                return;
            }
            let at = this.at(event.position, origin);
            let mut selection = this.selection.borrow_mut();
            if event.modifiers.shift && selection.start.is_some() {
                selection.end = (this.ix, at);
            } else {
                let range = if event.click_count > 1 {
                    around(&this.page.text, at, event.click_count)
                } else {
                    at..at
                };
                selection.clear();
                selection.start = Some((this.ix, range.start));
                selection.end = (this.ix, range.end);
            }
            selection.dragging = event.click_count == 1;
            selection.touched = true;
            window.refresh();
        });

        let this = view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
            if !phase.bubble() {
                return;
            }
            let mut selection = this.selection.borrow_mut();
            if !selection.dragging || event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            if selection.moved != Some(event.position) {
                selection.moved = Some(event.position);
                selection.away = f32::MAX;
            }
            if this.reach(&mut selection, event.position, origin) {
                window.refresh();
            }
        });

        let (this, area) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let selected = {
                let mut selection = this.selection.borrow_mut();
                selection.dragging = false;
                selection.range().is_some()
            };
            let link = this.link_at(event.position, origin);
            if let (false, true, Some(link)) = (selected, area.is_hovered(window), link)
                && let (Some(open), Some(url)) = (&this.open, this.links.get(link))
            {
                open(url, window, cx);
            }
        });

        if view
            .page
            .areas
            .iter()
            .any(|area| area.width > area.view.w + 0.02)
        {
            let area = hitbox.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if !phase.bubble() || !area.should_handle_scroll(window) {
                    return;
                }
                let delta = event.delta.pixel_delta(px(20.0));
                let (x, y) = (f32::from(delta.x), f32::from(delta.y));
                if x.abs() <= y.abs() {
                    return;
                }
                let at = event.position - origin;
                let (left, top) = (f32::from(at.x), f32::from(at.y));
                let mut areas = view.page.areas.iter().enumerate();
                let found = areas.find(|(_, area)| {
                    let view = area.view;
                    (view.x..view.x + view.w).contains(&left)
                        && (view.y..view.y + view.h).contains(&top)
                });
                let Some((ix, found)) = found else { return };
                let most = (found.width - found.view.w).max(0.0);
                let mut slid = view.slid.borrow_mut();
                slid.resize(view.page.areas.len(), 0.0);
                let next = (slid[ix] - x).clamp(0.0, most);
                if next != slid[ix] {
                    slid[ix] = next;
                    cx.stop_propagation();
                    window.refresh();
                }
            });
        }
    }
}

fn weight(piece: &Piece) -> gpui_kit::FontWeight {
    if piece.look.bold {
        crate::ui::BOLD
    } else {
        crate::ui::REGULAR
    }
}

/// 選到的字在一行裡佔了哪些地方：左右緣。有由右到左的文字時可能分成好幾段。
fn areas(row: &flow::Row, range: Range<usize>) -> Vec<(f32, f32)> {
    if row.pieces.iter().any(Piece::is_mixed) {
        let pieces = row.pieces.iter().flat_map(|piece| {
            let inside = |ix: usize| ix.clamp(piece.range.start, piece.range.end);
            let start = piece.range.start;
            let chosen = inside(range.start) - start..inside(range.end) - start;
            let areas = piece.spans().areas(chosen).into_iter();
            areas.map(|(left, right)| (piece.x + left, piece.x + right))
        });
        return pieces.collect();
    }
    let place = |ix: usize| {
        let mut x = row.pieces.first().map_or(0.0, |piece| piece.x);
        for piece in &row.pieces {
            if ix >= piece.range.start {
                let inside = ix.min(piece.range.end) - piece.range.start;
                x = piece.x + f32::from(piece.line.x_for_index(inside));
            }
        }
        x
    };
    let (left, right) = (place(range.start), place(range.end));
    if right > left {
        vec![(left, right)]
    } else {
        Vec::new()
    }
}

fn paint_shape(shape: Shape, at: Bounds<Pixels>, ink: Ink, window: &mut Window, cx: &App) {
    let colors = palette(cx);
    let solid = |area, color: Hsla| fill(area, color);
    match shape {
        Shape::Code => {
            let ground = colors.is(color(0x080b11, 1.0), color(0xeef3f7, 1.0));
            window.paint_quad(quad(
                at,
                px(8.0),
                ground,
                px(1.0),
                colors.border,
                Default::default(),
            ));
        }
        Shape::Rule => {
            // 瀏覽器預設的內凹線：上緣暗、下緣亮。
            let (upper, lower) = (color(0x9a9a9a, 1.0), color(0xeeeeee, 1.0));
            let half = size(at.size.width, px(1.0));
            let top = Bounds {
                origin: at.origin,
                size: half,
            };
            let below = Bounds {
                origin: at.origin + point(px(0.0), px(1.0)),
                size: half,
            };
            window.paint_quad(solid(top, upper));
            window.paint_quad(solid(below, lower));
        }
        Shape::Head | Shape::Cell => {
            if shape == Shape::Head {
                window.paint_quad(solid(at, colors.surface_2));
            }
            // 相鄰的框線共用同一條，只畫右邊與下邊，最外圍再補上。
            let edge = colors.border_strong;
            let line = |x: Pixels, y: Pixels, w: Pixels, h: Pixels| {
                solid(
                    Bounds {
                        origin: point(x, y),
                        size: size(w, h),
                    },
                    edge,
                )
            };
            let (x, y) = (at.origin.x - px(0.5), at.origin.y - px(0.5));
            let (w, h) = (at.size.width, at.size.height);
            window.paint_quad(line(x + w, y + px(1.0), px(1.0), h));
            window.paint_quad(line(x + px(1.0), y + h, w - px(1.0), px(1.0)));
            if shape == Shape::Head {
                window.paint_quad(line(x, y, w + px(1.0), px(1.0)));
            }
            window.paint_quad(line(x, y + px(1.0), px(1.0), h));
        }
        Shape::Circle => {
            window.paint_quad(outline(at, ink.text, Default::default()).corner_radii(px(3.0)));
        }
        Shape::Square => window.paint_quad(solid(at, ink.text)),
        Shape::Tick(done) => {
            let (ground, edge) = if done {
                // 不能按的勾選框，瀏覽器畫成灰色。
                let gray = colors.is(color(0x6e6e6e, 1.0), color(0xb7b7b7, 1.0));
                (gray, gray)
            } else {
                (
                    colors.is(color(0x3b3b3b, 1.0), color(0xffffff, 1.0)),
                    colors.is(color(0x858585, 1.0), color(0x767676, 1.0)),
                )
            };
            window.paint_quad(quad(at, px(2.0), ground, px(1.0), edge, Default::default()));
            if done {
                let mut mark = PathBuilder::stroke(px(1.6));
                let to = |x: f32, y: f32| at.origin + point(at.size.width * x, at.size.height * y);
                mark.move_to(to(0.22, 0.52));
                mark.line_to(to(0.42, 0.72));
                mark.line_to(to(0.78, 0.28));
                if let Ok(mark) = mark.build() {
                    let ink = colors.is(color(0x3b3b3b, 1.0), color(0xffffff, 1.0));
                    window.paint_path(mark, ink);
                }
            }
        }
    }
}
