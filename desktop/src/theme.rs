//! 顏色與字型，取自原版網頁實際量到的值（不是 `DESIGN.md`，兩者不同）。

use gpui_kit::{
    App, BoxShadow, Global, Hsla, Rgba,
    component::{Theme, ThemeMode},
    point, px, rgb,
};

pub const SANS: &str = "IBM Plex Sans";
pub const MONO: &str = "IBM Plex Mono";

/// 名稱對應原版的 CSS 變數，例如 `surface_1` 是 `--surface-1`。
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub app: Hsla,
    pub sidebar: Hsla,
    pub header: Hsla,
    pub surface_1: Hsla,
    pub surface_2: Hsla,
    pub surface_3: Hsla,
    pub surface_hover: Hsla,
    pub surface_selected: Hsla,
    pub drawer: Hsla,
    pub select: Hsla,
    pub select_hover: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub border_focus: Hsla,
    pub text: Hsla,
    pub secondary: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub purple: Hsla,
    pub gold: Hsla,
    pub red: Hsla,
    pub green: Hsla,
    pub scrollbar: Hsla,
    pub shadow: Hsla,
    /// 背景每 24px 一條的直線，以及由上往下淡出的青色。
    pub stripe: Hsla,
    pub glow: Hsla,
    pub glow_height: f32,
    /// 每日表的推理、快取與總計欄，以及「快取:」小字。
    pub reasoning: Hsla,
    pub cache: Hsla,
    pub total: Hsla,
    pub cache_note: Hsla,
    /// 前三名與模型名稱的徽章文字。
    pub badge_text: Hsla,
    pub chart_text: Hsla,
    pub chart_muted: Hsla,
    pub chart_grid: Hsla,
    pub tip: Hsla,
    pub tip_border: Hsla,
    /// 圖上的費用文字，以及文字外圍與坡度標籤的底色。
    pub chart_cost: Hsla,
    pub tag: Hsla,
    /// K 線：比前一根多、少、相同，以及沒有用量的區間。
    pub up: Hsla,
    pub down: Hsla,
    pub flat: Hsla,
    pub vacant: Hsla,
    /// 移動平均線。
    pub average: Hsla,
}

impl Global for Palette {}

pub fn color(hex: u32, alpha: f32) -> Hsla {
    Hsla::from(rgb(hex)).alpha(alpha)
}

impl Palette {
    fn new(dark: bool) -> Self {
        let pick = |on_dark: (u32, f32), on_light: (u32, f32)| {
            let (hex, alpha) = if dark { on_dark } else { on_light };
            color(hex, alpha)
        };
        let solid = |on_dark, on_light| pick((on_dark, 1.0), (on_light, 1.0));
        Self {
            dark,
            app: solid(0x080b10, 0xf5f7fa),
            sidebar: pick((0x0c1017, 0.94), (0xffffff, 0.94)),
            header: pick((0x080b10, 0.96), (0xf6f8fb, 0.96)),
            surface_1: solid(0x0f141d, 0xffffff),
            surface_2: solid(0x141b26, 0xf3f6fa),
            surface_3: solid(0x1a2431, 0xeaf0f7),
            surface_hover: solid(0x1e2a39, 0xedf3f8),
            surface_selected: pick((0x2fb8c5, 0.11), (0x2f869a, 0.11)),
            drawer: solid(0x0d121a, 0xffffff),
            select: solid(0x121923, 0xeef3f7),
            select_hover: solid(0x172130, 0xe7edf4),
            border: pick((0xd7e1ee, 0.12), (0x0f172a, 0.11)),
            border_strong: pick((0xd7e1ee, 0.20), (0x0f172a, 0.18)),
            border_focus: pick((0x2fb8c5, 0.38), (0x0284c7, 0.28)),
            text: solid(0xf4f7fb, 0x172033),
            secondary: solid(0xc8d2df, 0x475569),
            muted: solid(0x94a3b8, 0x64748b),
            accent: solid(0x2fb8c5, 0x277f92),
            purple: solid(0x7f8ea3, 0x68788d),
            gold: solid(0xf6be4f, 0xb45309),
            red: solid(0xff5c8a, 0xdc2626),
            green: solid(0x31d0aa, 0x047857),
            scrollbar: pick((0xc8d2df, 0.24), (0x475569, 0.28)),
            shadow: pick((0x020810, 0.28), (0x0f172a, 0.12)),
            stripe: pick((0xd7e1ee, 0.025), (0x0f172a, 0.028)),
            glow: pick((0x2fb8c5, 0.055), (0x277f92, 0.06)),
            glow_height: if dark { 416.0 } else { 384.0 },
            // 原版的淺色主題在這幾處沿用深色主題的顏色，對比只有 1.7～2.0，
            // 幾乎看不清楚，所以換成同色系較深的顏色。
            reasoning: solid(0xaeb9c8, 0x64748b),
            cache: solid(0x34d399, 0x047857),
            total: solid(0xfbbf24, 0x92600a),
            cache_note: solid(0xa5b4fc, 0x4f5fc4),
            badge_text: solid(0xc596ff, 0x7e35c8),
            chart_text: solid(0xf3f4f6, 0x1e293b),
            chart_muted: solid(0x9ca3af, 0x64748b),
            chart_grid: pick((0xffffff, 0.05), (0x0f172a, 0.05)),
            tip: pick((0x0f121d, 0.95), (0xffffff, 0.95)),
            tip_border: pick((0xffffff, 0.1), (0x0f172a, 0.1)),
            chart_cost: solid(0xf6be4f, 0xa75808),
            tag: pick((0x0d1118, 0.94), (0xffffff, 0.94)),
            up: solid(0x31d0aa, 0x07845f),
            down: solid(0xff5c8a, 0xd93666),
            flat: solid(0x94a3b8, 0x64748b),
            vacant: pick((0x94a3b8, 0.52), (0x475569, 0.58)),
            average: solid(0x2d8cff, 0x2d8cff),
        }
    }

