//! 不開視窗，直接畫出月報並存成圖片：
//! `DB=<資料庫> SHOTS=<輸出資料夾> cargo test --release --test shots`

use gpui_kit::{
    AppContext as _, HeadlessAppContext, assets::Assets, component::ThemeMode, platform, px, size,
    test::TestWindowExt as _,
};
use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};
use token_panel::{app, i18n::Lang, lane::Lane, monthly::Monthly};

fn main() {
    let variable = |name: &str| PathBuf::from(std::env::var(name).expect(name));
    let (database, out) = (variable("DB"), variable("SHOTS"));
    std::fs::create_dir_all(&out).unwrap();
    for (name, mode, language) in [
        ("dark", ThemeMode::Dark, Lang::ZhTw),
        ("light", ThemeMode::Light, Lang::En),
    ] {
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_platform(true).text_system(),
            Arc::new(Assets),
            platform::current_headless_renderer,
        );
        cx.update(|cx| app::init(mode, Some(language), cx));
        let lane = Rc::new(Lane::new("shots", database.clone()));
        let window = cx
            .open_window(size(px(1280.), px(1500.)), |window, cx| {
                cx.new(|cx| Monthly::new(lane, window, cx))
            })
            .unwrap();
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(20));
            cx.advance_clock(Duration::from_millis(20));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        cx.capture_screenshot(window.into())
            .unwrap()
            .save(out.join(format!("{name}.png")))
            .unwrap();
    }
}
