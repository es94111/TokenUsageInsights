//! 對話文字的排版，和 Chrome 實際排出來的位置核對。
//!
//! 需要真的字型，所以用系統的文字引擎執行：`cargo test --test text`

use gpui_kit::{AppContext as _, HeadlessAppContext, Window, platform, px, size};
use std::{collections::BTreeMap, process::ExitCode, sync::Arc};
use token_panel::{
    app,
    assets::Assets,
    settings::Settings,
    text::{
        flow::{Inline, Look},
        markdown,
        page::{BODY, Page, Shape},
    },
};

type Line = (String, f32, f32, f32, f32);

#[derive(serde::Deserialize)]
struct Expected {
    width: f32,
    height: f32,
    text: String,
    lines: Vec<Line>,
    boxes: Vec<(String, f32, f32, f32, f32)>,
}

#[derive(serde::Deserialize)]
struct Golden {
    docs: BTreeMap<String, String>,
    plain: BTreeMap<String, String>,
    out: BTreeMap<String, Expected>,
}

struct Empty;

impl gpui_kit::Render for Empty {
    fn render(
        &mut self,
        _: &mut Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        gpui_kit::Empty
    }
}

/// 每一段文字的左緣、頂端與內容。
fn pieces(page: &Page) -> Vec<(String, f32, f32)> {
    let mut found = Vec::new();
    for text in page.texts.iter().filter(|text| !text.number) {
        for row in &text.flow.rows {
            for piece in &row.pieces {
                let shown = piece.line.text.trim_end_matches(' ').to_string();
                if !shown.is_empty() {
                    let y = text.y + row.top + (text.style.height - 19.0) / 2.0;
                    found.push((shown, text.x + piece.x, y));
                }
            }
        }
    }
    found
}

fn compare(name: &str, page: &Page, expected: &Expected, bad: &mut Vec<String>) {
    // 相鄰的文字樣式相同時，我們只有一段，Chrome 則依標籤分開。
    let mut ours = pieces(page);
    let same_line = |y: &f32| {
        let near = |text: &&(String, f32, f32)| (text.2 - y).abs() < 4.0;
        let line = pieces(page);
        line.iter()
            .filter(near)
            .map(|text| text.0.clone())
            .collect::<String>()
    };
    let off = (page.height - expected.height).abs();
    if off > 1.0 {
        bad.push(format!(
            "{name}: 高 {} 應為 {}",
            page.height, expected.height
        ));
    }
    // 只有一行時寬度由內容決定。
    if (page.width - expected.width).abs() > 1.0 {
        bad.push(format!("{name}: 寬 {} 應為 {}", page.width, expected.width));
    }
    for (text, x, y, ..) in &expected.lines {
        let first = text.split('\n').next().unwrap_or_default();
        let wanted = first.trim();
        let lead = first.len() - first.trim_start_matches([' ', '\t']).len();
        if wanted.is_empty() {
            continue;
        }
        let found = ours.iter().position(|(ours, _, top)| {
            let ours = ours.trim();
            (ours.starts_with(wanted) || wanted.starts_with(ours)) && (top - y).abs() < 4.0
        });
        match found {
            Some(ix) => {
                let (_, left, _) = ours.remove(ix);
                if lead == 0 && (left - x).abs() > 1.0 {
                    bad.push(format!("{name}: {wanted:?} 左緣 {left} 應為 {x}"));
                }
            }
            None if same_line(y).contains(wanted) => {}
            None => bad.push(format!("{name}: 找不到 y={y} 的 {wanted:?}")),
        }
    }
    for (tag, x, y, w, h) in &expected.boxes {
        let kind = |shape: &Shape| match tag.as_str() {
            "PRE" => *shape == Shape::Code,
            "HR" => *shape == Shape::Rule,
            "TH" => *shape == Shape::Head,
            "TD" => *shape == Shape::Cell,
            "INPUT" => matches!(shape, Shape::Tick(_)),
            _ => false,
        };
        if !["PRE", "HR", "TH", "TD", "INPUT"].contains(&tag.as_str()) {
            continue;
        }
        let near = |rect: &token_panel::text::page::Rect| {
            let pairs = [(rect.x, x), (rect.y, y), (rect.w, w), (rect.h, h)];
            pairs
                .iter()
                .map(|(a, b)| (*a - **b).abs())
                .fold(0.0, f32::max)
        };
        let shapes = page.shapes.iter().filter(|shape| kind(&shape.1));
        let best = shapes.map(|shape| near(&shape.0)).fold(f32::MAX, f32::min);
        if best > 1.0 {
            bad.push(format!("{name}: {tag} {x},{y} {w}×{h} 差 {best}"));
        }
    }
}

