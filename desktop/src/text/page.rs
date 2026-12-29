//! 把區塊排成一頁，記下每一段文字與框的位置。

use super::{
    flow::{self, Flow, Inline, Look, Style},
    markdown::{Block, Document, Item},
};
use gpui_kit::{App, Window};

/// 區塊之間的距離、清單與引用的縮排。
const GAP: f32 = 12.0;
const INDENT: f32 = 20.0;
/// 程式碼區塊：內距加框線，以及捲軸的高度。
const EDGE: f32 = 13.0;
const BAR: f32 = 8.0;
/// 任務清單的方塊。
const TICK: f32 = 13.0;

pub const BODY: Style = Style {
    size: 15.0,
    height: 24.0,
    keep: false,
    code: flow::CODE,
};
const HEADING: Style = Style {
    height: 20.25,
    ..BODY
};
pub const CODE: Style = Style {
    size: 12.8,
    // Chrome 的版面以 1/64 為單位。
    height: 19.1875,
    keep: true,
    code: flow::CODE,
};
const CELL: Style = Style {
    size: 14.0,
    height: 17.5,
    keep: false,
    code: flow::CODE,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Code,
    Rule,
    Head,
    Cell,
    /// 第一層是空心圓，更深是實心方塊。
    Circle,
    Square,
    Tick(bool),
}

/// 放好位置的一段文字。
pub struct Placed {
    pub x: f32,
    pub y: f32,
    pub flow: Flow,
    pub style: Style,
    /// 在 [`Page::text`] 裡從哪裡開始。
    pub start: usize,
    /// 屬於哪一個可以左右捲動的區域。
    pub area: Option<usize>,
    /// 清單的編號，不能選取。
    pub number: bool,
}

/// 可以左右捲動的程式碼或表格。
pub struct Area {
    pub view: Rect,
    pub width: f32,
    /// 程式碼撐滿整行，表格只有內容那麼寬。
    fills: bool,
}

#[derive(Default)]
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub texts: Vec<Placed>,
    pub shapes: Vec<(Rect, Shape, Option<usize>)>,
    pub areas: Vec<Area>,
    /// 選取與複製用的文字，區塊之間換行。
    pub text: String,
}

/// 排版的位置與可用的寬度。
#[derive(Clone, Copy)]
struct Spot {
    x: f32,
    y: f32,
    room: f32,
    /// 第幾層清單。
    depth: usize,
}

struct Maker<'a> {
    page: Page,
    window: &'a Window,
    cx: &'a App,
}

impl Page {
    /// 只留下 `height` 以內的行；收合的訊息不能選到看不見的內容。
    pub fn cut(mut self, height: f32) -> Self {
        if self.height <= height {
            return self;
        }
        let mut end = 0;
        for text in &mut self.texts {
            let top = text.y;
            let tall = text.style.height;
            text.flow
                .rows
                .retain(|row| top + row.top + tall <= height + 0.5);
            if let Some(row) = text.flow.rows.last() {
                end = end.max(text.start + row.range.end);
            }
        }
        self.text.truncate(end);
        self.height = height;
        self
    }

    /// 訊息被標題列或 Token 標籤撐寬時，程式碼與分隔線跟著撐滿。
    pub fn widen(&mut self, width: f32) {
        if width <= self.width {
            return;
        }
        for (rect, shape, _) in &mut self.shapes {
            if matches!(shape, Shape::Rule | Shape::Code) {
                rect.w = (width - rect.x).max(rect.w);
            }
        }
        for area in self.areas.iter_mut().filter(|area| area.fills) {
            area.view.w = (width - area.view.x).max(area.view.w);
        }
        self.width = width;
    }

    pub fn markdown(document: &Document, room: f32, window: &Window, cx: &App) -> Self {
        let mut maker = Maker::new(window, cx);
        let spot = Spot {
            x: 0.0,
            y: 0.0,
            room,
            depth: 0,
        };
        let height = maker.blocks(&document.blocks, spot, GAP);
        maker.finish(height, room)
    }

    /// 一段純文字，保留空白與換行。
    pub fn plain(inline: &Inline, style: Style, room: f32, window: &Window, cx: &App) -> Self {
        let mut maker = Maker::new(window, cx);
        // 最後一個換行不多佔一行，和瀏覽器相同。
        let mut line = inline.clone();
        if line.text.ends_with('\n') {
            line.text.pop();
            if let Some((length, _)) = line.looks.last_mut() {
                *length -= 1;
            }
        }
        let height = maker.text(&line, style, (0.0, 0.0), 0.0, room, None);
        maker.finish(height, room)
    }

    /// 不換行的文字，寬度固定是 `room`；放不下時可以左右捲動。
    pub fn wide(inline: &Inline, style: Style, room: f32, window: &Window, cx: &App) -> Self {
        let mut maker = Maker::new(window, cx);
        let tall = maker.text(inline, style, (0.0, 0.0), 0.0, f32::INFINITY, Some(0));
        let wide = (maker.page.texts.last()).map_or(0.0, |text| text.flow.width);
        let bar = if wide > room + 0.02 { BAR } else { 0.0 };
        let view = Rect {
            x: 0.0,
            y: 0.0,
            w: room,
            h: tall + bar,
        };
        maker.page.areas.push(Area {
            view,
            width: wide,
            fills: true,
        });
        maker.page.width = room;
        maker.page.height = view.h;
        maker.page
    }
}

