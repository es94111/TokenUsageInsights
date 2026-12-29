//! 選取並複製報表上的文字，和網頁一樣可以跨越表格與卡片。
//!
//! 每一行文字依畫出來的先後編號，選取的起點與終點記的是「第幾行的第幾個字」，所以捲動、
//! 滑過時的上移與左右捲動都不影響選到的內容。長表格只畫看得到的列，沒畫的列也先保留編號
//! （[`rows`]），複製時再向報表要文字。

use crate::{text::spans::Spans, theme::palette};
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
/// 長表格的每一列保留幾個編號，要比一列最多的文字還多。
const STRIDE: u64 = 64;

/// 每個字在一行裡的左右緣。需要時才計算。
pub type Letters = Rc<dyn Fn() -> Spans>;

/// 第幾行，以及那一行裡的位置。
type Place = (u64, usize);

/// 和前一行文字怎麼接。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gap {
    /// 換行。
    Break,
    /// 段落折行，中間沒有東西。
    Flow,
    /// 同一格或同一張卡片裡的下一段；`true` 代表在同一個高度。
    Inside(bool),
    /// 同一列往右幾欄，貼到試算表會分成各欄。
    Tab(usize),
}

/// 表格的一格：這一列第一行文字的編號，以及第幾欄。
type Cell = (u64, usize);

/// 選取期間看過的一行，捲出畫面後仍要能複製。
#[derive(Clone)]
struct Note {
    text: SharedString,
    gap: Gap,
    cell: Option<Cell>,
}

/// 畫出來的一行文字。
struct Line {
    number: u64,
    note: Note,
    place: Bounds<Pixels>,
    /// 沒有被裁掉的部分。
    seen: Bounds<Pixels>,
    letters: Letters,
    /// 段落折行，下一行接在後面。
    flows: bool,
    /// 在哪一個方塊裡。
    block: Option<usize>,
}

/// 卡片或表格的一格。滑鼠在裡面時，只會指到裡面的文字。
struct Block {
    place: Bounds<Pixels>,
    seen: Bounds<Pixels>,
    parent: Option<usize>,
    cell: Option<Cell>,
}

/// 只畫看得到那幾列的長表格。
#[derive(Clone, PartialEq)]
struct List {
    name: &'static str,
    start: u64,
    count: usize,
    /// 內容改變時會不同。
    print: u64,
}

impl List {
    fn end(&self) -> u64 {
        self.start + self.count as u64 * STRIDE
    }

    /// 選取的範圍有沒有碰到這個表格。
    fn touches(&self, (from, to): (Place, Place)) -> bool {
        from.0 < self.end() && to.0 >= self.start
    }
}

/// 一格畫面。
#[derive(Default)]
struct Frame {
    lines: Vec<Line>,
    blocks: Vec<Block>,
    lists: Vec<List>,
    /// 按鈕與圖表：裡面的文字不能選，也不能從這裡開始拖曳。
    solid: Vec<Bounds<Pixels>>,
    /// 下一行的編號。
    next: u64,
    /// 下一行是長表格某一列的開頭，不和前一行接在一起。
    fresh: bool,
    /// 正在畫長表格的一列時：這一列的第一個方塊，以及整個表格在哪張卡片裡。
    row: Option<(usize, Option<usize>)>,
}

fn has_area(area: &Bounds<Pixels>) -> bool {
    area.size.width > px(0.0) && area.size.height > px(0.0)
}

/// 上下與左右各離多遠。
fn away(area: &Bounds<Pixels>, at: Point<Pixels>) -> (f32, f32) {
    let off = |low: Pixels, high: Pixels, at: Pixels| f32::from((low - at).max(at - high)).max(0.0);
    (
        off(area.top(), area.bottom(), at.y),
        off(area.left(), area.right(), at.x),
    )
}

/// 兩行是不是在同一個高度。
fn is_level(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    let apart = f32::from(a.center().y - b.center().y).abs();
    apart < f32::from(a.size.height.min(b.size.height)) * 0.5
}

impl Frame {
    /// 包住這一塊的方塊。先看最近放進來的，所以是最裡面的那一個。不能只沿著上層往外找：
    /// 寬表格捲到卡片外面的格子沒有上層。
    ///
    /// 只露出一部分時用看得到的那一部分判斷，捲到外面的部分可能蓋在別的格子上。長表格會
    /// 多畫上緣外面的幾列，位置和上方的內容重疊，所以只看同一列的方塊。
    fn around(&self, place: &Bounds<Pixels>, seen: &Bounds<Pixels>) -> Option<usize> {
        let area = if has_area(seen) { seen } else { place };
        let y = area.center().y;
        // 太寬的文字會超出格子，左右有一邊在裡面就算。
        let ends = [
            area.center().x,
            area.left() + px(0.5),
            area.right() - px(0.5),
        ];
        let (first, outer) = self.row.unwrap_or_default();
        let found = (self.blocks[first..].iter())
            .rposition(|block| ends.iter().any(|x| block.place.contains(&point(*x, y))));
        found.map(|ix| first + ix).or(outer)
    }

