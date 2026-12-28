//! 哪裡可以換行，規則和 Chrome 相同。

use icu_segmenter::{
    LineSegmenter,
    options::{LineBreakOptions, LineBreakStrictness},
};
use unicode_segmentation::UnicodeSegmentation as _;

/// 英文、數字與半形符號之間。Chrome 用自己的表，網址與路徑才不會在每個斜線斷開。
fn between_ascii(before: char, after: char) -> bool {
    let opens = matches!(after, '(' | '<' | '[' | '{');
    match before {
        '-' => !matches!(
            after,
            '0'..='9' | '!' | '$' | ')' | ',' | '.' | '/' | ':' | ';' | '?' | ']' | '}'
        ),
        '?' => !matches!(
            after,
            '!' | '"' | '\'' | ')' | ',' | '.' | '/' | ':' | ';' | '?' | ']' | '}'
        ),
        '!' | '"' | '#' | '%' | '&' | ')' | '*' | '+' | ',' | '.' | ':' | ';' | '=' | '>'
        | '\\' | ']' | '|' | '}' | '~' => opens,
        _ => false,
    }
}

/// 每個可以換行的位置，不含開頭，包含結尾。空白算在前一行。
pub fn breaks(text: &str) -> Vec<usize> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut options = LineBreakOptions::default();
    options.strictness = Some(LineBreakStrictness::Normal);
    let segmenter = LineSegmenter::new_for_non_complex_scripts(options);
    let mut found: Vec<usize> = segmenter.segment_str(text).filter(|ix| *ix > 0).collect();
    let printable = |c: char| c.is_ascii_graphic();
    found.retain(|&ix| {
        let before = text[..ix].chars().next_back();
        let after = text[ix..].chars().next();
        match before.zip(after) {
            Some((a, b)) if printable(a) && printable(b) => between_ascii(a, b),
            _ => true,
        }
    });
    let mut missing = Vec::new();
    let mut before = None;
    for (ix, c) in text.char_indices() {
        let allowed = before.is_some_and(|b| printable(b) && printable(c) && between_ascii(b, c));
        if allowed {
            missing.push(ix);
        }
        before = Some(c);
    }
    found.extend(missing);
    found.sort_unstable();
    found.dedup();
    if found.last() != Some(&text.len()) {
        found.push(text.len());
    }
    found
}

/// 看起來是一個字的範圍，表情符號與組合字不可以拆開。
pub fn graphemes(text: &str) -> impl Iterator<Item = usize> + '_ {
    let starts = text.grapheme_indices(true).map(|(ix, _)| ix);
    starts.skip(1).chain([text.len()])
}
