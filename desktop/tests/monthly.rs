//! 用真的後端與暫存資料庫操作面板。

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions,
    px, size, test::TestWindowExt as _,
};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use token_panel::{
    app,
    lane::Lane,
    panel::Panel,
    report::{self, Page, Query},
    settings::{Settings, Store},
};
use token_usage_insights::{db, reader::Connection};

struct Database(PathBuf);

impl Database {
    fn new(name: &str) -> Self {
        let file = format!("token-panel-{name}-{}.db", std::process::id());
        let path = std::env::temp_dir().join(file);
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).unwrap();
        db::init_db(&conn).unwrap();
        for (turn, date, agent, model, tokens) in [
            (1, "2026-11-20", "codex", "gpt-5.5", 100_000),
            (2, "2026-12-01", "codex", "gpt-5.5", 200_000),
            (3, "2026-12-02", "claude", "claude-opus-5-6", 100_000),
            (4, "2026-12-02", "codex", "no-such-model", 500_000),
        ] {
            conn.execute(
                "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, turn_no,
                    source_kind, model, delta_input, delta_output, delta_total)
                 VALUES (?1, ?2 || 'T00:00:00Z', ?2, 's' || ?3, ?3, 'legacy', ?4, ?5, 0, ?5)",
                (agent, date, turn, model, tokens),
            )
            .unwrap();
        }
        Self(path)
    }

    /// 開啟時先看月報的設定。
    fn store(&self) -> Store {
        let store = Store(Some(self.0.with_extension("json")));
        store.save(&english());
        store
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
        let _ = std::fs::remove_file(self.0.with_extension("json"));
    }
}

fn options() -> WindowOptions {
    let bounds = Bounds::new(Default::default(), size(px(1280.), px(3000.)));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
    }
}

/// 查詢在真的執行緒上跑，測試時鐘不會等它。
fn settle(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "等太久了");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn is_ready(view: &Entity<Panel>, cx: &mut TestAppContext) -> bool {
    view.read_with(cx, |view, _| !view.is_loading())
}

fn label(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) -> String {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).label().unwrap_or_default().to_string()
    })
    .unwrap()
}

fn english() -> Settings {
    Settings {
        language: Some("en".into()),
        monthly: true,
        ..Settings::default()
    }
}

type Load = Arc<dyn Fn(&Connection, &Query) -> Result<Page, String> + Send + Sync>;

/// 開啟面板並等到第一份報表出現。
async fn open(
    database: PathBuf,
    store: Store,
    load: Load,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Panel>) {
    cx.executor().allow_parking();
    cx.update(|cx| app::init(&english(), cx));
    let lane = Rc::new(Lane::new("test", database));
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(options(), cx, move |window, cx| {
                cx.new(|cx| Panel::with_loader(lane, load, store, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, |cx| is_ready(&view, cx));
    (window, view)
}

fn press(window: AnyWindowHandle, keys: &str, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.press(keys, cx);
    })
    .unwrap();
}

fn has(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

fn click(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
}

fn click_row(window: AnyWindowHandle, id: (&'static str, usize), cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn the_report_shows_backend_numbers_and_moves_between_months(cx: &mut TestAppContext) {
    let database = Database::new("months");
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), database.store(), load, cx).await;

    assert_eq!(label(window, "period", cx), "2026-12");
    assert!(label(window, "card-total", cx).contains("800k"));
    // gpt-5.5 $5 × 0.2 + Opus 5.6 $4 × 0.1；沒有官方價格的 50 萬 Token 另外標示。
    let cost = label(window, "card-cost", cx);
    assert!(
        cost.contains("$1.40") && cost.contains("500k unpriced"),
        "{cost}"
    );

    press(window, "secondary-[", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-11");
    assert!(label(window, "card-cost", cx).contains("$0.50"));

    // 和原版一樣可以翻到沒有資料的月份，畫面會說明而不是留著舊數字。
    for _ in 0..2 {
        click(window, "newer", cx);
        settle(cx, |cx| is_ready(&view, cx));
    }
    assert_eq!(label(window, "period", cx), "2027-01");
    assert!(label(window, "notice", cx).contains("2027-01"));
    assert!(!has(window, "card-total", cx));
}

#[gpui_kit::test]
async fn an_agent_is_remembered_and_hides_the_combined_sections(cx: &mut TestAppContext) {
    let database = Database::new("agent");
    let store = || Store(Some(database.0.with_extension("json")));
    database.store();
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), store(), load, cx).await;
    assert!(has(window, "agents", cx) && has(window, "agent-trend", cx));

    // 第一列是費用最高的 Codex。
    click_row(window, ("share", 0), cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert!(label(window, "card-total", cx).contains("700k"));
    assert!(!has(window, "agents", cx) && !has(window, "agent-trend", cx));
    assert_eq!(store().load().agent, "codex");

    click(window, "agent-all", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert!(has(window, "agents", cx));
}

#[gpui_kit::test]
async fn a_model_opens_its_sessions_and_closes_again(cx: &mut TestAppContext) {
    let database = Database::new("model");
    let load = Arc::new(report::load);
    let (window, _) = open(database.0.clone(), database.store(), load, cx).await;
    let session = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let row = window.try_find(("session", 2usize))?;
            Some(row.label().unwrap_or_default().to_string())
        })
        .unwrap()
    };
    assert_eq!(session(cx), None);
    // 用量最大的是沒有官方價格的模型，只有一個會話 s4。
    click_row(window, ("model-toggle", 0), cx);
    settle(cx, |cx| session(cx).is_some());
    assert!(session(cx).unwrap().ends_with("s4"));
    click_row(window, ("model-toggle", 0), cx);
    assert_eq!(session(cx), None);
}