impl<'a> Maker<'a> {
    fn new(window: &'a Window, cx: &'a App) -> Self {
        Self {
            page: Page::default(),
            window,
            cx,
        }
    }

    fn finish(mut self, height: f32, room: f32) -> Page {
        let texts = self.page.texts.iter();
        let texts = texts.filter(|text| text.area.is_none());
        let wide = texts.map(|text| text.x + text.flow.width);
        let areas = self.page.areas.iter().map(|area| area.view.x + area.view.w);
        let width = wide.chain(areas).fold(0.0, f32::max);
        // 分隔線與程式碼撐滿整行，但不會把訊息撐寬。
        for (rect, shape, _) in &mut self.page.shapes {
            if matches!(shape, Shape::Rule | Shape::Code) {
                rect.w = (width - rect.x).max(0.0);
            }
        }
        for area in self.page.areas.iter_mut().filter(|area| area.fills) {
            area.view.w = (width - area.view.x).max(0.0);
        }
        self.page.width = width.min(room);
        self.page.height = height;
        self.page
    }

    fn text(
        &mut self,
        inline: &Inline,
        style: Style,
        (x, y): (f32, f32),
        indent: f32,
        room: f32,
        area: Option<usize>,
    ) -> f32 {
        let flow = flow::flow(inline, room, indent, style, self.window, self.cx);
        let height = flow.height;
        let start = self.page.text.len();
        self.page.text.push_str(&inline.text);
        self.page.text.push('\n');
        self.page.texts.push(Placed {
            x,
            y,
            flow,
            style,
            start,
            area,
            number: false,
        });
        height
    }

    fn blocks(&mut self, blocks: &[Block], spot: Spot, gap: f32) -> f32 {
        let mut y = spot.y;
        for (ix, block) in blocks.iter().enumerate() {
            if ix > 0 {
                y += gap;
            }
            y += self.block(block, Spot { y, ..spot }, 0.0);
        }
        y - spot.y
    }

    fn block(&mut self, block: &Block, spot: Spot, indent: f32) -> f32 {
        let Spot { x, y, room, depth } = spot;
        match block {
            Block::Text(line) => self.text(line, BODY, (x, y), indent, room, None),
            Block::Heading(line) => {
                let mut line = line.clone();
                // 標題裡的程式碼維持一般粗細。
                let words = line.looks.iter_mut().filter(|(_, look)| !look.code);
                words.for_each(|(_, look)| look.bold = true);
                self.text(&line, HEADING, (x, y), indent, room, None)
            }
            Block::Code(code) => self.code(code, spot),
            Block::Rule => {
                let rect = Rect {
                    x,
                    y,
                    w: room,
                    h: 2.0,
                };
                self.page.shapes.push((rect, Shape::Rule, None));
                2.0
            }
            Block::Quote(blocks) => {
                let inner = Spot {
                    x: x + INDENT,
                    room: room - INDENT,
                    ..spot
                };
                self.blocks(blocks, inner, 0.0)
            }
            Block::List { start, items } => {
                let mut top = y;
                for (ix, item) in items.iter().enumerate() {
                    let number = start.map(|start| start.saturating_add(ix as u64));
                    let inner = Spot {
                        x: x + INDENT,
                        y: top,
                        room: room - INDENT,
                        depth: depth + 1,
                    };
                    top += self.item(item, number, inner);
                }
                top - y
            }
            Block::Table(rows) => self.table(rows, spot),
        }
    }

    fn item(&mut self, item: &Item, number: Option<u64>, spot: Spot) -> f32 {
        let Spot { x, y, .. } = spot;
        match number {
            Some(number) => {
                // `1. ` 靠右對齊到內文的左緣。
                let line = Inline::plain(format!("{number}. "), Look::default());
                let flow = flow::flow(&line, f32::INFINITY, 0.0, BODY, self.window, self.cx);
                let width = flow
                    .rows
                    .first()
                    .and_then(|row| Some(f32::from(row.pieces.first()?.line.width)))
                    .unwrap_or(0.0);
                let start = self.page.text.len();
                self.page.texts.push(Placed {
                    x: x - width,
                    y,
                    flow,
                    style: BODY,
                    start,
                    area: None,
                    number: true,
                });
            }
            None => {
                let shape = if spot.depth <= 1 {
                    Shape::Circle
                } else {
                    Shape::Square
                };
                let side = if shape == Shape::Circle { 6.0 } else { 5.0 };
                let rect = Rect {
                    x: x - 17.0 + (6.0 - side),
                    y: y + 9.0 + (6.0 - side),
                    w: side,
                    h: side,
                };
                self.page.shapes.push((rect, shape, None));
            }
        }
        let mut indent = 0.0;
        if let Some(done) = item.done {
            let rect = Rect {
                x,
                y: y + 4.0,
                w: TICK,
                h: TICK,
            };
            self.page.shapes.push((rect, Shape::Tick(done), None));
            indent = TICK;
        }
        let mut height = 0.0;
        for (ix, block) in item.blocks.iter().enumerate() {
            let spot = Spot {
                y: y + height,
                ..spot
            };
            height += self.block(block, spot, if ix == 0 { indent } else { 0.0 });
        }
        // 空的項目仍有一行高。
        height.max(BODY.height)
    }

