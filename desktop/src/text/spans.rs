//! 一行文字裡每個字的左右緣，用來決定滑鼠指著哪個字，以及選取的底色畫在哪裡。
//!
//! 阿拉伯文與希伯來文由右到左，文字的先後和左右位置不同，不能只記每個字從哪裡開始。

use gpui_kit::ShapedLine;
use std::ops::Range;

struct Span {
    /// 在文字裡的位置。
    start: usize,
    left: f32,
    right: f32,
    /// 由右到左。
    back: bool,
}

/// 依文字的先後排列。
pub struct Spans {
    list: Vec<Span>,
    /// 文字的長度。
    end: usize,
}

impl Spans {
    /// `spacing` 是每個字之間另外加上的寬度。
    pub fn new(line: &ShapedLine, spacing: f32) -> Self {
        let glyphs = line.runs.iter().flat_map(|run| run.glyphs.iter());
        let glyphs: Vec<_> = glyphs
            .enumerate()
            .map(|(ix, glyph)| {
                let left = f32::from(glyph.position.x) + spacing * ix as f32;
                (left, glyph.index)
            })
            .collect();
        let width = f32::from(line.width) + spacing * glyphs.len() as f32;
        Self::arrange(glyphs, width, line.text.len())
    }

    /// 由左到右的文字：每個字的位置與左緣。
    pub fn forward(stops: impl IntoIterator<Item = (usize, f32)>, width: f32, end: usize) -> Self {
        let glyphs = stops.into_iter().map(|(start, left)| (left, start));
        Self::arrange(glyphs.collect(), width, end)
    }

    fn arrange(mut glyphs: Vec<(f32, usize)>, width: f32, end: usize) -> Self {
        glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut list: Vec<Span> = Vec::with_capacity(glyphs.len());
        for (ix, &(left, start)) in glyphs.iter().enumerate() {
            let next = glyphs.get(ix + 1);
            let before = ix.checked_sub(1).map(|ix| glyphs[ix].1);
            let back = match next {
                Some(next) if next.1 != start => next.1 < start,
                _ => before.is_some_and(|before| before > start),
            };
            list.push(Span {
                start,
                left,
                right: next.map_or(width, |next| next.0),
                back,
            });
        }
        // 一個字可能由好幾個字形組成。
        list.sort_by(|a, b| a.start.cmp(&b.start).then(a.left.total_cmp(&b.left)));
        list.dedup_by(|next, kept| {
            let same = next.start == kept.start;
            if same {
                kept.right = kept.right.max(next.right);
            }
            same
        });
        Self { list, end }
    }

    /// 畫面上只有前 `kept` 個位元組與「…」，後面看不到的都算在「…」的位置。
    pub fn cut(mut self, kept: usize, whole: usize) -> Self {
        self.list.retain(|span| span.start <= kept);
        self.end = whole;
        self
    }

    /// 每個字從哪裡開始，以及有多寬。
    pub fn widths(&self) -> impl Iterator<Item = (usize, f32)> {
        (self.list.iter()).map(|span| (span.start, span.right - span.left))
    }

    /// 離 `x` 最近的字；超出左右兩邊時是最靠近的那一個。
    fn near(&self, x: f32) -> Option<usize> {
        let away = |span: &Span| (span.left - x).max(x - span.right).max(0.0);
        (0..self.list.len()).min_by(|a, b| away(&self.list[*a]).total_cmp(&away(&self.list[*b])))
    }

    /// 離 `x` 最近的字與字之間。
    pub fn index(&self, x: f32) -> usize {
        let Some(ix) = self.near(x) else { return 0 };
        let span = &self.list[ix];
        let on_left = x - span.left < span.right - x;
        if on_left != span.back {
            return span.start;
        }
        (self.list.get(ix + 1)).map_or(self.end, |next| next.start)
    }

    /// `x` 底下的那個字從哪裡開始。
    pub fn under(&self, x: f32) -> usize {
        self.near(x).map_or(0, |ix| self.list[ix].start)
    }

    /// 選到的字佔了哪些地方：左右緣。左右方向混在一起時可能分成好幾段。
    pub fn areas(&self, range: Range<usize>) -> Vec<(f32, f32)> {
        let chosen = self.list.iter().enumerate().filter(|(ix, span)| {
            let end = self.list.get(ix + 1).map_or(self.end, |next| next.start);
            span.start < range.end && end > range.start
        });
        let mut areas: Vec<_> = chosen.map(|(_, span)| (span.left, span.right)).collect();
        areas.sort_by(|a, b| a.0.total_cmp(&b.0));
        areas.dedup_by(|next, kept| {
            let joined = next.0 <= kept.1 + 0.01;
            if joined {
                kept.1 = kept.1.max(next.1);
            }
            joined
        });
        areas
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「ab」由左到右，後面三個字由右到左，每個字寬 10。
    fn mixed() -> Spans {
        let glyphs = vec![(0.0, 0), (10.0, 1), (20.0, 4), (30.0, 3), (40.0, 2)];
        Spans::arrange(glyphs, 50.0, 5)
    }

    #[test]
    fn letters_running_backwards_are_found_by_their_edges() {
        let spans = mixed();
        assert_eq!(spans.index(1.0), 0);
        assert_eq!(spans.index(19.0), 2);
        // 最右邊是由右到左那一段的開頭，往左是後面的字。
        assert_eq!(spans.index(49.0), 2);
        assert_eq!(spans.index(39.0), 3);
        assert_eq!(spans.index(21.0), 5);
        assert_eq!([22.0, 45.0].map(|x| spans.under(x)), [4, 2]);
    }

    #[test]
    fn a_selection_across_directions_covers_separate_areas() {
        let spans = mixed();
        assert_eq!(spans.areas(0..5), [(0.0, 50.0)]);
        assert_eq!(spans.areas(1..3), [(10.0, 20.0), (40.0, 50.0)]);
        assert_eq!(spans.areas(3..5), [(20.0, 40.0)]);
        assert!(spans.areas(2..2).is_empty());
    }

    #[test]
    fn what_is_hidden_belongs_to_the_ellipsis() {
        let stops = [(0, 0.0), (1, 10.0), (2, 20.0)];
        let spans = Spans::forward(stops, 30.0, 5).cut(2, 40);
        assert_eq!(spans.index(28.0), 40);
        assert_eq!(spans.index(12.0), 1);
        assert_eq!(spans.areas(9..12), [(20.0, 30.0)]);
    }
}