    fn open(&mut self, place: Bounds<Pixels>, seen: Bounds<Pixels>, column: Option<usize>) {
        let parent = self.around(&place, &seen);
        let cell = column.map(|column| {
            let first = self.row.map_or(0, |row| row.0);
            let last = self.blocks[first..].last();
            let same = last.and_then(|last| {
                let level = is_level(&last.place, &place);
                last.cell.filter(|cell| level && cell.1 < column)
            });
            (same.map_or(self.next, |cell| cell.0), column)
        });
        self.blocks.push(Block {
            place,
            seen,
            parent,
            cell,
        });
    }

    fn add(
        &mut self,
        text: SharedString,
        (place, seen): (Bounds<Pixels>, Bounds<Pixels>),
        flows: bool,
        letters: Letters,
    ) -> &Line {
        let block = self.around(&place, &seen);
        let cell = block.and_then(|ix| self.blocks[ix].cell);
        let fresh = std::mem::take(&mut self.fresh);
        let gap = match self.lines.last().filter(|_| !fresh) {
            None => Gap::Break,
            Some(last) if last.flows => Gap::Flow,
            Some(last) => {
                let level = is_level(&last.place, &place);
                match (last.note.cell, cell) {
                    (Some(a), Some(b)) if a == b => Gap::Inside(level),
                    (Some(a), Some(b)) if a.0 == b.0 => Gap::Tab(b.1.saturating_sub(a.1).max(1)),
                    (None, None) if last.block == block && level => Gap::Inside(true),
                    _ => Gap::Break,
                }
            }
        };
        self.lines.push(Line {
            number: self.next,
            note: Note { text, gap, cell },
            place,
            seen,
            letters,
            flows,
            block,
        });
        self.next += 1;
        self.lines.last().unwrap()
    }

    fn open_list(&mut self, name: &'static str, count: usize, print: u64) {
        self.lists.push(List {
            name,
            start: self.next,
            count,
            print,
        });
    }

    /// 接下來是長表格的第 `ix` 列；`ix` 等於列數時代表表格結束。
    fn open_row(&mut self, ix: usize) {
        if let Some(list) = self.lists.last() {
            self.next = self.next.max(list.start + ix as u64 * STRIDE);
            self.fresh = true;
            // 內容依先後畫出來，表格外面的卡片就是最近的那一張。
            let outer = || self.blocks.iter().rposition(|block| block.cell.is_none());
            self.row = (ix < list.count).then(|| (self.blocks.len(), outer()));
        }
    }

    fn is_within(&self, mut block: Option<usize>, outer: Option<usize>) -> bool {
        loop {
            if block == outer {
                return true;
            }
            let Some(ix) = block else { return false };
            block = self.blocks[ix].parent;
        }
    }

    /// 滑鼠指著哪一行；`Err` 是在所有文字的上方或下方，這時和 macOS 的習慣相同，取整段
    /// 文字的開頭或結尾。
    fn find(&self, at: Point<Pixels>) -> Option<Result<&Line, Place>> {
        let lines = || self.lines.iter().filter(|line| has_area(&line.seen));
        let mut filled = vec![false; self.blocks.len()];
        for line in lines() {
            let mut block = line.block;
            while let Some(ix) = block.filter(|ix| !filled[*ix]) {
                filled[ix] = true;
                block = self.blocks[ix].parent;
            }
        }
        let mut outer = None;
        loop {
            let blocks = (self.blocks.iter().enumerate())
                .filter(|(ix, block)| filled[*ix] && block.parent == outer && has_area(&block.seen))
                .map(|(ix, block)| (block.seen, Err(ix)));
            let own = lines().filter(|line| line.block == outer);
            let items: Vec<_> = own
                .map(|line| (line.seen, Ok(line)))
                .chain(blocks)
                .collect();
            let top = items.iter().map(|item| item.0.top()).min()?;
            let bottom = items.iter().map(|item| item.0.bottom()).max()?;
            let mut inner = lines().filter(|line| self.is_within(line.block, outer));
            if at.y < top {
                return inner.next().map(|line| Err((line.number, 0)));
            }
            if at.y >= bottom {
                let last = inner.next_back()?;
                return Some(Err((last.number, last.note.text.len())));
            }
            // 距離相同時取後面的，也就是疊在上面的那一個。
            let nearest = items.into_iter().rev().min_by(|a, b| {
                let (a, b) = (away(&a.0, at), away(&b.0, at));
                a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
            })?;
            match nearest.1 {
                Ok(line) => return Some(Ok(line)),
                Err(ix) => outer = Some(ix),
            }
        }
    }