    /// 浮在上面的面板才有陰影，一般卡片沒有。
    pub fn floating(&self) -> Vec<BoxShadow> {
        let (y, blur) = if self.dark { (12., 28.) } else { (12., 26.) };
        vec![BoxShadow {
            color: self.shadow,
            offset: point(px(0.), px(y)),
            // CSS 的模糊值是標準差的兩倍。
            blur_radius: px(blur / 2.),
            spread_radius: px(0.),
            inset: false,
        }]
    }

    pub fn is(&self, on_dark: Hsla, on_light: Hsla) -> Hsla {
        if self.dark { on_dark } else { on_light }
    }
}

pub fn palette(cx: &App) -> Palette {
    *cx.global::<Palette>()
}

/// CSS `color-mix` 與轉場用的混色。先乘上透明度，透明端的顏色才不會混進來。
pub fn mix(from: Hsla, to: Hsla, share: f32) -> Hsla {
    if share <= 0.0 {
        return from;
    }
    if share >= 1.0 {
        return to;
    }
    let (from, to) = (from.to_rgb(), to.to_rgb());
    let a = from.a + (to.a - from.a) * share;
    if a <= 0.0 {
        return Hsla::transparent_black();
    }
    let channel = |x: f32, y: f32| (x * from.a * (1.0 - share) + y * to.a * share) / a;
    Rgba {
        r: channel(from.r, to.r),
        g: channel(from.g, to.g),
        b: channel(from.b, to.b),
        a,
    }
    .into()
}

/// 要在 [`crate::i18n::init`] 之前呼叫，語言會決定中文字型。
pub fn apply(mode: ThemeMode, cx: &mut App) {
    Theme::change(mode, None, cx);
    let colors = Palette::new(mode.is_dark());
    cx.set_global(colors);
    Theme::update(cx, |theme| {
        theme.background = colors.app;
        theme.foreground = colors.text;
        theme.muted_foreground = colors.muted;
        theme.primary = colors.accent;
        theme.ring = colors.accent;
        theme.border = colors.border;
        theme.font_family = SANS.into();
        theme.mono_font_family = MONO.into();
        theme.font_size = px(16.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_with_transparent_keeps_the_colour() {
        let accent = color(0x2fb8c5, 1.0);
        let half = mix(Hsla::transparent_black(), accent, 0.5).to_rgb();
        let full = accent.to_rgb();
        assert!((half.r - full.r).abs() < 0.01 && (half.a - 0.5).abs() < 0.01);
        assert_eq!(mix(accent, full.into(), 0.0), accent);
    }
}
