//! 把回覆的 Markdown 變成區塊。規則跟著網頁用的 marked（GFM）。
//!
//! 內容來自記錄檔，不可信：圖片只顯示名稱，不會下載；只有 http(s) 連結可以開啟；看不見
//! 或會改變方向的字元會顯示出來。

use super::flow::{Inline, Look};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use url::Url;

/// 更深的清單與引用攤平在這一層，避免惡意內容用盡記憶體。
const DEEPEST: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(Inline),
    Heading(Inline),
    Code(String),
    Rule,
    /// 編號清單從 `start` 開始。
    List {
        start: Option<u64>,
        items: Vec<Item>,
    },
    Quote(Vec<Block>),
    /// 第一列是標題。
    Table(Vec<Vec<Inline>>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub done: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub blocks: Vec<Block>,
    /// `Look::link` 指到這裡。
    pub links: Vec<String>,
}

/// 把看不見的字元寫出來，指令與網址才不會和看起來的不同。
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\t' => out.push(c),
            '\r' => {}
            '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{61c}'
            | '\u{200b}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}' => out.push_str(&format!("⟨U+{:04X}⟩", c as u32)),
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

/// 可以開啟的網址。寫法統一過，才不能偽裝成別的網站。
pub fn safe_link(raw: &str) -> Option<String> {
    if raw.len() > 2048 {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    let web = matches!(url.scheme(), "https" | "http")
        && url.host_str().is_some_and(|host| !host.is_empty());
    // `https://github.com@evil.example/` 看起來像另一個網站。
    let plain = url.username().is_empty() && url.password().is_none();
    (web && plain).then(|| url.into())
}

/// 正在收集的區塊。
enum Open {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List(Option<u64>, Vec<Item>),
    Item(Item),
    Table(Vec<Vec<Inline>>),
    /// 超過最深的層數，內容直接放進外層。
    Flat,
}

struct Reader {
    open: Vec<Open>,
    line: Inline,
    look: Look,
    /// 粗體與斜體可以重疊。
    bold: usize,
    italic: usize,
    strike: usize,
    code: Option<String>,
    links: Vec<String>,
    /// HTML 寫的粗體、斜體等，要對應到結尾。
    tags: Vec<&'static str>,
}

pub fn parse(source: &str) -> Document {
    let source = visible(source);
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut reader = Reader {
        open: vec![Open::Root(Vec::new())],
        line: Inline::default(),
        look: Look::default(),
        bold: 0,
        italic: 0,
        strike: 0,
        code: None,
        links: Vec::new(),
        tags: Vec::new(),
    };
    for event in Parser::new_ext(&source, options) {
        reader.event(event);
    }
    reader.end_line();
    while reader.open.len() > 1 {
        reader.close();
    }
    let Some(Open::Root(blocks)) = reader.open.pop() else {
        return Document::default();
    };
    Document {
        blocks,
        links: reader.links,
    }
}

impl Reader {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => match &mut self.code {
                Some(code) => code.push_str(&text),
                None => self.text(&text),
            },
            Event::Code(text) => {
                let look = Look {
                    code: true,
                    ..self.look()
                };
                // 反引號裡的換行顯示成空白。
                self.line.push(&text.replace('\n', " "), look);
            }
            Event::SoftBreak => {
                let look = self.look();
                self.line.push(" ", look);
            }
            Event::HardBreak => self.line.push("\n", Look::default()),
            Event::Rule => self.add(Block::Rule),
            Event::TaskListMarker(done) => {
                if let Some(Open::Item(item)) = self.open.last_mut() {
                    item.done = Some(done);
                }
                self.line.push("\u{a0}", Look::default());
            }
            Event::InlineHtml(html) => self.html(&html),
            Event::Html(html) => {
                self.html(html.trim_end_matches('\n'));
                let look = self.look();
                self.line.push(" ", look);
            }
            Event::FootnoteReference(name) => self.text(&format!("[^{name}]")),
            Event::InlineMath(text) | Event::DisplayMath(text) => self.text(&text),
        }
    }

    fn look(&self) -> Look {
        Look {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            ..self.look
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } | Tag::HtmlBlock => self.end_line(),
            Tag::BlockQuote(_) => self.nest(Open::Quote(Vec::new())),
            Tag::List(start) => self.nest(Open::List(start, Vec::new())),
            Tag::Item => {
                self.end_line();
                self.open.push(Open::Item(Item::default()));
            }
            Tag::CodeBlock(kind) => {
                self.end_line();
                let _: CodeBlockKind = kind;
                self.code = Some(String::new());
            }
            Tag::Table(columns) => {
                self.end_line();
                let _: Vec<Alignment> = columns;
                self.open.push(Open::Table(Vec::new()));
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(Open::Table(rows)) = self.open.last_mut() {
                    rows.push(Vec::new());
                }
            }
            Tag::TableCell => self.line = Inline::default(),
            Tag::Strong => self.bold += 1,
            Tag::Emphasis => self.italic += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => self.look.link = self.link(&dest_url),
            Tag::Image { .. } => {
                let look = self.look();
                self.line.push("🖼 ", look);
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.end_line(),
            TagEnd::Heading(_) => {
                let line = std::mem::take(&mut self.line);
                self.add(Block::Heading(trimmed(line)));
                self.tags.clear();
            }
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::Table => {
                self.end_line();
                self.close();
            }
            TagEnd::CodeBlock => {
                if let Some(code) = self.code.take() {
                    self.add(Block::Code(code));
                }
            }
            TagEnd::TableCell => {
                let line = trimmed(std::mem::take(&mut self.line));
                if let Some(Open::Table(rows)) = self.open.last_mut()
                    && let Some(row) = rows.last_mut()
                {
                    row.push(line);
                }
            }
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => self.look.link = None,
            _ => {}
        }
    }

    fn nest(&mut self, open: Open) {
        self.end_line();
        let deep = self.open.len() >= DEEPEST;
        // 清單與它的項目要成對，攤平時清單仍保留，只有引用不再往內縮。
        self.open.push(match open {
            Open::Quote(_) if deep => Open::Flat,
            open => open,
        });
    }

    fn add(&mut self, block: Block) {
        for open in self.open.iter_mut().rev() {
            match open {
                Open::Root(blocks) | Open::Quote(blocks) => return blocks.push(block),
                Open::Item(item) => return item.blocks.push(block),
                Open::List(..) | Open::Table(_) | Open::Flat => {}
            }
        }
    }

    fn close(&mut self) {
        match self.open.pop() {
            Some(Open::Quote(blocks)) => self.add(Block::Quote(blocks)),
            Some(Open::List(start, items)) => {
                // 太深的清單改放在同一層。
                if self.open.len() > DEEPEST {
                    for item in items {
                        item.blocks.into_iter().for_each(|block| self.add(block));
                    }
                } else {
                    self.add(Block::List { start, items });
                }
            }
            Some(Open::Item(item)) => {
                if let Some(Open::List(_, items)) = self.open.last_mut() {
                    items.push(item);
                }
            }
            Some(Open::Table(rows)) => self.add(Block::Table(rows)),
            Some(Open::Flat) => {}
            Some(root @ Open::Root(_)) => self.open.push(root),
            None => {}
        }
    }

    fn end_line(&mut self) {
        // 沒有關閉的 `<sup>` 只影響同一段。
        self.look.script = 0;
        let line = trimmed(std::mem::take(&mut self.line));
        if !line.text.is_empty() {
            self.add(Block::Text(line));
        }
    }

    fn link(&mut self, url: &str) -> Option<usize> {
        let url = safe_link(url)?;
        self.links.push(url);
        Some(self.links.len() - 1)
    }

    /// 一般文字。網址不用寫成連結也可以點，和 GFM 相同。
    fn text(&mut self, text: &str) {
        let look = self.look();
        if look.link.is_some() {
            return self.line.push(text, look);
        }
        let mut rest = text;
        while let Some((start, end)) = bare_url(rest) {
            self.line.push(&rest[..start], look);
            let shown = &rest[start..end];
            let url = if shown.starts_with("www.") {
                format!("http://{shown}")
            } else {
                shown.to_string()
            };
            let link = self.link(&url);
            self.line.push(shown, Look { link, ..look });
            rest = &rest[end..];
        }
        self.line.push(rest, look);
    }

    /// 只認得常見的排版標籤；其他的原樣顯示，不會執行也不會消失。
    fn html(&mut self, html: &str) {
        let mut rest = html;
        while let Some(start) = rest.find('<') {
            let look = self.look();
            self.line.push(&rest[..start], look);
            rest = &rest[start..];
            if let Some(end) = rest.starts_with("<!--").then(|| rest.find("-->")).flatten() {
                rest = &rest[end + 3..];
                continue;
            }
            let Some(end) = rest.find('>') else { break };
            let tag = &rest[1..end];
            if !self.tag(tag) {
                let look = self.look();
                self.line.push(&rest[..=end], look);
            }
            rest = &rest[end + 1..];
        }
        let look = self.look();
        self.line.push(rest, look);
    }

    fn tag(&mut self, tag: &str) -> bool {
        let closing = tag.starts_with('/');
        let name = tag.trim_start_matches('/');
        let end = name
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(name.len());
        let kind = match name[..end].to_ascii_lowercase().as_str() {
            "br" => {
                self.line.push("\n", Look::default());
                return true;
            }
            "b" | "strong" | "summary" => "b",
            "i" | "em" => "i",
            "del" | "s" | "strike" => "s",
            "sup" | "sub" => {
                let up = name[..end].eq_ignore_ascii_case("sup");
                self.look.script = match (closing, up) {
                    (true, _) => 0,
                    (false, true) => 1,
                    (false, false) => -1,
                };
                return true;
            }
            "p" | "div" | "span" | "details" | "kbd" | "small" | "u" | "ins" | "center" => {
                return true;
            }
            _ => return false,
        };
        let known = self.tags.iter().rposition(|open| *open == kind);
        let count = match kind {
            "b" => &mut self.bold,
            "i" => &mut self.italic,
            _ => &mut self.strike,
        };
        match (closing, known) {
            (false, _) => {
                *count += 1;
                self.tags.push(kind);
            }
            (true, Some(ix)) => {
                *count = count.saturating_sub(1);
                self.tags.remove(ix);
            }
            (true, None) => {}
        }
        true
    }
}

