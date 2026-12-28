//! The interface language: messages, run-time switching and fonts.
use gpui_kit::{App, Font, FontFallbacks, FontWeight, Global, Styled as _, base, component};
use std::fmt::Display;

/// Same order as `LANGS` in build.rs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    /// 等寬文字用的。
    mono: FontFallbacks,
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
    let mut mono = shown.han_fonts();
    if shown == Lang::Ja && cfg!(target_os = "macos") {
        // 瀏覽器的日文等寬字是 Osaka，比 Hiragino 窄，表格才會和網頁一樣寬。
        mono.insert(0, "Osaka".into());
    }
    cx.set_global(Language {
        choice,
        shown,
        fallbacks,
        mono: FontFallbacks::from_fonts(mono),
    });
    component::set_locale(shown.tag());
    cx.refresh_windows();
}

/// For text that is painted directly instead of laid out as an element.
pub fn font(family: &'static str, weight: FontWeight, cx: &App) -> Font {
    let language = cx.global::<Language>();
    let fallbacks = if family == crate::theme::MONO {
        &language.mono
    } else {
        &language.fallbacks
    };
    Font {
        weight,
        fallbacks: Some(fallbacks.clone()),
        ..gpui_kit::font(family)
    }
}

/// 字型的上緣、下緣與行距，單位是 em。
type Edges = (f32, f32, f32);

/// 內附的 IBM Plex Sans 與 Mono 相同。
pub const PLEX: Edges = (1.025, 0.275, 0.0);

/// 內附字型沒有的字由系統字型補上，行高會跟著變。數值取自 macOS 的字型。
pub fn edges(text: &str, language: Lang) -> Option<Edges> {
    const PINGFANG: Edges = (1.06, 0.34, 0.0);
    const HIRAGINO: Edges = (0.88, 0.12, 0.5);
    const GOTHIC: Edges = (0.9, 0.3, 0.0);
    let wide = |c: char| matches!(c, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{d7ff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}');
    let hangul = |c: char| matches!(c, '\u{1100}'..='\u{11ff}' | '\u{ac00}'..='\u{d7ff}');
    let first = text.chars().find(|c| wide(*c))?;
    Some(match language {
        _ if hangul(first) => GOTHIC,
        Lang::Ja => HIRAGINO,
        Lang::Ko => GOTHIC,
        Lang::ZhTw | Lang::ZhCn | Lang::En => PINGFANG,
    })
}

/// The first Han font, for text that is drawn as SVG.
pub fn han_font(cx: &App) -> String {
    let fonts = cx.global::<Language>().fallbacks.fallback_list();
    fonts.first().cloned().unwrap_or_default()
}

/// 韓文字型，斜體的向量圖用。
pub fn hangul_font() -> String {
    Lang::Ko.han_fonts().into_iter().next().unwrap_or_default()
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
