//! 各工具的名稱與代表色，和看板的 `ASSISTANT_META` 相同。

use gpui_kit::{Hsla, rgb};

const AGENTS: [(&str, &str, u32); 10] = [
    ("antigravity", "Antigravity", 0x2fb8c5),
    ("copilot", "GitHub Copilot", 0xb92b27),
    ("codex", "Codex", 0x10b981),
    ("claude", "Claude Code", 0x7aa7cf),
    ("cursor", "Cursor", 0xa78bfa),
    ("grok", "Grok Build", 0xf87171),
    ("pi", "Pi Coding Agent", 0x818cf8),
    ("omp", "OMP", 0x2dd4bf),
    ("muse", "Muse Code", 0x3b82f6),
    ("mcode", "MiniMax Code", 0xff8a6b),
];
const UNKNOWN_COLOR: u32 = 0x94a3b8;

fn find(id: &str) -> Option<&'static (&'static str, &'static str, u32)> {
    AGENTS.iter().find(|agent| agent.0 == id)
}

/// 不認得的工具直接顯示 ID，不可以默默略過。
pub fn name(id: &str) -> String {
    find(id).map_or(id, |agent| agent.1).to_string()
}

pub fn color(id: &str) -> Hsla {
    rgb(find(id).map_or(UNKNOWN_COLOR, |agent| agent.2)).into()
}