/// 去掉頭尾的空白與換行，連續的空白合成一個。
fn trimmed(line: Inline) -> Inline {
    let mut out = Inline::default();
    let mut at = 0;
    let mut blank = true;
    for (length, look) in &line.looks {
        let part = &line.text[at..at + length];
        at += length;
        let mut kept = String::with_capacity(part.len());
        for c in part.chars() {
            let space = matches!(c, ' ' | '\t');
            if c == '\n' {
                while kept.ends_with(' ') {
                    kept.pop();
                }
            }
            if !(space && blank) {
                kept.push(if space { ' ' } else { c });
            }
            blank = space || c == '\n';
        }
        out.push(&kept, *look);
    }
    // 行尾的空白不顯示。
    let end = out.text.trim_end().len();
    let mut extra = out.text.len() - end;
    out.text.truncate(end);
    while let Some((length, _)) = out.looks.last_mut().filter(|_| extra > 0) {
        let cut = extra.min(*length);
        *length -= cut;
        extra -= cut;
        if *length == 0 {
            out.looks.pop();
        }
    }
    out
}

/// 文字裡第一個網址的範圍。結尾的標點不算。
fn bare_url(text: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    loop {
        let found = ["https://", "http://", "www."]
            .iter()
            .filter_map(|head| Some((from + text[from..].find(head)?, head.len())))
            .min()?;
        let (start, head) = found;
        let before = text[..start].chars().next_back();
        let rest = &text[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '<' || !c.is_ascii())
            .unwrap_or(rest.len());
        let mut end = rest[..end]
            .trim_end_matches(['?', '!', '.', ',', ':', '*', '_', '~', '\'', '"', ';'])
            .len();
        while rest[..end].ends_with(')')
            && rest[..end].matches(')').count() > rest[..end].matches('(').count()
        {
            end -= 1;
        }
        let starts = before.is_none_or(|c| !c.is_ascii_alphanumeric());
        if starts && end > head {
            return Some((start, start + end));
        }
        from = start + head;
    }
}

