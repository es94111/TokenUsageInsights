//! 把一段有樣式的文字排成好幾行。

use super::breaks::{breaks, graphemes};
use crate::{
    i18n,
    theme::{MONO, SANS},
    ui,
};
use gpui_kit::{App, FontWeight, Hsla, ShapedLine, SharedString, TextRun, Window, px};
use std::ops::Range;

/// 對話裡行內程式碼的字級比例，以及左右各多出的寬度。
pub const CODE: (f32, f32) = (0.84, 4.0);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// 行內程式碼，有底色。
    pub code: bool,
    /// 整段都是等寬字。
    pub mono: bool,
    /// 搜尋符合的文字。
    pub marked: bool,
    /// 搜尋結果裡符合的文字：半粗，左右有留白。
    pub found: bool,
    /// 上標是 1，下標是 -1。
    pub script: i8,
    /// 第幾個連結。
    pub link: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    /// 每一種樣式涵蓋的長度，加起來等於 `text`。
    pub looks: Vec<(usize, Look)>,
}

impl Inline {
    pub fn plain(text: impl Into<String>, look: Look) -> Self {
        let text = text.into();
        let looks = vec![(text.len(), look)];
        Self { text, looks }
    }

    pub fn push(&mut self, text: &str, look: Look) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        match self.looks.last_mut() {
            Some((length, last)) if *last == look => *length += text.len(),
            _ => self.looks.push((text.len(), look)),
        }
    }

    /// `range` 內每一段連續的樣式。
    fn runs(&self, range: Range<usize>) -> impl Iterator<Item = (Range<usize>, Look)> + '_ {
        let mut at = 0;
        self.looks.iter().filter_map(move |(length, look)| {
            let start = at;
            at += length;
            let part = start.max(range.start)..at.min(range.end);
            (part.start < part.end).then_some((part, *look))
        })
    }
}

/// 字級、行高，以及要不要保留空白。
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub size: f32,
    pub height: f32,
    /// 保留連續的空白與 Tab。
    pub keep: bool,
    /// 行內程式碼的字級比例，以及左右各多出的寬度。
    pub code: (f32, f32),
}

/// 一行裡樣式相同的一段。
pub struct Piece {
    pub line: ShapedLine,
    pub look: Look,
    pub size: f32,
    pub x: f32,
    pub width: f32,
    /// 底色在左右各多出的寬度。
    pub pad: f32,
    /// 基線離這段文字頂端多遠。
    pub baseline: f32,
    /// 在原本文字裡的位置。
    pub range: Range<usize>,
}

impl Piece {
    /// 有由右到左的文字時，字的左緣不會依序變大。
    fn is_mixed(&self) -> bool {
        let glyphs = self.line.runs.iter().flat_map(|run| run.glyphs.iter());
        !glyphs.map(|glyph| glyph.index).is_sorted()
    }

    /// 第 `ix` 個位元組的字從哪裡開始。由右到左的字從右緣開始。
    pub fn place(&self, ix: usize) -> f32 {
        if !self.is_mixed() {
            return self.line.x_for_index(ix).into();
        }
        let spans = spans(&self.line);
        let ended = ix >= self.line.text.len();
        match spans.iter().rfind(|span| span.start <= ix) {
            Some(span) if span.back == ended => span.left,
            Some(span) => span.right,
            None => 0.0,
        }
    }

    /// 離 `x` 最近的字與字之間。
    pub fn index(&self, x: f32) -> usize {
        if !self.is_mixed() {
            return self.line.closest_index_for_x(px(x));
        }
        let spans = spans(&self.line);
        // 超出左右兩邊時，取最靠近的字。
        let away = |span: &Span| (span.left - x).max(x - span.right).max(0.0);
        let near = (0..spans.len()).min_by(|a, b| away(&spans[*a]).total_cmp(&away(&spans[*b])));
        let Some(ix) = near else { return 0 };
        let span = &spans[ix];
        let on_left = x - span.left < span.right - x;
        if on_left != span.back {
            return span.start;
        }
        (spans.get(ix + 1)).map_or(self.line.text.len(), |next| next.start)
    }
}

/// 一個字在一行裡的左右緣。
struct Span {
    start: usize,
    left: f32,
    right: f32,
    /// 由右到左。
    back: bool,
}