fn main() -> ExitCode {
    let golden: Golden = serde_json::from_str(include_str!("chat.json")).unwrap();
    let mut cx = HeadlessAppContext::with_platform(
        platform::current_platform(true).text_system(),
        Arc::new(Assets),
        platform::current_headless_renderer,
    );
    let settings = Settings {
        language: Some("zh-TW".into()),
        ..Settings::default()
    };
    cx.update(|cx| app::init(&settings, cx));
    let window = cx
        .open_window(size(px(900.0), px(700.0)), |_, cx| cx.new(|_| Empty))
        .unwrap();
    let mut bad = Vec::new();
    let checked = golden.out.len();
    cx.update_window(window.into(), |_, window, cx| {
        for (name, expected) in &golden.out {
            let (source, room) = name.rsplit_once('@').unwrap();
            let room: f32 = room.parse().unwrap();
            let page = match source.strip_prefix("plain-") {
                Some(source) => {
                    let line = Inline::plain(golden.plain[source].clone(), Look::default());
                    let style = token_panel::text::flow::Style { keep: true, ..BODY };
                    Page::plain(&line, style, room, window, cx)
                }
                None => {
                    let document = markdown::parse(&golden.docs[source]);
                    let spaces = |text: &str| text.split_whitespace().collect::<String>();
                    // 圖片改成顯示名稱，其他文字都要相同。
                    let ours = document.text().replace("🖼 替代文字", "");
                    if spaces(&ours) != spaces(&expected.text) {
                        bad.push(format!("{name}: 文字不同\n{ours:?}\n{:?}", expected.text));
                    }
                    Page::markdown(&document, room, window, cx)
                }
            };
            if std::env::var("SHOW").is_ok_and(|show| show == *name) {
                for (text, x, y) in pieces(&page) {
                    println!("{x:7.2} {y:7.2} {text:?}");
                }
            }
            compare(name, &page, expected, &mut bad);
        }
    })
    .unwrap();
    // 很長的內容也不可以讓畫面停住。
    cx.update_window(window.into(), |_, window, cx| {
        let look = Look {
            mono: true,
            ..Look::default()
        };
        for (name, text) in [
            (
                "1 MB 一般輸出",
                "test report::daily::case ... ok 中文 done\n".repeat(23_000),
            ),
            ("1 MB 只有一行", "abcdefghij ".repeat(95_000)),
            ("1 MB 沒有空白", "0123456789abcdef".repeat(65_000)),
        ] {
            let started = std::time::Instant::now();
            let style = token_panel::text::page::CODE;
            let page = Page::plain(&Inline::plain(text, look), style, 560.0, window, cx);
            println!(
                "{name}: {:.0?}，{} 行",
                started.elapsed(),
                page.texts[0].flow.rows.len()
            );
        }
    })
    .unwrap();
    if bad.is_empty() {
        println!("{checked} 種排版和 Chrome 相同");
        return ExitCode::SUCCESS;
    }
    println!("{} 處不同：\n{}", bad.len(), bad.join("\n"));
    ExitCode::FAILURE
}
