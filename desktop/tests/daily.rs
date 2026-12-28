//! 用真的後端與暫存資料庫操作日報。時鐘固定在 2026-12-02 03:00 UTC。

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions,
    px, size, test::TestWindowExt as _,
};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use token_panel::{
    app,
    calc::time::set_clock,
    lane::Lane,
    panel::Panel,
    report,
    settings::{Settings, Store},
};
use token_usage_insights::{db, reader::Connection};

struct Database(PathBuf);

impl Database {
    fn new(name: &str) -> Self {
        let file = format!("token-panel-day-{name}-{}.db", std::process::id());
        let path = std::env::temp_dir().join(file);
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).unwrap();
        db::init_db(&conn).unwrap();
        let rows = [
            // 日期與時間、會話、上層、工具、模型、目錄、Token
            (
                "2026-12-01T05:00:00Z",
                "old",
                "",
                "codex",
                "gpt-5.5",
                "/work/a",
                100_000,
            ),
            (
                "2026-12-02T00:10:00Z",
                "main",
                "",
                "codex",
                "gpt-5.5",
                "/work/a",
                200_000,
            ),
            (
                "2026-12-02T01:10:00Z",
                "child",
                "main",
                "codex",
                "gpt-5.5",
                "/work/a",
                40_000,
            ),
            (
                "2026-12-02T02:10:00Z",
                "solo",
                "",
                "claude",
                "claude-opus-5-6",
                "/work/b",
                100_000,
            ),
            (
                "2026-12-02T02:20:00Z",
                "free",
                "",
                "codex",
                "no-such-model",
                "/work/b",
                500_000,
            ),
        ];
        for (at, id, parent, agent, model, cwd, tokens) in rows {
            conn.execute(
                "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id,
                    session_name, parent_session_id, turn_no, source_kind, model, cwd,
                    delta_input, delta_output, delta_total)
                 VALUES (?1, ?2, substr(?2, 1, 10), ?3, ?3, nullif(?4, ''), 1, 'legacy', ?5, ?6,
                    ?7, 0, ?7)",
                (agent, at, id, parent, model, cwd, tokens),
            )
            .unwrap();
        }
        Self(path)
    }

    fn store(&self) -> Store {
        Store(Some(self.0.with_extension("json")))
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

struct Test<'a> {
    window: AnyWindowHandle,
    view: Entity<Panel>,
    cx: &'a mut TestAppContext,
}

impl<'a> Test<'a> {
    async fn new(
        database: &Database,
        change: fn(&mut Settings),
        cx: &'a mut TestAppContext,
    ) -> Self {
        set_clock(|| "2026-12-02T03:00:00Z".parse().unwrap());
        cx.executor().allow_parking();
        let mut settings = Settings {
            language: Some("en".into()),
            ..Settings::default()
        };
        change(&mut settings);
        database.store().save(&settings);
        cx.update(|cx| app::init(&settings, cx));
        let lane = Rc::new(Lane::new("test", database.0.clone()));
        let (store, load) = (database.store(), Arc::new(report::load));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Default::default(),
                size(px(2000.), px(3600.)),
            ))),
            ..Default::default()
        };
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, move |window, cx| {
                    cx.new(|cx| Panel::with_loader(lane, load, store, window, cx))
                })
            })
            .await
            .unwrap();
        let mut test = Self { window, view, cx };
        test.ready();
        test
    }

    fn until(&mut self, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.cx.run_until_parked();
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "等太久了");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn ready(&mut self) {
        self.until(|test| test.view.read_with(test.cx, |view, _| !view.is_loading()));
    }

    fn label(&mut self, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
        let id = id.into();
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                Some(window.try_find(id)?.label()?.to_string())
            })
            .unwrap()
    }

    fn click(&mut self, id: impl Into<gpui_kit::ElementId>) {
        let id = id.into();
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
        self.ready();
    }

    fn press(&mut self, keys: &str) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.press(keys, cx);
            })
            .unwrap();
        self.ready();
    }

    fn sessions(&mut self) -> Vec<String> {
        let name = |ix| self.label(("session-row", ix));
        (0usize..).map_while(name).collect()
    }
}

#[gpui_kit::test]
async fn the_day_adds_up_and_children_stay_under_their_parent(cx: &mut TestAppContext) {
    let database = Database::new("sums");
    let mut test = Test::new(&database, |_| {}, cx).await;
    assert_eq!(test.label("period").unwrap(), "2026-12-02");
    assert!(test.label("card-total").unwrap().contains("840k"));
    // gpt-5.5 $5 × 0.24 + Opus 5.6 $4 × 0.1；沒有官方價格的 50 萬 Token 另外標示。
    let cost = test.label("card-cost").unwrap();
    assert!(
        cost.contains("$1.60") && cost.contains("500k unpriced"),
        "{cost}"
    );
    assert_eq!(test.label("quick-sessions").unwrap(), "Total Sessions 4");
    // 時間由新到舊，子代理跟著上層。
    assert_eq!(test.sessions(), ["free", "solo", "main", "child"]);
    // 第 9 欄是總計，第一次點由大到小。
    test.click(("session-sort", 8usize));
    assert_eq!(test.sessions(), ["free", "main", "child", "solo"]);
    test.click(("session-sort", 8usize));
    assert_eq!(test.sessions(), ["solo", "main", "child", "free"]);
}