    /// 滑鼠指著的位置。`unit` 是詞或整段時，回傳那一個詞或那一段的頭尾。
    fn hit(&self, at: Point<Pixels>, unit: Unit) -> Option<(Place, Place)> {
        let line = match self.find(at)? {
            Err(place) => return Some((place, place)),
            Ok(line) => line,
        };
        let x = f32::from(at.x - line.place.left());
        let (number, text) = (line.number, &line.note.text);
        Some(match unit {
            Unit::Letter => {
                let place = (number, (line.letters)().index(x));
                (place, place)
            }
            Unit::Word => {
                let (from, to) = word(text, (line.letters)().under(x));
                ((number, from), (number, to))
            }
            Unit::Paragraph => {
                let at = self.lines.partition_point(|line| line.number < number);
                let before = self.lines[..at].iter().rev();
                let first = number - before.take_while(|line| line.flows).count() as u64;
                let more = self.lines[at..].iter().take_while(|line| line.flows);
                let last = self.lines.get(at + more.count()).unwrap_or(line);
                ((first, 0), (last.number, last.note.text.len()))
            }
        })
    }

    /// 滑鼠正好在文字上。
    fn is_over(&self, at: Point<Pixels>) -> bool {
        self.lines.iter().any(|line| line.seen.contains(&at))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Letter,
    /// 連按兩下。
    Word,
    /// 連按三下。
    Paragraph,
}

fn word(text: &str, at: usize) -> (usize, usize) {
    use unicode_segmentation::UnicodeSegmentation as _;
    let mut words = text.split_word_bound_indices();
    let word = words.find(|(ix, word)| (*ix..ix + word.len()).contains(&at));
    word.map_or((at, at), |(ix, word)| (ix, ix + word.len()))
}

struct Range {
    unit: Unit,
    /// 按下時選到的，以及目前滑鼠指著的。兩者之間都算選到。
    from: (Place, Place),
    to: (Place, Place),
}

impl Range {
    fn ends(&self) -> (Place, Place) {
        (self.from.0.min(self.to.0), self.from.1.max(self.to.1))
    }
}

/// 第 `number` 行選到的部分，這一行有 `length` 個位元組。
fn part((from, to): (Place, Place), number: u64, length: usize) -> Option<(usize, usize)> {
    if !(from.0..=to.0).contains(&number) {
        return None;
    }
    let start = if from.0 == number { from.1 } else { 0 };
    let end = if to.0 == number { to.1 } else { length };
    (start < end.min(length)).then_some((start, end.min(length)))
}

#[derive(Default)]
struct State {
    scroll: ScrollHandle,
    /// 捲動區域的頂端被標題列蓋住的高度。
    covered: f32,
    width: Pixels,
    /// 正在畫的，以及上一格完整的。
    drawing: Frame,
    shown: Frame,
    range: Option<Range>,
    /// 從按下滑鼠開始看過的每一行。
    seen: BTreeMap<u64, Note>,
    /// 滑鼠還按著；拖曳時是目前的位置。
    pressed: bool,
    dragged: Option<Point<Pixels>>,
    start: Point<Pixels>,
    /// 已經安排下一格畫面要自動捲動。
    scrolling: bool,
    /// 滑鼠在文字上面。
    over: bool,
}

impl State {
    fn chosen(&self) -> Option<(Place, Place)> {
        let ends = self.range.as_ref()?.ends();
        (ends.0 < ends.1).then_some(ends)
    }

    /// 取消選取。回傳原本有沒有選到東西。
    fn forget(&mut self) -> bool {
        let had = self.chosen().is_some();
        self.range = None;
        self.dragged = None;
        self.seen.clear();
        had
    }

    fn release(&mut self) {
        self.pressed = false;
        self.dragged = None;
    }

    /// 畫面上看得到的範圍：滑鼠拖到外面時，當作在邊緣。
    fn view(&self) -> Option<(Pixels, Pixels)> {
        let view = self.scroll.bounds();
        let top = view.top() + px(self.covered);
        (view.bottom() > top).then_some((top, view.bottom()))
    }

    fn hit(&self, mut at: Point<Pixels>, unit: Unit) -> Option<(Place, Place)> {
        if let Some((top, bottom)) = self.view() {
            at.y = at.y.clamp(top, bottom - px(0.5));
        }
        self.shown.hit(at, unit)
    }

    fn press(&mut self, at: Point<Pixels>, unit: Unit) {
        // 連按時要正好在文字上。
        let unit = if self.shown.is_over(at) {
            unit
        } else {
            Unit::Letter
        };
        let Some(from) = self.hit(at, unit) else {
            return;
        };
        (self.pressed, self.start) = (true, at);
        self.range = Some(Range {
            unit,
            from,
            to: from,
        });
        self.remember();
    }

