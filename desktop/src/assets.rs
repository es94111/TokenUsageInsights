//! 內附的字型、圖示與標誌。授權文字在 `assets/licenses/`。

use gpui_kit::{App, AssetSource, Result, SharedString};
use std::borrow::Cow;

static FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

/// GPUI 畫 SVG 文字時的預設字型，用內附的同一個檔案。
const SVG_FONT: &str = "fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf";
/// GPUI 只會再載入這一個檔案，換成圖表費用文字用的字型。
const SVG_MONO: &str = "fonts/lilex/Lilex-Regular.ttf";
/// 和 GPUI Kit 自己的圖示分開，同名時才不會拿錯。
pub const PREFIX: &str = "panel/";

pub struct Assets;

fn find(name: &str) -> Option<&'static [u8]> {
    let ix = FILES.binary_search_by(|file| file.0.cmp(name)).ok()?;
    Some(FILES[ix].1)
}

/// `logos/pi-logo@24.svg`：把向量標誌改成指定大小。縮小已經畫好的大圖會有鋸齒。
fn sized(name: &str) -> Option<Cow<'static, [u8]>> {
    let (stem, size) = name.strip_suffix(".svg")?.rsplit_once('@')?;
    let text = std::str::from_utf8(find(&format!("{stem}.svg"))?).ok()?;
    let size: u32 = size.parse().ok()?;
    let head = format!(r#"width="{size}" height="{size}""#);
    let sized = text.replacen(r#"width="112" height="112""#, &head, 1);
    Some(Cow::Owned(sized.into_bytes()))
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some(own) = path.strip_prefix(PREFIX) else {
            return match path {
                SVG_FONT => Ok(find("fonts/IBMPlexSans-Regular.ttf").map(Cow::Borrowed)),
                SVG_MONO => Ok(find("fonts/IBMPlexMono-SemiBold.ttf").map(Cow::Borrowed)),
                _ => gpui_kit::assets::Assets.load(path),
            };
        };
        Ok(find(own).map(Cow::Borrowed).or_else(|| sized(own)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

pub fn load_fonts(cx: &App) {
    let fonts = FILES
        .iter()
        .filter(|file| file.0.starts_with("fonts/"))
        .map(|file| Cow::Borrowed(file.1))
        .collect();
    cx.text_system()
        .add_fonts(fonts)
        .expect("內附的字型無法載入");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_file_can_be_found() {
        assert!(FILES.is_sorted_by_key(|file| file.0));
        for (name, data) in FILES {
            assert_eq!(find(name), Some(*data), "{name}");
        }
        assert!(Assets.load(SVG_FONT).unwrap().is_some());
        assert!(Assets.load(SVG_MONO).unwrap().is_some());
        assert!(Assets.load("panel/icons/more.svg").unwrap().is_some());
        let logo = Assets.load("panel/logos/pi-logo@24.svg").unwrap().unwrap();
        assert!(String::from_utf8_lossy(&logo).contains(r#"width="24" height="24""#));
    }
}