#[gpui_kit::test]
async fn a_folder_changes_every_number_and_is_dropped_on_another_day(cx: &mut TestAppContext) {
    let database = Database::new("folder");
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.click("folder");
    // 第一項是全部，接著是 /work/a。
    test.click(("choice", 1usize));
    assert_eq!(test.sessions(), ["main", "child"]);
    assert!(test.label("card-total").unwrap().contains("240k"));
    assert!(test.label("card-cost").unwrap().contains("$1.20"));
    assert_eq!(test.label("session-count").unwrap(), "2 / 4 Sessions");
    let chart = test.label("kline").unwrap();
    assert!(chart.contains("240,000"), "{chart}");

    test.press("secondary-[");
    assert_eq!(test.label("period").unwrap(), "2026-12-01");
    assert_eq!(test.sessions(), ["old"]);
    assert_eq!(test.label("session-count").unwrap(), "1 session");
}

#[gpui_kit::test]
async fn searching_keeps_only_the_matching_sessions(cx: &mut TestAppContext) {
    let database = Database::new("search");
    let mut test = Test::new(&database, |_| {}, cx).await;
    // 這些會話沒有對話檔案，所以全部算作無法搜尋，不可以假裝沒有符合。
    test.click("session-search");
    test.press("x");
    assert_eq!(test.label("session-count").unwrap(), "Searching…");
    assert_eq!(test.sessions().len(), 4);
    test.cx.executor().advance_clock(Duration::from_millis(300));
    test.until(|test| {
        !test
            .label("session-count")
            .unwrap()
            .starts_with("Searching")
    });
    let count = test.label("session-count").unwrap();
    assert!(
        count.starts_with("0 / 4 Sessions") && count.contains('4'),
        "{count}"
    );
    assert!(test.sessions().is_empty());
    test.click("search-clear");
    assert_eq!(test.sessions().len(), 4);
}

#[gpui_kit::test]
async fn the_chart_choice_is_remembered(cx: &mut TestAppContext) {
    let database = Database::new("chart");
    let mut test = Test::new(&database, |_| {}, cx).await;
    assert!(test.label("kline").is_some() && test.label("session-trend").is_none());
    test.click(("interval", 15usize));
    test.click("chart-mode");
    assert!(test.label("kline").is_none() && test.label("session-trend").is_some());
    let saved = database.store().load();
    assert!(saved.trend && saved.minutes == 15);
}

#[gpui_kit::test]
async fn the_calendar_and_the_month_report_open_a_day(cx: &mut TestAppContext) {
    let database = Database::new("dates");
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.click("date-select");
    test.press("left");
    test.press("space");
    assert_eq!(test.label("period").unwrap(), "2026-12-01");
    // 今天之後的日期不能選。
    test.click("date-select");
    test.press("down");
    test.press("space");
    assert_eq!(test.label("period").unwrap(), "2026-12-01");
    test.press("escape");

    test.click("period-monthly");
    assert_eq!(test.label("period").unwrap(), "2026-12");
    assert!(database.store().load().monthly);
    // 每日彙總由新到舊，第二列是 12 月 1 日。
    test.click(("day", 1usize));
    assert_eq!(test.label("period").unwrap(), "2026-12-01");
    assert!(!database.store().load().monthly);
}

#[gpui_kit::test]
async fn live_refresh_rereads_today_until_it_is_turned_off(cx: &mut TestAppContext) {
    let database = Database::new("live");
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.press("secondary-[");
    test.click("live");
    assert_eq!(test.label("period").unwrap(), "2026-12-02");
    assert!(database.store().load().live);
    // 開啟時不能換日期。
    test.press("secondary-[");
    assert_eq!(test.label("period").unwrap(), "2026-12-02");

    let conn = Connection::open(&database.0).unwrap();
    conn.execute(
        "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, turn_no,
            source_kind, model, delta_input, delta_output, delta_total)
         VALUES ('codex', '2026-12-02T02:50:00Z', '2026-12-02', 'late', 1, 'legacy', 'gpt-5.5',
            60000, 0, 60000)",
        [],
    )
    .unwrap();
    for _ in 0..110 {
        test.cx.executor().advance_clock(Duration::from_millis(100));
    }
    test.until(|test| {
        test.label("card-total")
            .is_some_and(|total| total.contains("900k"))
    });

    test.click("period-monthly");
    assert!(!database.store().load().live);
}