#[gpui_kit::test]
async fn the_menu_works_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let database = Database::new("menu");
    let store = || Store(Some(database.0.with_extension("json")));
    database.store();
    let load = Arc::new(report::load);
    let (window, _) = open(database.0.clone(), store(), load, cx).await;
    // 依序是側欄收合、搜尋、更多……一路按 Tab 總會走到「更多」。
    let focused = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find("more").focused() == Some(true)
        })
        .unwrap()
    };
    let mut steps = 0;
    while !focused(cx) {
        press(window, "tab", cx);
        steps += 1;
        assert!(steps < 80, "按 Tab 走不到「更多」");
    }
    press(window, "enter", cx);
    assert!(has(window, "menu", cx));
    press(window, "escape", cx);
    assert!(!has(window, "menu", cx));
    assert!(focused(cx), "關閉後焦點要回到按鈕");

    // 同步、主題……第二項是切換主題。
    press(window, "enter", cx);
    press(window, "down", cx);
    press(window, "down", cx);
    press(window, "enter", cx);
    assert!(!store().load().dark);
    press(window, "secondary-b", cx);
    assert!(store().load().collapsed);
}

#[gpui_kit::test]
async fn an_older_answer_never_replaces_a_newer_one(cx: &mut TestAppContext) {
    let database = Database::new("stale");
    let (go, gate) = mpsc::channel::<()>();
    let (gate, asked) = (Mutex::new(gate), Arc::new(Mutex::new(Vec::new())));
    let log = asked.clone();
    // 11 月的查詢會卡住，直到使用者已經改看別的月份。
    let load = Arc::new(move |conn: &Connection, query: &Query| {
        log.lock().unwrap().push(query.period.text());
        if query.period.text().as_deref() == Some("2026-11") {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
        }
        report::load(conn, query)
    });
    let (window, view) = open(database.0.clone(), database.store(), load, cx).await;

    press(window, "secondary-[", cx);
    settle(cx, |_| asked.lock().unwrap().len() == 2);
    press(window, "secondary-]", cx);
    go.send(()).unwrap();
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-12");
    assert!(label(window, "card-total", cx).contains("800k"));
    assert_eq!(asked.lock().unwrap().len(), 3);
}

#[gpui_kit::test]
async fn a_failed_reload_keeps_the_page_that_is_still_shown(cx: &mut TestAppContext) {
    let database = Database::new("failed");
    let load = Arc::new(|conn: &Connection, query: &Query| {
        if query.period.text().as_deref() == Some("2026-11") {
            return Err("disk I/O error".to_string());
        }
        report::load(conn, query)
    });
    let (window, view) = open(database.0.clone(), database.store(), load, cx).await;
    press(window, "secondary-[", cx);
    settle(cx, |cx| is_ready(&view, cx));
    // 標題退回 12 月，才不會和還留著的內容對不上。
    assert_eq!(label(window, "period", cx), "2026-12");
    assert!(label(window, "card-total", cx).contains("800k"));
    let toast = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window
                .find(("toast-box", 1usize))
                .label()
                .unwrap()
                .to_string()
        })
        .unwrap();
    assert!(toast.contains("disk I/O error"), "{toast}");
}

#[gpui_kit::test]
async fn a_missing_database_is_explained_and_can_be_retried(cx: &mut TestAppContext) {
    let load = Arc::new(report::load);
    let missing = PathBuf::from("/nonexistent/none.db");
    let (window, _) = open(missing, Store(None), load, cx).await;
    assert!(!label(window, "notice", cx).is_empty());
    assert!(has(window, "again", cx));
}
