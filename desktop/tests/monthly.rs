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
    calc::time::set_clock,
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

    press(window, "enter", cx);
    let theme = (0usize..)
        .map_while(|ix| row(window, ("menu-item", ix), cx))
        .position(|name| name.contains("Theme"));
    for _ in 0..=theme.expect("選單裡沒有切換主題") {
        press(window, "down", cx);
    }
    press(window, "enter", cx);
    assert!(!store().load().dark);
    press(window, "secondary-b", cx);
    assert_eq!(store().load().collapsed, Some(true));
}

/// 兩個視窗都用鍵盤操作過時，曾經互相蓋掉對方的焦點，永遠重畫不完。
#[gpui_kit::test]
async fn two_windows_keep_their_own_keyboard_focus(cx: &mut TestAppContext) {
    let (first, second) = (Database::new("first"), Database::new("second"));
    let load = Arc::new(report::load);
    let (one, _) = open(first.0.clone(), first.store(), load.clone(), cx).await;
    press(one, "tab", cx);
    press(one, "tab", cx);
    let (two, view) = open(second.0.clone(), second.store(), load, cx).await;
    press(two, "tab", cx);
    press(two, "tab", cx);
    cx.update(|cx| cx.refresh_windows());
    settle(cx, |cx| is_ready(&view, cx));
    for window in [one, two] {
        assert_eq!(label(window, "period", cx), "2026-12");
    }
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
            return Err("disk I/O error\n in SELECT *\r\n FROM usage".to_string());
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
    assert!(toast.contains("disk I/O error  in SELECT"), "{toast}");
}

#[gpui_kit::test]
async fn a_missing_database_is_explained_and_can_be_retried(cx: &mut TestAppContext) {
    let load = Arc::new(report::load);
    let missing = PathBuf::from("/nonexistent/none.db");
    let (window, _) = open(missing, Store(None), load, cx).await;
    assert!(!label(window, "notice", cx).is_empty());
    assert!(has(window, "again", cx));
}

fn year(name: &str) -> (Database, impl Fn() -> Store) {
    let database = Database::new(name);
    let conn = Connection::open(&database.0).unwrap();
    conn.execute(
        "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, turn_no,
            source_kind, model, delta_input, delta_output, delta_cache_read, delta_total)
         VALUES ('codex', '2025-07-04T00:00:00Z', '2025-07-04', 'old', 1, 'legacy', 'gpt-5.5',
            10000, 0, 30000, 40000)",
        [],
    )
    .unwrap();
    let path = database.0.with_extension("json");
    let store = move || Store(Some(path.clone()));
    store().save(&Settings {
        monthly: false,
        yearly: true,
        ..english()
    });
    (database, store)
}

fn row(
    window: AnyWindowHandle,
    id: (&'static str, usize),
    cx: &mut TestAppContext,
) -> Option<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        Some(window.try_find(id)?.label()?.to_string())
    })
    .unwrap()
}