/// 每個字的位置，依文字的先後排列。
fn spans(line: &ShapedLine) -> Vec<Span> {
    let glyphs = line.runs.iter().flat_map(|run| run.glyphs.iter());
    let mut glyphs: Vec<_> = glyphs
        .map(|glyph| (f32::from(glyph.position.x), glyph.index))
        .collect();
    glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut spans: Vec<Span> = Vec::new();
    for (ix, &(left, start)) in glyphs.iter().enumerate() {
        let next = glyphs.get(ix + 1);
        let right = next.map_or(f32::from(line.width), |next| next.0);
        let before = ix.checked_sub(1).map(|ix| glyphs[ix].1);
        let back = match next {
            Some(next) if next.1 != start => next.1 < start,
            _ => before.is_some_and(|before| before > start),
        };
        spans.push(Span {
            start,
            left,
            right,
            back,
        });
    }
    // 一個字可能由好幾個字形組成。
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(a.left.total_cmp(&b.left)));
    spans.dedup_by(|next, kept| {
        let same = next.start == kept.start;
        if same {
            kept.right = kept.right.max(next.right);
        }
        same
    });
    spans
}

/// 一行。`range` 不含結尾的換行。
pub struct Row {
    pub top: f32,
    pub range: Range<usize>,
    pub pieces: Vec<Piece>,
    pub width: f32,
}

#[derive(Default)]
pub struct Flow {
    pub rows: Vec<Row>,
    pub width: f32,
    pub height: f32,
}

/// 字型上緣與下緣的高度，Chrome 各自取整數。
pub fn edges(size: f32) -> (f32, f32) {
    let edge = |em: f32| (size * em - 0.001).round();
    (edge(i18n::PLEX.0), edge(i18n::PLEX.1))
}

/// 基線離行頂多遠。
pub fn baseline(style: Style) -> f32 {
    let (above, below) = edges(style.size);
    ((style.height - above - below) / 2.0).floor() + above
}

/// 左右各多出的寬度。
fn pad(look: Look, style: Style) -> f32 {
    if look.code {
        style.code.1
    } else if look.found {
        3.0
    } else {
        0.0
    }
}

fn size_of(look: Look, style: Style) -> f32 {
    if look.code {
        style.size * style.code.0
    } else if look.script != 0 {
        // 瀏覽器的 `smaller`。
        style.size / 1.2
    } else {
        style.size
    }
}