    fn code(&mut self, code: &str, spot: Spot) -> f32 {
        let look = Look {
            mono: true,
            ..Look::default()
        };
        let line = Inline::plain(code.strip_suffix('\n').unwrap_or(code), look);
        let area = self.page.areas.len();
        // 先佔住位置，知道寬度後再補上。
        self.page.areas.push(Area {
            view: Rect {
                x: spot.x,
                y: spot.y,
                w: 0.0,
                h: 0.0,
            },
            width: 0.0,
            fills: true,
        });
        let at = (spot.x + EDGE, spot.y + EDGE);
        let tall = self.text(&line, CODE, at, 0.0, f32::INFINITY, Some(area));
        let wide = self.page.texts.last().map_or(0.0, |text| text.flow.width);
        let content = wide + EDGE * 2.0;
        let bar = if content > spot.room + 0.02 { BAR } else { 0.0 };
        let rect = Rect {
            x: spot.x,
            y: spot.y,
            w: content.min(spot.room),
            h: tall + EDGE * 2.0 + bar,
        };
        self.page.areas[area] = Area {
            view: rect,
            width: content,
            fills: true,
        };
        self.page.shapes.push((rect, Shape::Code, None));
        rect.h
    }

    fn table(&mut self, rows: &[Vec<Inline>], spot: Spot) -> f32 {
        /// 左右內距各 8，加上各半條的框線；上下內距各 9。
        const SIDES: f32 = 17.0;
        const ENDS: f32 = 19.0;
        let columns = rows.first().map_or(0, Vec::len);
        if columns == 0 {
            return 0.0;
        }
        let strong = |cell: &Inline, head: bool| {
            let mut cell = cell.clone();
            if head {
                cell.looks.iter_mut().for_each(|(_, look)| look.bold = true);
            }
            cell
        };
        let (mut least, mut most) = (vec![SIDES; columns], vec![SIDES; columns]);
        for (ix, row) in rows.iter().enumerate() {
            for (column, cell) in row.iter().enumerate().take(columns) {
                let cell = strong(cell, ix == 0);
                let (whole, single) = flow::widths(&cell, CELL, self.window, self.cx);
                least[column] = least[column].max(single + SIDES);
                most[column] = most[column].max(whole + SIDES);
            }
        }
        let (short, long) = (least.iter().sum::<f32>(), most.iter().sum::<f32>());
        // 框線共用，整個表格的外圍多出半條。
        let room = spot.room - 1.0;
        let part = ((room - short) / (long - short).max(0.01)).clamp(0.0, 1.0);
        let widths = least.iter().zip(&most);
        let widths: Vec<f32> = widths.map(|(a, b)| a + (b - a) * part).collect();
        let whole = widths.iter().sum::<f32>() + 1.0;

        let area = self.page.areas.len();
        self.page.areas.push(Area {
            view: Rect {
                x: spot.x,
                y: spot.y,
                w: whole.min(spot.room),
                h: 0.0,
            },
            width: whole,
            fills: false,
        });
        let mut y = spot.y + 0.5;
        for (ix, row) in rows.iter().enumerate() {
            let mut x = spot.x + 0.5;
            let first = self.page.texts.len();
            let mut tall = 0.0f32;
            for (column, width) in widths.iter().enumerate() {
                let empty = Inline::default();
                let cell = strong(row.get(column).unwrap_or(&empty), ix == 0);
                if !cell.text.is_empty() {
                    let at = (x + SIDES / 2.0, y);
                    tall = tall.max(self.text(&cell, CELL, at, 0.0, width - SIDES, Some(area)));
                }
                x += width;
            }
            // 儲存格的內容上下置中。
            for text in &mut self.page.texts[first..] {
                text.y += ENDS / 2.0 + (tall - text.flow.height) / 2.0;
            }
            let mut x = spot.x + 0.5;
            for width in &widths {
                let rect = Rect {
                    x,
                    y,
                    w: *width,
                    h: tall + ENDS,
                };
                let shape = if ix == 0 { Shape::Head } else { Shape::Cell };
                self.page.shapes.push((rect, shape, Some(area)));
                x += width;
            }
            y += tall + ENDS;
        }
        let bar = if whole > spot.room + 0.02 { BAR } else { 0.0 };
        let height = y + 0.5 - spot.y + bar;
        self.page.areas[area].view.h = height;
        height
    }
}