#[gpui_kit::test]
async fn a_year_adds_up_its_months_and_opens_them(cx: &mut TestAppContext) {
    let (database, store) = year("year");
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), store(), load, cx).await;
    assert_eq!(label(window, "period", cx), "2026");
    // 11 月 $0.50 加 12 月 $1.40。
    assert!(label(window, "card-total", cx).contains("900k"));
    assert!(label(window, "card-cost", cx).contains("$1.90"));
    assert!(label(window, "card-sessions", cx).contains(" 4 "));
    assert!(has(window, "yearly-trend", cx) && !has(window, "monthly-trend", cx));
    // 由新到舊，沒有資料的月份不列出。
    assert_eq!(
        row(window, ("day", 0), cx).unwrap(),
        "2026-12 · 800k · $1.40 +Unpriced"
    );
    assert_eq!(
        row(window, ("day", 1), cx).unwrap(),
        "2026-11 · 100k · $0.50"
    );
    assert_eq!(row(window, ("day", 2), cx), None);
    // 總計由小到大。
    for _ in 0..2 {
        click_row(window, ("sort", 5), cx);
    }
    assert!(row(window, ("day", 0), cx).unwrap().starts_with("2026-11"));

    // 點 11 月開啟月報，表格回到依日期排序；再切回年度仍是同一年，也回到預設的排序。
    click_row(window, ("day", 0), cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-11");
    assert!(has(window, "monthly-trend", cx) && store().load().monthly);
    click(window, "period-yearly", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026");
    assert!(row(window, ("day", 0), cx).unwrap().starts_with("2026-12"));
    assert!(store().load().yearly && !store().load().monthly);
}

#[gpui_kit::test]
async fn years_can_be_stepped_picked_and_left_empty(cx: &mut TestAppContext) {
    set_clock(|| "2026-12-02T03:00:00Z".parse().unwrap());
    let (database, store) = year("years");
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), store(), load, cx).await;
    press(window, "secondary-[", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2025");
    // gpt-5.5 $5 × 0.01 + 快取 $0.5 × 0.03。
    assert!(label(window, "card-cost", cx).contains("$0.07"));
    assert!(label(window, "card-total", cx).contains("30k (75.0%)"));

    click(window, "older", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert!(label(window, "notice", cx).contains("2024"));
    // 沒有資料的年份也留在選單裡，順序由新到舊。
    click(window, "year-select", cx);
    let choices: Vec<_> = (0..4)
        .map_while(|ix| row(window, ("choice", ix), cx))
        .collect();
    assert_eq!(choices, ["2026", "2025", "2024"]);
    click_row(window, ("choice", 1), cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2025");
    click(window, "now", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026");

    // 模型展開後可以開啟某一天的日報。
    click_row(window, ("model-toggle", 0), cx);
    settle(cx, |cx| row(window, ("session-date", 1), cx).is_some());
    click_row(window, ("session-date", 1), cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-12-02");
    assert!(!store().load().yearly);
}

/// 換報表失敗時會退回日報，這時不可以還開著年份選單。
#[gpui_kit::test]
async fn a_failed_switch_closes_the_list_of_the_other_report(cx: &mut TestAppContext) {
    let database = Database::new("switch");
    let (go, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let load = Arc::new(move |conn: &Connection, query: &Query| {
        if matches!(query.period, report::Period::Year(_)) {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
            return Err("disk I/O error".to_string());
        }
        report::load(conn, query)
    });
    let (window, view) = open(database.0.clone(), database.store(), load, cx).await;
    click(window, "period-yearly", cx);
    click(window, "year-select", cx);
    assert!(has(window, "popup-shade", cx));
    go.send(()).unwrap();
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-12");
    assert!(!has(window, "popup-shade", cx));
}

/// 從圖表開啟某個月再回到年報，圖表要從頭選起。
#[gpui_kit::test]
async fn a_chart_forgets_the_month_it_opened(cx: &mut TestAppContext) {
    let (database, store) = year("forget");
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), store(), load, cx).await;
    let enter = |keys: &[&str], cx: &mut TestAppContext| {
        click(window, "period-yearly", cx);
        settle(cx, |cx| is_ready(&view, cx));
        let focused = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("yearly-trend").focused() == Some(true)
            })
            .unwrap()
        };
        for _ in 0..80 {
            if focused(cx) {
                break;
            }
            press(window, "tab", cx);
        }
        for key in keys {
            press(window, key, cx);
        }
        settle(cx, |cx| is_ready(&view, cx));
        label(window, "period", cx)
    };
    assert_eq!(enter(&["left", "enter"], cx), "2026-12");
    assert_eq!(enter(&["enter"], cx), "2026");
}

/// 視窗較矮時清單往上展開，仍要在畫面裡。
#[gpui_kit::test]
async fn a_list_stays_inside_a_short_window(cx: &mut TestAppContext) {
    let (database, store) = year("short");
    let load = Arc::new(report::load);
    let (window, _) = open(database.0.clone(), store(), load, cx).await;
    cx.simulate_window_resize(window, size(px(1280.), px(600.)));
    click(window, "year-select", cx);
    let (field, first, last) = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let choice = |ix: usize| window.find(("choice", ix)).bounds();
            (window.find("year-select").bounds(), choice(0), choice(1))
        })
        .unwrap();
    assert!(first.top() > px(0.0) && last.bottom() < field.top());
}

