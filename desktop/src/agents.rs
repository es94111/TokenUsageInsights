//! 各工具的名稱、代表色與標誌，和看板的 `assistantMeta` 相同。

use crate::ui::one_line;
use gpui_kit::{Hsla, rgb};

pub const ALL: &str = "all";

struct Meta {
    id: &'static str,
    name: &'static str,
    short: &'static str,
    color: u32,
    logo: &'static str,
    /// 說明文字裡要用代表色標示的名稱，長的在前面。
    marks: &'static [&'static str],
}

const fn meta(
    id: &'static str,
    (name, short): (&'static str, &'static str),
    color: u32,
    logo: &'static str,
    marks: &'static [&'static str],
) -> Meta {
    Meta {
        id,
        name,
        short,
        color,
        logo,
        marks,
    }
}

/// 側欄的順序。
static AGENTS: [Meta; 10] = [
    meta(
        "antigravity",
        ("Antigravity", "Antigravity"),
        0x2fb8c5,
        "antigravity.png",
        &["Antigravity"],
    ),
    meta(
        "copilot",
        ("GitHub Copilot", "Copilot"),
        0xb92b27,
        "githubcopilot.png",
        &["GitHub Copilot"],
    ),
    meta(
        "codex",
        ("Codex", "Codex"),
        0x10b981,
        "codex.png",
        &["Codex Desktop", "Codex CLI"],
    ),
    meta(
        "claude",
        ("Claude Code", "Claude Code"),
        0x7aa7cf,
        "claude-code-logo.svg",
        &["Claude Code"],
    ),
    meta(
        "cursor",
        ("Cursor", "Cursor"),
        0xa78bfa,
        "cursor-logo.svg",
        &["Cursor"],
    ),
    meta(
        "grok",
        ("Grok Build", "Grok"),
        0xf87171,
        "grok-logo.svg",
        &["Grok Build"],
    ),
    meta(
        "pi",
        ("Pi Coding Agent", "Pi"),
        0x818cf8,
        "pi-logo.svg",
        &["Pi coding agent", "Pi Coding Agent"],
    ),
    meta("omp", ("OMP", "OMP"), 0x2dd4bf, "omp-logo.svg", &["OMP"]),
    meta(
        "muse",
        ("Muse Code", "Muse"),
        0x3b82f6,
        "favicon-v2.png",
        &["Muse Code"],
    ),
    meta(
        "mcode",
        ("MiniMax Code", "MiniMax Code"),
        0xff8a6b,
        "mcode-logo.svg",
        &["MiniMax Code"],
    ),
];
const UNKNOWN_COLOR: u32 = 0x94a3b8;

fn find(id: &str) -> Option<&'static Meta> {
    AGENTS.iter().find(|agent| agent.id == id)
}

pub fn ids() -> impl Iterator<Item = &'static str> {
    AGENTS.iter().map(|agent| agent.id)
}

/// 不認得的工具直接顯示 ID，不可以默默略過。
pub fn name(id: &str) -> String {
    find(id).map_or_else(|| one_line(id), |agent| agent.name.to_string())
}

/// 對話裡的發言者名稱，全部大寫。
pub fn sender(id: &str) -> String {
    match id {
        "copilot" => "COPILOT".into(),
        "pi" => "PI".into(),
        "muse" => "MUSE".into(),
        _ => find(id).map_or_else(|| "ASSISTANT".into(), |agent| agent.name.to_uppercase()),
    }
}

pub fn short_name(id: &str) -> String {
    find(id).map_or_else(|| one_line(id), |agent| agent.short.to_string())
}

/// 用代表色寫字。原版在淺色主題的對比只有 2.1～2.9，所以加深到看得清楚。
pub fn text_color(id: &str, dark: bool) -> Hsla {
    let mut color = color(id);
    while !dark && contrast_on_white(color) < 4.5 {
        color.l -= 0.01;
    }
    color
}

fn contrast_on_white(color: Hsla) -> f32 {
    let color = color.to_rgb();
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let light = 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
    1.05 / (light + 0.05)
}

pub fn color(id: &str) -> Hsla {
    rgb(find(id).map_or(UNKNOWN_COLOR, |agent| agent.color)).into()
}

/// 徽章的底色與框線。有些工具用的不是代表色。
pub fn badge(id: &str) -> (Hsla, Hsla) {
    let (hex, ground, edge) = match id {
        "antigravity" => (0x2fb8c5, 0.13, 0.26),
        "claude" => (0x4f7ea8, 0.15, 0.3),
        "cursor" => (0x8b5cf6, 0.15, 0.3),
        "grok" => (0xef4444, 0.13, 0.28),
        "pi" => (0x6366f1, 0.15, 0.3),
        "omp" => (0x0d9488, 0.15, 0.3),
        "muse" => (0x007aff, 0.15, 0.3),
        "mcode" => (0xff6b4a, 0.15, 0.3),
        _ => (
            find(id).map_or(UNKNOWN_COLOR, |agent| agent.color),
            0.15,
            0.3,
        ),
    };
    let color = Hsla::from(rgb(hex));
    (color.alpha(ground), color.alpha(edge))
}

/// 「全部」與不認得的工具使用程式本身的標誌。
pub fn logo(id: &str, dark: bool) -> &'static str {
    match find(id) {
        // 原版在深色主題也用黑色標誌，幾乎看不到。
        Some(agent) if agent.id == "cursor" && dark => "cursor-logo-light.svg",
        Some(agent) => agent.logo,
        None => "favicon-v2.png",
    }
}

/// 把說明文字切成段落，`true` 代表要用代表色標示。
pub fn marked<'a>(id: &str, text: &'a str) -> Vec<(&'a str, bool)> {
    let marks = find(id).map_or(&[][..], |agent| agent.marks);
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some((at, mark)) = marks
        .iter()
        .filter_map(|mark| rest.find(mark).map(|at| (at, *mark)))
        .min_by_key(|found| found.0)
    {
        parts.push((&rest[..at], false));
        parts.push((&rest[at..at + mark.len()], true));
        rest = &rest[at + mark.len()..];
    }
    parts.push((rest, false));
    parts.retain(|part| !part.0.is_empty());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_can_be_read_on_white() {
        for id in ids() {
            assert_eq!(text_color(id, true), color(id));
            assert!(contrast_on_white(text_color(id, false)) >= 4.5, "{id}");
        }
    }

    #[test]
    fn product_names_are_marked_in_the_description() {
        assert_eq!(
            marked("codex", "分析 Codex Desktop 及 Codex CLI 的"),
            [
                ("分析 ", false),
                ("Codex Desktop", true),
                (" 及 ", false),
                ("Codex CLI", true),
                (" 的", false)
            ]
        );
        assert_eq!(marked(ALL, "Codex CLI"), [("Codex CLI", false)]);
    }
}
