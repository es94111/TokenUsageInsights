//! 不開視窗，直接畫出面板並存成圖片，用來和原版網頁的截圖對照：
//! 時鐘固定在 2026-12-24 15:40 UTC，和原版截圖時相同。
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
    calc::time::set_clock,
    lane::Lane,
    link::Link,
    panel::Panel,
    settings::{Settings, Store},
};

#[derive(Clone, Copy)]
enum Do {
    Hover(f32, f32),
    Click(f32, f32),
    /// 從一點拖曳到另一點，選取文字。
    Drag((f32, f32), (f32, f32)),
    Press(&'static str),
    Scroll(f32),
    /// 在滑鼠所在的地方左右捲動。
    Pan(f32),
    Type(&'static str),
    /// 開啟這個編號的會話。
    Session(&'static str),
    /// 選擇這個檔案匯入。
    Import(&'static str),
    Wait(u64),
}
use Do::*;

struct Scene {
    name: &'static str,
    monthly: bool,
    yearly: bool,
    range: bool,
    dark: bool,
    agent: &'static str,
    language: &'static str,
    size: (f32, f32),
    steps: &'static [Do],
}

const fn scene(name: &'static str, size: (f32, f32), steps: &'static [Do]) -> Scene {
    Scene {
        name,
        monthly: true,
        yearly: false,
        range: false,
        dark: true,
        agent: "all",
        language: "zh-TW",
        size,
        steps,
    }
}

const WIDE: (f32, f32) = (1440.0, 900.0);

/// 前一天是示範資料最完整的 2026-12-23。指定 `NOW` 時改看那一天。
fn day(name: &'static str, height: f32, more: &[Do]) -> Scene {
    let first = if std::env::var("NOW").is_ok() {
        Click(119.0, 502.0)
    } else {
        Press("secondary-[")
    };
    let steps = [&[first], more].concat();
    Scene {
        monthly: false,
        ..scene(name, (1440.0, height), Vec::leak(steps))
    }
}

fn days() -> Vec<Scene> {
    let light = |scene: Scene| Scene {
        dark: false,
        ..scene
    };
    const LONG: f32 = 4060.0;
    const TREND: Do = Click(1310.0, 783.0);
    vec![
        day("day-dark", LONG, &[]),
        light(day("day-light", LONG, &[])),
        day("day-page-dark", 900.0, &[]),
        light(day("day-page-light", 900.0, &[])),
        Scene {
            agent: "codex",
            ..day("day-codex-dark", 2100.0, &[])
        },
        day("day-tip-dark", LONG, &[Hover(934.0, 1030.0)]),
        light(day("day-tip-light", LONG, &[Hover(934.0, 1030.0)])),
        day("day-empty-tip-dark", LONG, &[Hover(618.0, 1130.0)]),
        day("day-trend-dark", LONG, &[TREND]),
        light(day("day-trend-light", LONG, &[TREND])),
        day("day-trend-tip-dark", LONG, &[TREND, Hover(1060.0, 1145.0)]),
        day("day-15min-dark", LONG, &[Click(796.0, 1263.0)]),
        day(
            "day-15min-start-dark",
            LONG,
            &[Click(796.0, 1263.0), Hover(700.0, 1100.0), Pan(-3000.0)],
        ),
        day("day-5min-dark", LONG, &[Click(738.0, 1263.0)]),
        day("day-4hr-dark", LONG, &[Click(1028.0, 1263.0)]),
        day("day-calendar-dark", 900.0, &[Click(140.0, 455.0)]),
        light(day("day-calendar-light", 900.0, &[Click(140.0, 455.0)])),
        day("day-live-dark", 900.0, &[Click(232.0, 564.0)]),
        day("day-folders-dark", LONG, &[Click(860.0, 2175.0)]),
        day("day-bottom-dark", 900.0, &[Scroll(-9000.0)]),
        day("day-family-dark", LONG, &[Hover(1000.0, 3600.0)]),
        day("day-models-dark", LONG, &[Click(520.0, 1476.0)]),
        Scene {
            language: "en",
            ..day("day-english-dark", LONG, &[])
        },
        Scene {
            size: (960.0, 4400.0),
            ..day("day-narrow-dark", 0.0, &[])
        },
        Scene {
            agent: "grok",
            ..day("day-none-dark", 900.0, &[])
        },
        Scene {
            agent: "pi",
            ..day("day-no-data-dark", 900.0, &[Press("secondary-[")])
        },
    ]
}

fn years() -> Vec<Scene> {
    let year = |name, height, steps| Scene {
        yearly: true,
        ..scene(name, (1440.0, height), steps)
    };
    let light = |scene: Scene| Scene {
        dark: false,
        ..scene
    };
    const LONG: f32 = 3400.0;
    // 游標座標和原版截圖時相同：七月、十二月與堆疊圖的七月。
    const TIP: &[Do] = &[Hover(917.0, 1489.0)];
    const LAST: &[Do] = &[Hover(1301.0, 1392.0)];
    const STACKED: &[Do] = &[Hover(929.0, 1079.0)];
    vec![
        year("year-dark", LONG, &[]),
        light(year("year-light", LONG, &[])),
        year("year-tip-dark", LONG, TIP),
        light(year("year-tip-light", LONG, TIP)),
        year("year-tip-last-dark", LONG, LAST),
        year("year-stack-tip-dark", LONG, STACKED),
        light(year("year-stack-tip-light", LONG, STACKED)),
        year("year-2025-dark", LONG, &[Press("secondary-[")]),
        Scene {
            agent: "claude",
            ..year("year-claude-dark", LONG, &[])
        },
        year("year-page-dark", 900.0, &[]),
        year(
            "year-no-data-dark",
            900.0,
            &[Press("secondary-["), Press("secondary-[")],
        ),
    ]
}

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
        scene("toast-dark", WIDE, &[Click(171.0, 368.0)]),
    ]
}

/// 用環境變數指定一個場景，不必改程式就能操作任何地方：
/// `SCENE="名稱 light codex en monthly 1440x900 click:100,200 press:tab type:文字 wait:500"`
fn custom(text: &str) -> Scene {
    let leak = |text: &str| -> &'static str { Box::leak(text.to_owned().into_boxed_str()) };
    let mut parts = text.split_whitespace();
    let mut made = Scene {
        monthly: false,
        ..scene(leak(parts.next().expect("SCENE 沒有名稱")), WIDE, &[])
    };
    let mut steps = Vec::new();
    for part in parts {
        let numbers = |text: &str| -> (f32, f32) {
            let (a, b) = text.split_once([',', 'x']).expect("需要兩個數字");
            (a.parse().unwrap(), b.parse().unwrap())
        };
        match part.split_once(':') {
            Some(("click", at)) => steps.push(Click(numbers(at).0, numbers(at).1)),
            Some(("drag", path)) => {
                let (from, to) = path.split_once('-').expect("drag:x,y-x,y");
                steps.push(Drag(numbers(from), numbers(to)));
            }
            Some(("hover", at)) => steps.push(Hover(numbers(at).0, numbers(at).1)),
            Some(("press", keys)) => steps.push(Press(leak(keys))),
            Some(("type", text)) => steps.push(Type(leak(text))),
            Some(("session", id)) => steps.push(Session(leak(id))),
            Some(("import", path)) => steps.push(Import(leak(path))),
            Some(("scroll", by)) => steps.push(Scroll(by.parse().unwrap())),
            Some(("pan", by)) => steps.push(Pan(by.parse().unwrap())),
            Some(("wait", ms)) => steps.push(Wait(ms.parse().unwrap())),
            Some(_) => panic!("不認得 {part}"),
            None => match part {
                "light" => made.dark = false,
                "monthly" => made.monthly = true,
                "yearly" => made.yearly = true,
                "range" => made.range = true,
                "zh-TW" | "zh-CN" | "en" | "ja" | "ko" => made.language = leak(part),
                _ if part.starts_with(|c: char| c.is_ascii_digit()) => made.size = numbers(part),
                _ => made.agent = leak(part),
            },
        }
    }
    made.steps = Vec::leak(steps);
    made
}

fn main() {
    // 拍圖時不可以跳出系統的密碼視窗。
    token_usage_insights::sync::cloud::secrets::never_ask();
    let variable = |name: &str| PathBuf::from(std::env::var(name).expect(name));
    let (database, out) = (variable("DB"), variable("SHOTS"));
    let only = std::env::var("ONLY").unwrap_or_default();
    std::fs::create_dir_all(&out).unwrap();
    // `NOW` 可以改成別的時間，用來看其他資料庫的某一天。
    set_clock(|| {
        let now = std::env::var("NOW").unwrap_or("2026-12-24T15:40:00Z".into());
        now.parse().expect("NOW 的格式不正確")
    });
    let custom = std::env::var("SCENE").ok().map(|text| custom(&text));
    let is_custom = custom.is_some();
    let listed = scenes().into_iter().chain(days()).chain(years());
    let listed = listed.filter(|_| !is_custom);
    for scene in custom.into_iter().chain(listed) {
        if !is_custom && !only.split(',').any(|part| scene.name.contains(part)) {
            continue;
        }
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_platform(true).text_system(),
            Arc::new(Assets),
            platform::current_headless_renderer,
        );
        let settings = Settings {
            dark: scene.dark,
            monthly: scene.monthly,
            yearly: scene.yearly,
            range: scene.range,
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
        // 用網址指定要看的報表，例如某個區間。
        if let Some(link) = std::env::var("LINK")
            .ok()
            .and_then(|text| Link::parse(&text))
        {
            cx.update(|cx| panel.update(cx, |panel, cx| panel.open_link(&link, cx)));
        }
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
        let mut mouse = point(px(0.0), px(0.0));
        for step in scene.steps {
            let toast = scene.name.starts_with("toast");
            cx.update_window(any, |_, window, cx| match *step {
                Hover(x, y) => {
                    mouse = point(px(x), px(y));
                    hover(x, y, window, cx);
                }
                Pan(by) => {
                    let event = ScrollEvent {
                        position: mouse,
                        delta: ScrollDelta::Pixels(point(px(-by), px(0.0))),
                        ..Default::default()
                    };
                    window.dispatch_event(PlatformInput::Scroll(event), cx);
                }
                Click(x, y) => {
                    hover(x, y, window, cx);
                    window.render_frame(cx);
                    click(x, y, window, cx);
                }
                Drag(from, to) => {
                    hover(from.0, from.1, window, cx);
                    window.render_frame(cx);
                    drag(from, to, window, cx);
                }
                Press(keys) => window.press(keys, cx),
                Type(text) => window.input(text, cx),
                Session(id) => panel.update(cx, |panel, cx| {
                    panel.open_session_named(id, window, cx);
                }),
                Import(path) => panel.update(cx, |panel, cx| {
                    panel.open_import(path.as_ref(), window, cx);
                }),
                Wait(_) => {}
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
            let pause = match *step {
                Wait(ms) => ms,
                _ if toast => 700,
                _ => 1600,
            };
            settle(any, pause, &mut cx);
            let busy = |panel: &Panel| {
                {
                    panel.is_loading()
                        || panel.is_chat_loading()
                        || panel.is_searching()
                        || panel.is_writing()
                }
            };
            while cx.update(|cx| busy(panel.read(cx))) {
                settle(any, 1600, &mut cx);
            }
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

fn drag(from: (f32, f32), to: (f32, f32), window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let button = gpui_kit::MouseButton::Left;
    let down = gpui_kit::MouseDownEvent {
        button,
        position: point(px(from.0), px(from.1)),
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseDown(down), cx);
    let position = point(px(to.0), px(to.1));
    let moved = MouseMoveEvent {
        position,
        pressed_button: Some(button),
        modifiers: Modifiers::default(),
    };
    window.dispatch_event(PlatformInput::MouseMove(moved), cx);
    let up = gpui_kit::MouseUpEvent {
        button,
        position,
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseUp(up), cx);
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