    /// 選取的終點移到這裡。回傳有沒有改變。
    fn reach(&mut self, at: Point<Pixels>) -> bool {
        let Some(unit) = self.range.as_ref().map(|range| range.unit) else {
            return false;
        };
        let (Some(to), Some(range)) = (self.hit(at, unit), &mut self.range) else {
            return false;
        };
        std::mem::replace(&mut range.to, to) != to
    }

    /// 記下這一格畫面的每一行。
    fn remember(&mut self) {
        for line in &self.shown.lines {
            let old = self.seen.get(&line.number);
            if old.is_none_or(|old| old.text != line.note.text) {
                self.seen.insert(line.number, line.note.clone());
            }
        }
    }

    /// 一格畫面畫完了。選到的內容已經不同時取消選取，並回傳要不要再畫一次。
    fn finish(&mut self) -> bool {
        let before = std::mem::replace(&mut self.shown, std::mem::take(&mut self.drawing));
        let Some(range) = &self.range else {
            return false;
        };
        let ends = range.ends();
        let changed = |line: &Line| {
            let old = self.seen.get(&line.number);
            (ends.0.0..=ends.1.0).contains(&line.number)
                && old.is_some_and(|old| old.text != line.note.text)
        };
        // 長表格的列數改變時，後面的編號也跟著改變。
        let above = |frame: &Frame| {
            let lists = frame.lists.iter().filter(|list| list.start <= ends.1.0);
            lists.cloned().collect::<Vec<_>>()
        };
        if above(&before) != above(&self.shown)
            || ends.1.0 >= self.shown.next
            || self.shown.lines.iter().any(changed)
        {
            return self.forget();
        }
        for list in before
            .lists
            .iter()
            .filter(|list| !self.shown.lists.contains(list))
        {
            self.seen.retain(|at, _| *at < list.start);
        }
        self.remember();
        // 按著滑鼠捲動時，滑鼠沒有移動，底下的文字卻換了。
        self.dragged.is_some_and(|at| self.reach(at))
    }

    /// 拖到上下緣時，下一格畫面要捲動多少。
    fn pull(&self) -> Option<f32> {
        /// 離邊緣多近開始捲動，以及離得越遠捲得越快的上限。
        const NEAR: f32 = 24.0;
        const MOST: f32 = 24.0;
        let (at, (top, bottom)) = (self.dragged?, self.view()?);
        let above = f32::from(top - at.y) + NEAR;
        let below = f32::from(at.y - bottom) + NEAR;
        let by = if above > 0.0 {
            above.min(NEAR + MOST) / 2.0
        } else if below > 0.0 {
            -below.min(NEAR + MOST) / 2.0
        } else {
            return None;
        };
        // 選取邊緣附近的文字時不捲動，要真的往外拖。
        let outward = f32::from(self.start.y - at.y) * by.signum();
        if outward < SLACK {
            return None;
        }
        let now = f32::from(self.scroll.offset().y);
        let least = -f32::from(self.scroll.max_offset().y);
        let next = (now + by).clamp(least.min(0.0), 0.0);
        (next != now).then_some(next)
    }

