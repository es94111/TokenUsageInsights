//! The interface language: messages, run-time switching and fonts.
use gpui_kit::{App, FontFallbacks, Global, Styled as _, base, component};
use std::fmt::Display;

/// Same order as `LANGS` in build.rs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    ZhTw,
    ZhCn,
    En,
    Ja,
    Ko,
}

impl Lang {
    pub const ALL: [Lang; 5] = [Lang::ZhTw, Lang::ZhCn, Lang::En, Lang::Ja, Lang::Ko];

    /// The tag saved in the settings file and used for sorting and dates.
    pub fn tag(self) -> &'static str {
        ["zh-TW", "zh-CN", "en", "ja", "ko"][self as usize]
    }

    /// Its own name, the same in every interface language.
    pub fn name(self) -> &'static str {
        ["繁體中文", "简体中文", "English", "日本語", "한국어"][self as usize]
    }

    /// `detectBrowserLocale` on the web page, plus script tags: macOS reports
    /// `zh-Hant-TW`, which the web version never sees.
    pub fn from_tag(tag: &str) -> Option<Lang> {
        let tag = tag.to_ascii_lowercase().replace('_', "-");
        let mut parts = tag.split(['-', '.']);
        match parts.next()? {
            "zh" => {
                let rest: Vec<&str> = parts.collect();
                let has = |names: &[&str]| rest.iter().any(|part| names.contains(part));
                // The script wins over the region: `zh-Hans-HK` is Simplified.
                Some(if has(&["hans"]) {
                    Lang::ZhCn
                } else if has(&["hant", "tw", "hk", "mo"]) {
                    Lang::ZhTw
                } else {
                    Lang::ZhCn
                })
            }
            "en" => Some(Lang::En),
            "ja" => Some(Lang::Ja),
            "ko" => Some(Lang::Ko),
            _ => None,
        }
    }

    fn system() -> Lang {
        sys_locale::get_locales()
            .find_map(|tag| Lang::from_tag(&tag))
            .unwrap_or(Lang::ZhTw)
    }

    /// The main font, when the system's own would draw the wrong Han shapes.
    fn main_font(self) -> &'static str {
        const SYSTEM: &str = ".SystemUIFont";
        if cfg!(target_os = "windows") {
            // A Chinese or Japanese Windows uses a UI font with Han glyphs of
            // its own, so a fallback font would never be asked.
            return match self {
                Lang::ZhTw => "Microsoft JhengHei UI",
                Lang::ZhCn => "Microsoft YaHei UI",
                Lang::Ja => "Yu Gothic UI",
                Lang::Ko => "Malgun Gothic",
                Lang::En => SYSTEM,
            };
        }
        // Core Text draws PingFang under the system font in the first Chinese
        // of the system's language list, whichever PingFang is asked for.
        let system = sys_locale::get_locales()
            .find(|tag| tag.starts_with("zh"))
            .and_then(|tag| Lang::from_tag(&tag));
        match self {
            Lang::ZhTw if cfg!(target_os = "macos") && system == Some(Lang::ZhCn) => "PingFang TC",
            Lang::ZhCn if cfg!(target_os = "macos") && system == Some(Lang::ZhTw) => "PingFang SC",
            _ => SYSTEM,
        }
    }

    /// Han fonts to try before the system's own order, which follows the
    /// computer's language or region, not this setting. Names a computer does
    /// not have are skipped. The other languages follow, for mixed text.
    fn han_fonts(self) -> Vec<String> {
        let own: [&[&str]; 4] = if cfg!(target_os = "macos") {
            [
                &["PingFang TC"],
                &["PingFang SC"],
                &["Hiragino Sans"],
                &["Apple SD Gothic Neo"],
            ]
        } else if cfg!(target_os = "windows") {
            [
                &["Microsoft JhengHei UI"],
                &["Microsoft YaHei UI"],
                &["Yu Gothic UI", "Meiryo UI"],
                &["Malgun Gothic"],
            ]
        } else {
            [
                &["Noto Sans CJK TC"],
                &["Noto Sans CJK SC"],
                &["Noto Sans CJK JP"],
                &["Noto Sans CJK KR"],
            ]
        };
        let order = match self {
            Lang::ZhTw | Lang::En => [0, 1, 2, 3],
            Lang::ZhCn => [1, 0, 2, 3],
            Lang::Ja => [2, 0, 1, 3],
            Lang::Ko => [3, 0, 1, 2],
        };
        order
            .iter()
            .flat_map(|ix| own[*ix])
            .map(|name| name.to_string())
            .collect()
    }
}

/// A message without values. Only `k` can make one, so it always exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key(u16);

include!(concat!(env!("OUT_DIR"), "/messages.rs"));

/// `None` follows the computer's language.
struct Language {
    choice: Option<Lang>,
    shown: Lang,
    fallbacks: FontFallbacks,
}

impl Global for Language {}

/// Call after `gpui_kit::init` and before the first window.
pub fn init(choice: Option<Lang>, cx: &mut App) {
    base::Root::register_plugin::<HanFonts>(cx, |_, _| HanFonts);
    set_language(choice, cx);
}

pub fn set_language(choice: Option<Lang>, cx: &mut App) {
    let shown = choice.unwrap_or_else(Lang::system);
    let fallbacks = FontFallbacks::from_fonts(shown.han_fonts());
    cx.set_global(Language {
        choice,
        shown,
        fallbacks,
    });
    component::set_locale(shown.tag());
    component::Theme::update(cx, |theme| theme.font_family = shown.main_font().into());
    cx.refresh_windows();
}

pub fn choice(cx: &App) -> Option<Lang> {
    cx.global::<Language>().choice
}

pub fn lang(cx: &App) -> Lang {
    cx.global::<Language>().shown
}

/// Text that is kept somewhere (input placeholders, table columns, menus)
/// must be set again when the language changes; `render` needs nothing.
pub fn observe<V: 'static>(
    cx: &mut gpui_kit::Context<V>,
    set: impl FnMut(&mut V, &mut gpui_kit::Context<V>) + 'static,
) -> gpui_kit::Subscription {
    cx.observe_global::<Language>(set)
}

pub fn t(key: Key, cx: &App) -> &'static str {
    text(key, lang(cx))
}

/// The agent's own wording when it has one: `t(key, assistant)` on the web.
pub fn t_agent(key: Key, agent: &str, cx: &App) -> &'static str {
    t(agent_key(agent, key), cx)
}

pub fn text(key: Key, lang: Lang) -> &'static str {
    TABLE[key.0 as usize][lang as usize]
}

/// Grouped digits; all five languages use the same form.
pub fn number(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn pick(count: u64, one: &'static str, other: &'static str) -> impl Display {
    if count == 1 { one } else { other }
}

/// Gives every text in a window the Han fonts of the interface language.
struct HanFonts;

impl gpui_kit::Render for HanFonts {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        gpui_kit::Empty
    }
}

impl base::RootPlugin for HanFonts {
    fn style(
        &self,
        surface: &mut gpui_kit::Stateful<gpui_kit::Div>,
        _: &mut gpui_kit::Window,
        cx: &mut App,
    ) {
        surface.text_style().font_fallbacks = Some(cx.global::<Language>().fallbacks.clone());
    }
}