impl Document {
    /// 網頁的 `textContent`：收合時的預覽與搜尋都用它。
    pub fn text(&self) -> String {
        let mut out = String::new();
        write(&self.blocks, &mut out);
        out
    }
}

fn write(blocks: &[Block], out: &mut String) {
    for block in blocks {
        match block {
            Block::Text(line) | Block::Heading(line) => out.push_str(&line.text),
            Block::Code(code) => out.push_str(code),
            Block::Rule => {}
            Block::Quote(blocks) => {
                out.push('\n');
                write(blocks, out);
            }
            Block::List { items, .. } => {
                out.push('\n');
                for item in items {
                    write(&item.blocks, out);
                    // 項目裡的最後一段已經換行，再加一次會多出空行。
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            Block::Table(rows) => {
                for row in rows {
                    out.push('\n');
                    for cell in row {
                        out.push_str(&cell.text);
                        out.push('\n');
                    }
                }
            }
        }
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(source: &str) -> Vec<String> {
        let texts = parse(source).blocks.into_iter();
        texts
            .map(|block| match block {
                Block::Text(line) | Block::Heading(line) => line.text,
                block => format!("{block:?}"),
            })
            .collect()
    }

    #[test]
    fn addresses_in_plain_text_are_links() {
        let links = |text: &str| parse(text).links;
        assert_eq!(
            links("see https://example.com/a_b. and (www.example.org/x)."),
            ["https://example.com/a_b", "http://www.example.org/x"]
        );
        assert_eq!(
            links("[a](javascript:alert(1)) [b](file:///etc/passwd)"),
            [""; 0]
        );
        assert_eq!(links("https://github.com@evil.example/"), [""; 0]);
        // 西里爾字母冒充的網址會露出原形。
        assert_eq!(
            links("[x](https://аpple.com)"),
            ["https://xn--pple-43d.com/"]
        );
        assert_eq!(texts("xhttps://a.b http://"), ["xhttps://a.b http://"]);
    }

    #[test]
    fn html_is_formatting_or_plain_text_and_never_runs() {
        assert_eq!(texts("a <b>b</b><br>c <kbd>K</kbd>"), ["a b\nc K"]);
        assert_eq!(
            texts("<script>alert(1)</script>"),
            ["<script>alert(1)</script>"]
        );
        assert_eq!(texts("run <tool_call> now"), ["run <tool_call> now"]);
        assert_eq!(texts("![pic](https://evil.example/x.png)"), ["🖼 pic"]);
        assert_eq!(texts("rm \u{202e}txt"), ["rm ⟨U+202E⟩txt"]);
    }

    #[test]
    fn a_folded_list_has_no_empty_lines() {
        let folded = |source: &str| parse(source).text().trim().to_string();
        assert_eq!(folded("- 一\n- 二\n- 三"), "一\n二\n三");
        assert_eq!(folded("1. a\n   - b\n   - c\n2. d"), "a\n\nb\nc\n\nd");
    }

    #[test]
    fn an_open_superscript_ends_with_its_paragraph() {
        let blocks = parse("E=mc<sup>2\n\nnext").blocks;
        let scripts = |block: &Block| match block {
            Block::Text(line) => line.looks.iter().map(|look| look.1.script).collect(),
            _ => Vec::new(),
        };
        assert_eq!(
            [scripts(&blocks[0]), scripts(&blocks[1])],
            [vec![0, 1], vec![0]]
        );
    }

    #[test]
    fn deep_nesting_is_flattened() {
        fn depth(blocks: &[Block]) -> usize {
            let inner = blocks.iter().map(|block| match block {
                Block::Quote(blocks) => 1 + depth(blocks),
                Block::List { items, .. } => {
                    1 + items
                        .iter()
                        .map(|item| depth(&item.blocks))
                        .max()
                        .unwrap_or(0)
                }
                _ => 0,
            });
            inner.max().unwrap_or(0)
        }
        for deep in [
            format!("{}x", "> ".repeat(2000)),
            format!("{}x", "- ".repeat(2000)),
            format!("{}x{}", "**a ".repeat(2000), "**".repeat(2000)),
            format!("{}x", "<b>".repeat(5000)),
            format!("{}x", "[".repeat(5000)),
        ] {
            let started = std::time::Instant::now();
            let document = parse(&deep);
            assert!(document.text().contains('x'));
            assert!(depth(&document.blocks) <= DEEPEST + 1, "{}", &deep[..9]);
            assert!(started.elapsed().as_secs() < 2, "{}", &deep[..9]);
        }
    }
}