/// 自動更新後，圖表隱藏的 Agent 與選到的月份都要保持原樣。
#[gpui_kit::test]
async fn an_automatic_update_keeps_the_charts_as_they_were(cx: &mut TestAppContext) {
    let (database, store) = year("keep");
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), store(), load, cx).await;
    // 圖例第一個是費用最高的 Codex。
    click_row(window, ("agent", 0), cx);
    let conn = Connection::open(&database.0).unwrap();
    let pass = |cx: &mut TestAppContext| {
        for _ in 0..12 {
            cx.executor().advance_clock(Duration::from_millis(500));
            for _ in 0..10 {
                cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        settle(cx, |cx| is_ready(&view, cx));
    };
    pass(cx);
    let before = view.read_with(cx, |view, cx| view.hidden_agents(cx));
    assert_eq!(before, ["codex"]);
    conn.execute(
        "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, turn_no,
            source_kind, model, delta_input, delta_output, delta_total)
         VALUES ('claude', '2026-12-02T00:00:00Z', '2026-12-02', 'more', 1, 'legacy',
            'claude-opus-5-6', 9000000, 0, 9000000)",
        [],
    )
    .unwrap();
    pass(cx);
    assert!(label(window, "card-total", cx).contains("9.9m"));
    let after = view.read_with(cx, |view, cx| view.hidden_agents(cx));
    assert_eq!(after, ["codex"]);
}

/// 最小的視窗裡，選單最後一項也要看得到。
#[gpui_kit::test]
async fn the_whole_menu_can_be_reached_in_a_short_window(cx: &mut TestAppContext) {
    let database = Database::new("short-menu");
    let load = Arc::new(report::load);
    let store = || Store(Some(database.0.with_extension("json")));
    store().save(&Settings {
        agent: "codex".into(),
        ..english()
    });
    let (window, _) = open(database.0.clone(), store(), load, cx).await;
    cx.simulate_window_resize(window, size(px(900.), px(600.)));
    click(window, "more", cx);
    let last = (0usize..)
        .map_while(|ix| row(window, ("menu-item", ix), cx))
        .count()
        - 1;
    press(window, "end", cx);
    let shown = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let (menu, item) = (window.find("menu"), window.find(("menu-item", last)));
            (menu.bounds(), item.bounds())
        })
        .unwrap();
    assert!(shown.0.bottom() <= px(600.0), "{shown:?}");
    assert!(shown.1.bottom() <= shown.0.bottom(), "{shown:?}");
}

/// 區間沿用月報的內容，日期可以平移、選常用範圍，也會記得。
#[gpui_kit::test]
async fn a_range_adds_up_its_days_and_moves_as_a_whole(cx: &mut TestAppContext) {
    set_clock(|| "2026-12-02T03:00:00Z".parse().unwrap());
    let database = Database::new("range");
    let store = || Store(Some(database.0.with_extension("json")));
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), database.store(), load, cx).await;
    // 2026-12-02 是週三，本週從 11-30 開始。
    click(window, "period-range", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-11-30~2026-12-06");
    assert!(label(window, "card-total", cx).contains("800k"));
    assert!(label(window, "card-total", cx).contains("Range"));
    assert!(store().load().range && !store().load().monthly);

    click(window, "last-2w", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-11-19~2026-12-02");
    assert!(label(window, "card-total", cx).contains("900k"));
    assert_eq!(
        row(window, ("day", 2), cx).unwrap(),
        "2026-11-20 · 100k · $0.50"
    );
    press(window, "secondary-[", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-11-05~2026-11-18");
    assert!(label(window, "notice", cx).contains("2026-11-05~2026-11-18"));

    // 展開模型後可以開啟某一天，再切回來仍是同一個區間。
    click(window, "last-4w", cx);
    settle(cx, |cx| is_ready(&view, cx));
    click_row(window, ("day", 0), cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-12-02");
    click(window, "period-range", cx);
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-11-05~2026-12-02");
}

/// 日期不正確時說明原因，畫面與欄位都留著。
#[gpui_kit::test]
async fn a_wrong_range_is_explained_and_can_be_corrected(cx: &mut TestAppContext) {
    set_clock(|| "2026-12-02T03:00:00Z".parse().unwrap());
    let database = Database::new("wrong-range");
    let load = Arc::new(report::load);
    let (window, view) = open(database.0.clone(), database.store(), load, cx).await;
    click(window, "period-range", cx);
    settle(cx, |cx| is_ready(&view, cx));
    let day = |text: &str| token_panel::calc::time::date(text).unwrap();
    view.update(cx, |view, cx| {
        view.set_range(day("2026-12-09"), day("2026-12-06"), cx)
    });
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-11-30~2026-12-06");
    assert!(label(window, "range-start", cx).contains("2026/12/09"));
    assert!(row(window, ("toast-box", 1), cx).unwrap().contains("366"));
    view.update(cx, |view, cx| {
        view.set_range(day("2026-12-01"), day("2026-12-06"), cx)
    });
    settle(cx, |cx| is_ready(&view, cx));
    assert_eq!(label(window, "period", cx), "2026-12-01~2026-12-06");
}