    /// 依內容的先後接起來。`row` 提供沒有畫過的列。
    fn text(&self, row: impl Fn(&'static str, usize) -> String) -> String {
        let Some(ends) = self.chosen() else {
            return String::new();
        };
        let mut found: BTreeMap<u64, (Gap, Option<Cell>, String)> = BTreeMap::new();
        for (number, note) in self.seen.range(ends.0.0..=ends.1.0) {
            let chosen = part(ends, *number, note.text.len());
            let chosen = chosen.and_then(|(from, to)| note.text.get(from..to));
            // 只有空白的文字也要留著，否則會連同它前面的換行或欄位一起不見。
            if let Some(text) = chosen {
                found.insert(*number, (note.gap, note.cell, text.to_string()));
            }
        }
        for list in self.shown.lists.iter().filter(|list| list.touches(ends)) {
            for ix in 0..list.count {
                let at = list.start + ix as u64 * STRIDE;
                let missing = self.seen.range(at..at + STRIDE).next().is_none();
                if missing && ends.0.0 <= at && at <= ends.1.0 {
                    found.insert(at, (Gap::Break, None, row(list.name, ix)));
                }
            }
        }
        // 只選了一格時，裡面的每一行仍然分開。
        let first = found.values().next().and_then(|line| line.1);
        let alone = first.is_some() && found.values().all(|line| line.1 == first);
        let mut text = String::new();
        for (gap, _, part) in found.values() {
            if !text.is_empty() {
                match gap {
                    Gap::Flow => {}
                    Gap::Inside(false) if alone => text.push('\n'),
                    Gap::Inside(_) => text.push(' '),
                    Gap::Tab(count) => text.push_str(&"\t".repeat(*count)),
                    Gap::Break => text.push('\n'),
                }
            }
            text.push_str(part);
        }
        text
    }
}

/// 一個可以選取文字的區域，例如報表內容或側欄。
#[derive(Clone, Default)]
pub struct Ground(Rc<RefCell<State>>);

thread_local! {
    /// 正在畫哪一個區域；不在區域裡的文字不能選。
    static NOW: RefCell<Vec<Ground>> = const { RefCell::new(Vec::new()) };
    /// 正在拖曳的視窗，放開滑鼠時不算點擊。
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
    letters: impl FnOnce() -> Letters,
    window: &mut Window,
    cx: &App,
) {
    let Some(ground) = now().filter(|_| !text.is_empty()) else {
        return;
    };
    let mut state = ground.0.borrow_mut();
    let middle = bounds.center();
    let mut solid = state.drawing.solid.iter();
    if solid.any(|solid| solid.contains(&middle)) {
        return;
    }
    let ends = state.chosen();
    let seen = bounds.intersect(&window.content_mask().bounds);
    let line = (state.drawing).add(text.clone(), (bounds, seen), flows, letters());
    let Some((from, to)) = ends.and_then(|ends| part(ends, line.number, text.len())) else {
        return;
    };
    let areas = if (from, to) == (0, text.len()) {
        vec![(0.0, f32::from(bounds.size.width))]
    } else {
        (line.letters)().areas(from..to)
    };
    for (left, right) in areas {
        let area = Bounds {
            origin: bounds.origin + point(px(left), px(0.0)),
            size: size(px(right - left), bounds.size.height),
        };
        window.paint_quad(fill(area, palette(cx).accent.alpha(0.32)));
    }
}

/// 不佔位置的標記，畫到這裡時呼叫 `act`。
fn mark(act: impl FnOnce(&mut Frame, Bounds<Pixels>, &Window) + 'static) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |bounds, _, window, _| {
            if let Some(ground) = now() {
                act(&mut ground.0.borrow_mut().drawing, bounds, window);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// 放在按鈕或圖表的最前面：這一塊不能選取文字。
pub fn solid() -> impl IntoElement {
    mark(|frame, bounds, _| frame.solid.push(bounds))
}

/// 放在卡片的最前面：從這裡開始拖曳時，不會選到旁邊的卡片。
pub fn block() -> impl IntoElement {
    mark(|frame, bounds, window| {
        let seen = bounds.intersect(&window.content_mask().bounds);
        frame.open(bounds, seen, None);
    })
}

/// 放在表格一格的最前面，`column` 是第幾欄。
pub fn cell(column: usize) -> impl IntoElement {
    mark(move |frame, bounds, window| {
        let seen = bounds.intersect(&window.content_mask().bounds);
        frame.open(bounds, seen, Some(column));
    })
}

/// 只畫看得到的長表格要放在第一列之前。`print` 在內容改變時要不同；沒畫出來的列，複製時
/// 會用 `name` 向 [`Ground::text`] 的呼叫者要文字。
pub fn rows(name: &'static str, count: usize, print: u64) -> impl IntoElement {
    mark(move |frame, _, _| frame.open_list(name, count, print))
}

/// 放在長表格第 `ix` 列的前面。最後一列之後也要放，`ix` 是全部的列數。
pub fn row(ix: usize) -> impl IntoElement {
    mark(move |frame, _, _| frame.open_row(ix))
}

/// 區域的結尾。
pub fn leave() -> impl IntoElement {
    let done = |_, _, window: &mut Window, cx: &mut App| {
        if let Some(ground) = NOW.with_borrow_mut(Vec::pop) {
            ground.finish(window, cx);
        }
    };
    canvas(|_, _, _| {}, done).absolute()
}

/// 放在整個視窗裡：放開滑鼠時結束拖曳。按著滑鼠時區域可能已經收起來，收不到事件。
pub fn watch(grounds: &[Ground]) -> impl IntoElement + use<> {
    let grounds = grounds.to_vec();
    let listen = |_, grounds: Vec<Ground>, window: &mut Window, _: &mut App| {
        let id = window.window_handle().window_id();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if event.button != MouseButton::Left || !phase.capture() {
                return;
            }
            for ground in &grounds {
                ground.0.borrow_mut().release();
            }
            // 這次放開的點擊處理完才清除，之後用鍵盤操作時才不會被當成拖曳。
            cx.defer(move |_| {
                DRAGGED.with_borrow_mut(|dragged| dragged.remove(&id));
            });
        });
    };
    canvas(move |_, _, _| grounds, listen).absolute()
}

impl Ground {
    pub fn clear(&self) {
        self.0.borrow_mut().forget();
    }

