//! 用真的後端與暫存資料庫操作月報。

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions,
    component::ThemeMode, px, size, test::TestWindowExt as _,
};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use token_panel::{
    app,
    i18n::Lang,
    lane::Lane,
    monthly::{self, Monthly},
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
}

impl Drop for Database {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}

fn options() -> WindowOptions {
    let bounds = Bounds::new(Default::default(), size(px(1280.), px(1500.)));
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

fn is_ready(view: &Entity<Monthly>, cx: &mut TestAppContext) -> bool {
    view.read_with(cx, |view, _| !view.is_loading())
}

fn label(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) -> String {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).label().unwrap_or_default().to_string()
    })
    .unwrap()
}

#[gpui_kit::test]
async fn the_report_shows_backend_numbers_and_moves_between_months(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| app::init(ThemeMode::Dark, Some(Lang::En), cx));
    let database = Database::new("months");
    let lane = Rc::new(Lane::new("test", database.0.clone()));
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(options(), cx, move |window, cx| {
                cx.new(|cx| Monthly::new(lane, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, |cx| is_ready(&view, cx));

    assert_eq!(label(window, "month", cx), "2026-12");
    assert!(label(window, "card-total", cx).contains("800k"));
    // gpt-5.5 $5 × 0.2 + Opus 5.6 $4 × 0.1；沒有官方價格的 50 萬 Token 另外標示。
    let cost = label(window, "card-cost", cx);
    assert!(
        cost.contains("$1.40") && cost.contains("500k unpriced"),
        "{cost}"
    );

    // 最新的月份不能再往後，往前則是 11 月。
    for (keys, month) in [("secondary-]", "2026-12"), ("secondary-[", "2026-11")] {
        cx.update_window(window, |_, window, cx| window.press(keys, cx))
            .unwrap();
        settle(cx, |cx| is_ready(&view, cx));
        assert_eq!(label(window, "month", cx), month, "{keys}");
    }
    assert!(label(window, "card-cost", cx).contains("$0.50"));

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("newer", cx);
    })
    .unwrap();
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "month", cx), "2026-12");
}

#[gpui_kit::test]
async fn an_older_answer_never_replaces_a_newer_one(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| app::init(ThemeMode::Dark, Some(Lang::En), cx));
    let database = Database::new("stale");
    let lane = Rc::new(Lane::new("test", database.0.clone()));
    let (open, gate) = mpsc::channel::<()>();
    let (gate, asked) = (Mutex::new(gate), Arc::new(Mutex::new(Vec::new())));
    let log = asked.clone();
    // 11 月的查詢會卡住，直到使用者已經改按「新的月份」。
    let load = Arc::new(move |conn: &Connection, month: Option<String>| {
        log.lock().unwrap().push(month.clone());
        if month.as_deref() == Some("2026-11") {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
        }
        monthly::load(conn, month)
    });
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(options(), cx, move |window, cx| {
                cx.new(|cx| Monthly::with_loader(lane, load, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, |cx| is_ready(&view, cx));

    let press = |keys: &str, cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| window.press(keys, cx))
            .unwrap();
    };
    press("secondary-[", cx);
    settle(cx, |_| asked.lock().unwrap().len() == 2);
    press("secondary-r", cx);
    open.send(()).unwrap();
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "month", cx), "2026-12");
    assert_eq!(asked.lock().unwrap().len(), 3);
}

#[gpui_kit::test]
async fn a_missing_database_is_explained_and_can_be_retried(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| app::init(ThemeMode::Dark, Some(Lang::En), cx));
    let lane = Rc::new(Lane::new("test", PathBuf::from("/nonexistent/none.db")));
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(options(), cx, move |window, cx| {
                cx.new(|cx| Monthly::new(lane, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, |cx| is_ready(&view, cx));
    assert!(!label(window, "status", cx).is_empty());
    assert_eq!(label(window, "month", cx), "—");
}