fn shape(text: &str, look: Look, size: f32, window: &Window, cx: &App) -> ShapedLine {
    let family = if look.mono || look.code { MONO } else { SANS };
    let weight: FontWeight = if look.bold {
        ui::BOLD
    } else if look.found {
        ui::SEMIBOLD
    } else {
        ui::REGULAR
    };
    let run = TextRun {
        len: text.len(),
        font: i18n::font(family, weight, cx),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = SharedString::from(text.to_owned());
    window
        .text_system()
        .shape_line(text, px(size), &[run], None)
}

/// 一行之內每個字的左緣，換行時用來量寬度。
struct Ruler {
    /// 位置與它左邊的寬度，依位置排列。
    marks: Vec<(usize, f32)>,
}

impl Ruler {
    fn new(inline: &Inline, range: Range<usize>, style: Style, window: &Window, cx: &App) -> Self {
        let mut marks = vec![(range.start, 0.0)];
        let mut x = 0.0;
        for (part, look) in inline.runs(range) {
            x += pad(look, style);
            let size = size_of(look, style);
            for (from, text) in tabs(&inline.text[part.clone()]) {
                let from = part.start + from;
                if text == "\t" {
                    x = next_stop(x, look, style, window, cx);
                    marks.push((from + 1, x));
                    continue;
                }
                let line = shape(text, look, size, window, cx);
                let mut lefts = line
                    .runs
                    .iter()
                    .flat_map(|run| run.glyphs.iter())
                    .map(|glyph| (glyph.index, f32::from(glyph.position.x)))
                    .collect::<Vec<_>>();
                // 由右到左的文字不能用左緣算寬度，改成把每個字自己的寬度加起來。
                if !lefts.is_sorted_by_key(|left| left.0) {
                    let mut at = 0.0;
                    let widths = spans(&line).into_iter().map(|span| {
                        let left = (span.start, at);
                        at += span.right - span.left;
                        left
                    });
                    lefts = widths.collect();
                }
                let mut lefts = lefts.into_iter().peekable();
                let mut before = inline.text[..from].chars().next_back();
                let mut start = 0;
                for ix in graphemes(text) {
                    let mut chars = text[start..ix].chars();
                    let first = chars.next().unwrap_or_default();
                    x -= squeeze(before, first, look, size);
                    before = chars.next_back().or(Some(first));
                    // 下一個字的左緣就是這個字的右緣。
                    while lefts.next_if(|left| left.0 < ix).is_some() {}
                    let right = lefts.peek().map_or(f32::from(line.width), |left| left.1);
                    marks.push((from + ix, x + right));
                    start = ix;
                }
                x += f32::from(line.width);
            }
            if pad(look, style) > 0.0 {
                x += pad(look, style);
                if let Some(last) = marks.last_mut() {
                    last.1 = x;
                }
            }
        }
        Self { marks }
    }

    fn at(&self, ix: usize) -> f32 {
        let found = self.marks.partition_point(|mark| mark.0 <= ix);
        self.marks[found.saturating_sub(1)].1
    }
}

fn opens(c: char) -> bool {
    matches!(
        c,
        '「' | '『' | '（' | '《' | '〈' | '【' | '〔' | '［' | '｛'
    )
}

fn closes(c: char) -> bool {
    matches!(
        c,
        '」' | '』' | '）' | '》' | '〉' | '】' | '〕' | '］' | '｝'
    )
}

fn stops(c: char) -> bool {
    matches!(c, '、' | '。' | '，' | '．' | '：' | '；')
}

/// 相鄰的兩個全形標點要不要擠掉半個字寬。空白在左半邊的往左靠，在右半邊的被下一個蓋過。
/// 規則量自 Chrome 的 `text-spacing-trim`。
fn squeezes(before: char, after: char) -> bool {
    if opens(after) {
        opens(before) || closes(before) || stops(before)
    } else {
        closes(before) && (closes(after) || stops(after))
    }
}

/// 等寬字不擠壓。中文字由系統字型補上，寬度就是字級。
fn squeeze(before: Option<char>, after: char, look: Look, size: f32) -> f32 {
    let narrow = !look.mono && !look.code && before.is_some_and(|before| squeezes(before, after));
    if narrow { size / 2.0 } else { 0.0 }
}

/// 依 Tab 切開，Tab 自成一段。
fn tabs(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split_inclusive('\t').flat_map(move |part| {
        let start = at;
        at += part.len();
        let (head, tab) = match part.strip_suffix('\t') {
            Some(head) => (head, Some((start + head.len(), "\t"))),
            None => (part, None),
        };
        let head = (!head.is_empty()).then_some((start, head));
        head.into_iter().chain(tab)
    })
}

/// 在 Tab 與要擠壓的標點之間切開，分段放到自己的位置。
fn cuts(
    whole: &str,
    part: Range<usize>,
    line: usize,
    look: Look,
) -> impl Iterator<Item = (usize, &str)> {
    tabs(&whole[part.clone()]).flat_map(move |(at, text)| {
        let at = part.start + at;
        let mut ends = Vec::new();
        for (ix, c) in text.char_indices().skip(1) {
            let before = whole[line..at + ix].chars().next_back();
            if squeeze(before, c, look, 1.0) > 0.0 {
                ends.push(ix);
            }
        }
        ends.push(text.len());
        let mut start = 0;
        ends.into_iter().map(move |end| {
            let piece = (at + start, &text[start..end]);
            start = end;
            piece
        })
    })
}

/// Tab 對齊到 8 個空白的倍數。
fn next_stop(x: f32, look: Look, style: Style, window: &Window, cx: &App) -> f32 {
    let space = shape(" ", look, size_of(look, style), window, cx).width;
    let stop = f32::from(space) * 8.0;
    ((x / stop).floor() + 1.0) * stop
}

/// 把文字排進 `room`。`indent` 是第一行左邊已經用掉的寬度。
pub fn flow(
    inline: &Inline,
    room: f32,
    indent: f32,
    style: Style,
    window: &Window,
    cx: &App,
) -> Flow {
    let mut rows = Vec::new();
    let mut start = 0;
    for line in inline.text.split('\n') {
        let range = start..start + line.len();
        start = range.end + 1;
        let first = if rows.is_empty() { indent } else { 0.0 };
        for part in wrap(inline, range, room, first, style, window, cx) {
            let top = rows.len() as f32 * style.height;
            let x = if rows.is_empty() { indent } else { 0.0 };
            rows.push(row(inline, part, x, top, style, window, cx));
        }
    }
    // 換過行的段落撐滿可用的寬度。
    let count = inline.text.split('\n').count();
    let width = if rows.len() > count {
        room
    } else {
        rows.iter().map(|row| row.width).fold(0.0, f32::max)
    };
    Flow {
        width,
        height: rows.len() as f32 * style.height,
        rows,
    }
}

/// 不換行時需要的寬度，以及最寬的一個字。
pub fn widths(inline: &Inline, style: Style, window: &Window, cx: &App) -> (f32, f32) {
    let (mut whole, mut single) = (0.0f32, 0.0f32);
    let mut start = 0;
    for line in inline.text.split('\n') {
        let range = start..start + line.len();
        start = range.end + 1;
        let ruler = Ruler::new(inline, range.clone(), style, window, cx);
        whole = whole.max(ruler.at(range.start + line.trim_end_matches(' ').len()));
        for pair in ruler.marks.windows(2) {
            single = single.max(pair[1].1 - pair[0].1);
        }
    }
    (whole, single)
}

fn wrap(
    inline: &Inline,
    range: Range<usize>,
    room: f32,
    indent: f32,
    style: Style,
    window: &Window,
    cx: &App,
) -> Vec<Range<usize>> {
    let text = &inline.text[range.clone()];
    if room.is_infinite() || text.is_empty() {
        return vec![range];
    }
    let ruler = Ruler::new(inline, range.clone(), style, window, cx);
    let stops: Vec<usize> = breaks(text).iter().map(|ix| range.start + ix).collect();
    // 行尾的空白不佔寬度。
    let solid = |from: usize, to: usize| from + inline.text[from..to].trim_end_matches(' ').len();
    let mut lines = Vec::new();
    let mut from = range.start;
    let mut next = 0;
    while from < range.end {
        // 版面的寬度以 1/64 為單位，放寬一點點才不會因為誤差多換一行。
        let room = room - if lines.is_empty() { indent } else { 0.0 } + 0.02;
        let fits = |to: usize| {
            let end = solid(from, to);
            let wide = ruler.at(end) - ruler.at(from);
            let last = inline.text[from..end].chars().next_back();
            // 行尾的右括號可以縮成半個字寬。
            let half = last
                .filter(|c| closes(*c))
                .map_or(0.0, |_| style.size / 2.0);
            wide - half <= room
        };
        let mut end = None;
        while next < stops.len() && fits(stops[next]) {
            end = Some(stops[next]);
            next += 1;
        }
        let end = end.unwrap_or_else(|| {
            // 一個字詞比整行還長，從字的中間切開，至少放一個字。
            let after = ruler.marks.partition_point(|mark| mark.0 <= from);
            let rest = &ruler.marks[after..];
            let count = rest.partition_point(|mark| fits(mark.0)).max(1);
            rest[count - 1].0
        });
        lines.push(from..end);
        from = end;
        while next < stops.len() && stops[next] <= from {
            next += 1;
        }
    }
    lines
}

fn row(
    inline: &Inline,
    range: Range<usize>,
    mut x: f32,
    top: f32,
    style: Style,
    window: &Window,
    cx: &App,
) -> Row {
    let baseline = baseline(style);
    let mut pieces = Vec::new();
    let mut width = x;
    for (part, look) in inline.runs(range.clone()) {
        let size = size_of(look, style);
        let whole = inline.runs(0..inline.text.len());
        let span = whole
            .map(|run| run.0)
            .find(|run| run.contains(&part.start))
            .unwrap_or(part.clone());
        if part.start == span.start {
            x += pad(look, style);
        }
        for (from, text) in cuts(&inline.text, part.clone(), range.start, look) {
            if text == "\t" {
                x = next_stop(x, look, style, window, cx);
                continue;
            }
            let first = text.chars().next().unwrap_or_default();
            let before = inline.text[range.start..from].chars().next_back();
            x -= squeeze(before, first, look, size);
            let line = shape(text, look, size, window, cx);
            let wide = f32::from(line.width);
            let solid = text.trim_end_matches(' ');
            let piece = Piece {
                line,
                look,
                size,
                x,
                width: wide,
                pad: pad(look, style),
                // 上標提高三分之一個字，下標降低五分之一個字。
                baseline: baseline
                    - match look.script {
                        0 => 0.0,
                        1 => (style.size / 3.0).round(),
                        _ => -(style.size / 5.0).round(),
                    },
                range: from..from + text.len(),
            };
            width = x + if solid.len() == text.len() || piece.is_mixed() {
                wide
            } else {
                piece.line.x_for_index(solid.len()).into()
            };
            pieces.push(piece);
            x += wide;
        }
        if pad(look, style) > 0.0 && part.end == span.end {
            x += pad(look, style);
            width = x;
        }
    }
    Row {
        top,
        range,
        pieces,
        width,
    }
}