    /// 正在拖曳，這時不要更換內容。
    pub fn is_busy(&self) -> bool {
        self.0.borrow().pressed
    }

    /// 選到的文字；沒有選取時是 `None`。`row` 提供長表格裡沒有畫出來的列：表格的名稱與
    /// 第幾列。
    pub fn text(&self, row: impl Fn(&'static str, usize) -> String) -> Option<String> {
        Some(self.0.borrow().text(row)).filter(|text| !text.trim().is_empty())
    }

    /// 放在區域內容的最前面，到 [`leave`] 為止的文字都可以選。範圍是放進去的那個元件，
    /// `covered` 是捲動區域頂端被蓋住的高度。
    pub fn enter(&self, scroll: &ScrollHandle, covered: f32) -> impl IntoElement + use<> {
        let mut state = self.0.borrow_mut();
        (state.scroll, state.covered) = (scroll.clone(), covered);
        Enter(self.clone())
    }

    fn finish(&self, window: &mut Window, cx: &mut App) {
        let mut state = self.0.borrow_mut();
        if state.finish() {
            window.defer(cx, |window, _| window.refresh());
        }
        if state.pull().is_none() || std::mem::replace(&mut state.scrolling, true) {
            return;
        }
        let state = self.0.clone();
        window.on_next_frame(move |window, _| {
            let mut state = state.borrow_mut();
            state.scrolling = false;
            if let Some(y) = state.pull() {
                let x = state.scroll.offset().x;
                state.scroll.set_offset(point(x, px(y)));
                window.refresh();
            }
        });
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
        state.drawing = Frame::default();
        // 寬度改變後段落會重新折行，原本的編號就不對了。
        if std::mem::replace(&mut state.width, bounds.size.width) != bounds.size.width {
            state.forget();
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
            let extends = event.modifiers.shift && inside.is_hovered(window);
            if phase.capture() {
                DRAGGED.with_borrow_mut(|dragged| dragged.remove(&id));
                // 按在任何地方都會取消原本的選取；按住 Shift 是延伸。
                if !extends && state.forget() {
                    window.refresh();
                }
                return;
            }
            let at = event.position;
            let blocked = (state.shown.solid.iter()).any(|solid| solid.contains(&at));
            // 可以聚焦的列也會處理這個事件，所以只看是不是按在按鈕或圖表上。
            if blocked || !inside.is_hovered(window) {
                return;
            }
            if extends && state.range.is_some() {
                (state.pressed, state.start) = (true, at);
                state.reach(at);
                // 按在可以點的列上也是選取，不是開啟。
                DRAGGED.with_borrow_mut(|dragged| dragged.insert(id));
                window.refresh();
                return;
            }
            let unit = match event.click_count {
                0 | 1 => Unit::Letter,
                2 => Unit::Word,
                _ => Unit::Paragraph,
            };
            state.press(at, unit);
            if state.chosen().is_some() {
                window.refresh();
            }
        });

        let (state, inside) = (self.0.0.clone(), area.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
            if !phase.capture() {
                return;
            }
            let mut state = state.borrow_mut();
            let at = event.position;
            let over = inside.is_hovered(window) && state.shown.is_over(at);
            if std::mem::replace(&mut state.over, over) != over {
                window.refresh();
            }
            if !state.pressed || state.range.is_none() {
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                // 在視窗外放開時可能收不到放開的事件。
                state.release();
                DRAGGED.with_borrow_mut(|dragged| dragged.remove(&id));
                return;
            }
            let (start, moving) = (state.start, state.dragged.is_some());
            let moved = (at.x - start.x).abs().max((at.y - start.y).abs());
            if !moving && f32::from(moved) < SLACK {
                return;
            }
            state.dragged = Some(at);
            state.reach(at);
            DRAGGED.with_borrow_mut(|dragged| dragged.insert(id));
            window.refresh();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: f32, top: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(left), px(top)),
            size: size(px(width), px(height)),
        }
    }

    /// 每個字寬 10、高 20。
    fn add(frame: &mut Frame, text: &str, left: f32, top: f32, flows: bool) {
        let (length, place) = (text.len(), area(left, top, text.len() as f32 * 10.0, 20.0));
        let stops: Vec<_> = (0..length).map(|ix| (ix, ix as f32 * 10.0)).collect();
        let letters =
            Rc::new(move || Spans::forward(stops.clone(), length as f32 * 10.0, length)) as Letters;
        frame.add(text.to_string().into(), (place, place), flows, letters);
    }

    fn open(frame: &mut Frame, place: Bounds<Pixels>, column: Option<usize>) {
        frame.open(place, place, column);
    }

