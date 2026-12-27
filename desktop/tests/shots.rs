//! 不開視窗，直接畫出面板並存成圖片，用來和原版網頁的截圖對照：
//! `DB=<資料庫> SHOTS=<輸出資料夾> [ONLY=<名稱的一部分>] cargo test --release --test shots`

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, HeadlessAppContext, Modifiers, MouseMoveEvent,
    PlatformInput, ScrollDelta, ScrollEvent, platform, point, px, size, test::TestWindowExt as _,
};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use token_panel::{
    app,
    assets::Assets,
    lane::Lane,
    panel::Panel,
    settings::{Settings, Store},
};

#[derive(Clone, Copy)]
enum Do {
    Hover(f32, f32),
    Click(f32, f32),
    Press(&'static str),
    Scroll(f32),
}
use Do::*;

struct Scene {
    name: &'static str,
    dark: bool,
    agent: &'static str,
    language: &'static str,
    size: (f32, f32),
    steps: &'static [Do],
}

const fn scene(name: &'static str, size: (f32, f32), steps: &'static [Do]) -> Scene {
    Scene {
        name,
        dark: true,
        agent: "all",
        language: "zh-TW",
        size,
        steps,
    }
}

const WIDE: (f32, f32) = (1440.0, 900.0);

fn scenes() -> Vec<Scene> {
    let light = |scene: Scene| Scene {
        dark: false,
        ..scene
    };
    let codex = |scene: Scene| Scene {
        agent: "codex",
        ..scene
    };
    // 游標座標和 `measure.json` 的提示框相同：11-09 那一天。
    const STACKED: &[Do] = &[Hover(682.0, 960.0)];
    const TREND: &[Do] = &[Hover(671.5, 1450.0)];
    const MODEL: &[Do] = &[Click(510.0, 3445.0)];
    const LONG: (f32, f32) = (1440.0, 4240.0);
    vec![
        scene("full-dark", LONG, &[]),
        light(scene("full-light", LONG, &[])),
        codex(scene("full-codex-dark", (1440.0, 2780.0), &[])),
        scene("full-1280-dark", (1280.0, 4240.0), &[]),
        scene("page-dark", WIDE, &[]),
        light(scene("page-light", WIDE, &[])),
        codex(scene("page-codex-light", WIDE, &[])),
        scene("scrolled-dark", WIDE, &[Scroll(-560.0)]),
        scene("tip-stacked-dark", LONG, STACKED),
        light(scene("tip-stacked-light", LONG, STACKED)),
        scene("tip-trend-dark", LONG, TREND),
        light(scene("tip-trend-light", LONG, TREND)),
        scene("model-dark", LONG, MODEL),
        light(scene("model-light", LONG, MODEL)),
        scene("menu-dark", WIDE, &[Click(1379.0, 48.0)]),
        codex(light(scene(
            "menu-codex-light",
            WIDE,
            &[Click(1379.0, 48.0)],
        ))),
        scene("months-dark", WIDE, &[Click(140.0, 460.0)]),
        scene("hover-card-dark", WIDE, &[Hover(640.0, 150.0)]),
        scene("hover-row-dark", WIDE, &[Hover(700.0, 460.0)]),
        scene("hover-agent-dark", WIDE, &[Hover(238.0, 188.0)]),
        scene("hover-search-dark", WIDE, &[Hover(1327.0, 48.0)]),
        scene("focus-dark", WIDE, &[Press("tab"), Press("tab")]),
        scene("collapsed-dark", WIDE, &[Press("secondary-b")]),
        scene("no-data-dark", WIDE, &[Press("secondary-]")]),
        Scene {
            language: "en",
            ..scene("english-dark", LONG, &[])
        },
        Scene {
            agent: "grok",
            ..scene("empty-dark", WIDE, &[])
        },
        scene("narrow-dark", (960.0, 700.0), &[]),
        scene("window-dark", (1440.0, 928.0), &[]),
        light(scene("window-light", (1440.0, 928.0), &[])),
        scene("loading-dark", WIDE, &[]),
        scene("toast-dark", WIDE, &[Click(50.0, 368.0)]),
    ]
}

fn main() {
    let variable = |name: &str| PathBuf::from(std::env::var(name).expect(name));
    let (database, out) = (variable("DB"), variable("SHOTS"));
    let only = std::env::var("ONLY").unwrap_or_default();
    std::fs::create_dir_all(&out).unwrap();
    for scene in scenes() {
        if !only.split(',').any(|part| scene.name.contains(part)) {
            continue;
        }
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_platform(true).text_system(),
            Arc::new(Assets),
            platform::current_headless_renderer,
        );
        let settings = Settings {
            dark: scene.dark,
            language: Some(scene.language.into()),
            agent: scene.agent.into(),
            ..Settings::default()
        };
        let file = std::env::temp_dir().join(format!("shots-{}.json", std::process::id()));
        let store = Store(Some(file.clone()));
        store.save(&settings);
        cx.update(|cx| app::init(&settings, cx));
        let lane = Rc::new(Lane::new("shots", database.clone()));
        let made = Rc::new(RefCell::new(None));
        let slot = made.clone();
        let window = cx
            .open_window(size(px(scene.size.0), px(scene.size.1)), |window, cx| {
                let bar = scene.name.starts_with("window");
                let panel = cx.new(|cx| {
                    let panel = Panel::new(lane, store, window, cx);
                    if bar { panel.with_title_bar() } else { panel }
                });
                *slot.borrow_mut() = Some(panel.clone());
                // 和正式視窗相同的外層，Tab 換焦點與工具提示由它處理。
                cx.new(|cx| gpui_kit::base::Root::new(panel, window, cx))
            })
            .unwrap();
        let any: AnyWindowHandle = window.into();
        let panel: Entity<Panel> = made.borrow_mut().take().unwrap();
        let started = Instant::now();
        if scene.name.starts_with("loading") {
            settle(any, 200, &mut cx);
        } else {
            while cx.update(|cx| panel.read(cx).is_loading()) {
                assert!(started.elapsed() < Duration::from_secs(120), "載入太久");
                settle(any, 50, &mut cx);
            }
            let loaded = started.elapsed();
            settle(any, 1600, &mut cx);
            print!("載入 {loaded:.1?} ");
        }
        for step in scene.steps {
            let toast = scene.name.starts_with("toast");
            cx.update_window(any, |_, window, cx| match *step {
                Hover(x, y) => hover(x, y, window, cx),
                Click(x, y) => {
                    hover(x, y, window, cx);
                    window.render_frame(cx);
                    click(x, y, window, cx);
                }
                Press(keys) => window.press(keys, cx),
                Scroll(by) => {
                    hover(900.0, 500.0, window, cx);
                    window.render_frame(cx);
                    let event = ScrollEvent {
                        position: point(px(900.0), px(500.0)),
                        delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
                        ..Default::default()
                    };
                    window.dispatch_event(PlatformInput::Scroll(event), cx);
                }
            })
            .unwrap();
            settle(any, if toast { 700 } else { 1600 }, &mut cx);
        }
        let started = Instant::now();
        for _ in 0..50 {
            cx.update_window(any, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        let frame = started.elapsed() / 50;
        cx.capture_screenshot(any)
            .unwrap()
            .save(out.join(format!("{}.png", scene.name)))
            .unwrap();
        let _ = std::fs::remove_file(file);
        println!("{} {frame:.1?}", scene.name);
    }
}

fn hover(x: f32, y: f32, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let event = MouseMoveEvent {
        position: point(px(x), px(y)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    };
    window.dispatch_event(PlatformInput::MouseMove(event), cx);
}

fn click(x: f32, y: f32, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent};
    let position = point(px(x), px(y));
    let down = MouseDownEvent {
        button: MouseButton::Left,
        position,
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseDown(down), cx);
    let up = MouseUpEvent {
        button: MouseButton::Left,
        position,
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseUp(up), cx);
}

/// 查詢在真的執行緒上跑，動畫用測試時鐘，兩個都要往前走。
fn settle(window: AnyWindowHandle, ms: u64, cx: &mut HeadlessAppContext) {
    for _ in 0..ms / 50 {
        std::thread::sleep(Duration::from_millis(8));
        cx.advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
}