    /// 兩張並排的卡片，下面是三列的表格。名稱那一格有兩行。
    fn report(third: &str) -> Frame {
        let mut frame = Frame::default();
        for (left, name, value) in [(0.0, "Tokens", "123"), (200.0, "Cost", "$45")] {
            open(&mut frame, area(left, 0.0, 180.0, 70.0), None);
            add(&mut frame, name, left + 10.0, 10.0, false);
            add(&mut frame, value, left + 10.0, 40.0, false);
        }
        open(&mut frame, area(0.0, 100.0, 400.0, 200.0), None);
        for (ix, name) in ["one", "two", third].into_iter().enumerate() {
            let top = 100.0 + ix as f32 * 60.0;
            open(&mut frame, area(0.0, top, 200.0, 60.0), Some(0));
            add(&mut frame, name, 10.0, top + 10.0, false);
            add(&mut frame, &format!("id{ix}"), 10.0, top + 30.0, false);
            open(&mut frame, area(200.0, top, 200.0, 60.0), Some(1));
            add(&mut frame, &format!("${ix}"), 210.0, top + 20.0, false);
        }
        frame
    }

    fn state(frame: Frame) -> State {
        let mut state = State {
            drawing: frame,
            ..State::default()
        };
        state.finish();
        state
    }

    fn drag(state: &mut State, from: (f32, f32), to: (f32, f32)) -> String {
        let spot = |(x, y)| point(px(x), px(y));
        state.forget();
        state.press(spot(from), Unit::Letter);
        state.reach(spot(to));
        state.text(|_, _| panic!("每一列都畫過"))
    }

    #[test]
    fn a_drag_follows_the_reading_order() {
        let mut state = state(report("three"));
        let whole = "one id0\t$0\ntwo id1\t$1\nthree id2\t$2";
        assert_eq!(drag(&mut state, (2.0, 101.0), (398.0, 279.0)), whole);
        assert_eq!(drag(&mut state, (398.0, 279.0), (2.0, 101.0)), whole);
        assert_eq!(
            drag(&mut state, (21.0, 120.0), (222.0, 190.0)),
            "ne id0\t$0\ntwo id1\t$"
        );
        assert_eq!(drag(&mut state, (10.0, 120.0), (30.0, 120.0)), "on");
        // 停在表格右邊的空白，以及最後一行的下方。
        assert_eq!(drag(&mut state, (210.0, 250.0), (900.0, 250.0)), "$2");
        assert_eq!(drag(&mut state, (210.0, 250.0), (0.0, 900.0)), "$2");
    }

    #[test]
    fn a_drag_inside_one_box_stays_there() {
        let mut state = state(report("three"));
        assert_eq!(drag(&mut state, (2.0, 2.0), (170.0, 68.0)), "Tokens\n123");
        // 隔壁有高度相同的文字，只選一格時不會帶到。
        assert_eq!(drag(&mut state, (2.0, 102.0), (190.0, 158.0)), "one\nid0");
        let both = "Tokens\n123\nCost\n$45";
        assert_eq!(drag(&mut state, (2.0, 2.0), (390.0, 68.0)), both);
    }

    /// 表格比卡片寬，右邊那一欄在卡片外面。
    #[test]
    fn columns_outside_the_card_do_not_confuse_the_next_row() {
        let mut frame = Frame::default();
        open(&mut frame, area(0.0, 0.0, 100.0, 90.0), None);
        for ix in 0..3 {
            let top = ix as f32 * 30.0;
            open(&mut frame, area(0.0, top, 80.0, 30.0), Some(0));
            add(&mut frame, &format!("row{ix}"), 5.0, top + 5.0, false);
            let (hidden, none) = (area(200.0, top, 80.0, 30.0), Bounds::default());
            frame.open(hidden, none, Some(1));
            let letters: Letters = Rc::new(|| Spans::forward([], 0.0, 0));
            let place = (area(205.0, top + 5.0, 20.0, 20.0), none);
            frame.add(format!("${ix}").into(), place, false, letters);
        }
        let mut state = state(frame);
        assert_eq!(drag(&mut state, (2.0, 61.0), (70.0, 80.0)), "row2");
        assert_eq!(
            drag(&mut state, (2.0, 31.0), (70.0, 80.0)),
            "row1\t$1\nrow2"
        );
    }

    /// 長表格多畫了上緣外面的兩列，和上方表格的格子重疊。
    #[test]
    fn rows_drawn_ahead_do_not_join_the_table_above() {
        let mut frame = Frame::default();
        open(&mut frame, area(0.0, 0.0, 400.0, 300.0), None);
        open(&mut frame, area(0.0, 0.0, 100.0, 60.0), Some(0));
        add(&mut frame, "above", 10.0, 5.0, false);
        open(&mut frame, area(100.0, 0.0, 300.0, 60.0), Some(1));
        add(&mut frame, "$9", 210.0, 5.0, false);
        frame.open_list("long", 4, 1);
        for ix in 0..4 {
            frame.open_row(ix);
            let top = ix as f32 * 30.0;
            for (column, text) in ["day", "count"].into_iter().enumerate() {
                let left = 90.0 + column as f32 * 60.0;
                open(&mut frame, area(left, top, 60.0, 30.0), Some(column));
                add(&mut frame, text, left, top + 5.0, false);
            }
        }
        frame.open_row(4);
        let gaps: Vec<_> = frame.lines[2..].iter().map(|line| line.note.gap).collect();
        assert_eq!(gaps, [Gap::Break, Gap::Tab(1)].repeat(4));
        assert!(
            frame.blocks[3..]
                .iter()
                .all(|block| block.parent == Some(0))
        );
    }

    #[test]
    fn blank_text_keeps_its_place() {
        let mut state = state(report("  "));
        let text = drag(&mut state, (2.0, 161.0), (398.0, 279.0));
        assert_eq!(text, "two id1\t$1\n   id2\t$2");
    }

    #[test]
    fn two_clicks_take_a_word_and_three_the_line() {
        let mut state = state(report("ab-cd ef"));
        let mut click = |at: (f32, f32), unit| {
            state.forget();
            state.press(point(px(at.0), px(at.1)), unit);
            state.text(|_, _| String::new())
        };
        assert_eq!(click((38.0, 240.0), Unit::Word), "-".to_string());
        assert_eq!(click((58.0, 240.0), Unit::Word), "cd");
        assert_eq!(click((58.0, 240.0), Unit::Paragraph), "ab-cd ef");
        assert_eq!(click((150.0, 240.0), Unit::Word), "", "空白處不選");
    }

    #[test]
    fn a_wrapped_paragraph_stays_one_line() {
        let mut frame = Frame::default();
        add(&mut frame, "one two ", 0.0, 0.0, true);
        add(&mut frame, "three", 0.0, 20.0, false);
        add(&mut frame, "next", 0.0, 60.0, false);
        add(&mut frame, "beside", 100.0, 62.0, false);
        let mut state = state(frame);
        let text = drag(&mut state, (0.0, 5.0), (200.0, 70.0));
        assert_eq!(text, "one two three\nnext beside");
        state.press(point(px(5.0), px(30.0)), Unit::Paragraph);
        assert_eq!(state.text(|_, _| String::new()), "one two three");
    }

    #[test]
    fn a_new_frame_keeps_the_selection_only_while_the_text_is_the_same() {
        let mut state = state(report("three"));
        let text = drag(&mut state, (2.0, 101.0), (398.0, 200.0));
        assert_eq!(text, "one id0\t$0\ntwo id1\t$1");
        // 沒有選到的那一列改變。
        state.drawing = report("other");
        assert!(!state.finish());
        assert_eq!(state.text(|_, _| String::new()), text);
        // 往下多選一列時，要用新的內容。
        state.reach(point(px(398.0), px(279.0)));
        assert!(state.text(|_, _| String::new()).contains("other id2"));
        state.drawing = report("three");
        assert!(state.finish());
        assert!(state.chosen().is_none());
    }

    /// 100 列的表格，只畫 `drawn`；每一列高 20。
    fn long(drawn: std::ops::Range<usize>, print: u64) -> Frame {
        let mut frame = Frame::default();
        add(&mut frame, "title", 0.0, -30.0, false);
        frame.open_list("long", 100, print);
        for (at, ix) in drawn.enumerate() {
            frame.open_row(ix);
            add(
                &mut frame,
                &format!("row{ix}"),
                0.0,
                at as f32 * 20.0,
                false,
            );
        }
        frame.open_row(100);
        add(&mut frame, "end", 0.0, 500.0, false);
        frame
    }

    #[test]
    fn rows_that_were_never_drawn_are_copied_too() {
        let mut state = state(long(0..5, 1));
        state.press(point(px(10.0), px(5.0)), Unit::Letter);
        // 捲到最後才按下終點。
        state.drawing = long(95..100, 1);
        assert!(!state.finish());
        state.reach(point(px(20.0), px(95.0)));
        let text = state.text(|name, ix| format!("{name}{ix}"));
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 100);
        assert_eq!((lines[0], lines[4], lines[5]), ("ow0", "row4", "long5"));
        assert_eq!((lines[94], lines[98], lines[99]), ("long94", "row98", "ro"));
        // 看不到的列改變，也不能再相信原本的選取。
        state.drawing = long(95..100, 2);
        assert!(state.finish());
        assert!(state.chosen().is_none());
    }
}
