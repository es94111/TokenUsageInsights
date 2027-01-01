//! 用真的後端與暫存資料庫操作日報。時鐘固定在 2026-12-02 03:00 UTC。

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, Entity, MouseMoveEvent,
    PlatformInput, ScrollDelta, ScrollEvent, TestAppContext, Window, WindowBounds, WindowOptions,
    point, px, size, test::TestWindowExt as _,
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
        Self::sized(database, (2000.0, 3600.0), change, cx).await
    }

    async fn sized(
        database: &Database,
        (width, height): (f32, f32),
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
                size(px(width), px(height)),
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

    fn chat_ready(&mut self) {
        self.until(|test| {
            let busy = test
                .view
                .read_with(test.cx, |view, _| view.is_chat_loading());
            !busy
        });
    }

    /// 等匯入、撤銷或匯出做完。
    fn written(&mut self) {
        self.until(|test| !test.view.read_with(test.cx, |view, _| view.is_writing()));
        self.ready();
    }

    /// 開啟「更多」選單的第幾項。
    fn menu(&mut self, ix: usize) {
        self.click("more");
        for _ in 0..=ix {
            self.press("down");
        }
        self.press("enter");
    }

    /// 停止輸入後才會開始搜尋。
    fn search_ready(&mut self) {
        self.cx.executor().advance_clock(Duration::from_millis(300));
        self.until(|test| !test.view.read_with(test.cx, |view, _| view.is_searching()));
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

    /// 每一列的名稱；後面還有時間、Token 與費用。
    fn sessions(&mut self) -> Vec<String> {
        let name = |ix| {
            let row = self.label(("session-row", ix))?;
            Some(row.split(" · ").next().unwrap().to_string())
        };
        (0usize..).map_while(name).collect()
    }

    fn update<R>(&mut self, change: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx
            .update_window(self.window, |_, window, cx| change(window, cx))
            .unwrap()
    }

    fn period(&mut self) -> String {
        self.label("period").unwrap()
    }

    fn height(&mut self, id: impl Into<gpui_kit::ElementId>) -> f32 {
        let id = id.into();
        self.update(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            f32::from(window.find(id).bounds().size.height)
        })
    }

    fn top(&mut self, id: impl Into<gpui_kit::ElementId>) -> f32 {
        let id = id.into();
        self.update(|window, cx| {
            window.render_frame(cx);
            f32::from(window.find(id).bounds().origin.y)
        })
    }

    fn insert(&self, database: &Database, at: &str, id: &str, cwd: &str) {
        let conn = Connection::open(&database.0).unwrap();
        conn.execute(
            "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, session_name,
                turn_no, source_kind, model, cwd, delta_input, delta_output, delta_total)
             VALUES ('codex', ?1, substr(?1, 1, 10), ?2, ?2, 1, 'legacy', 'gpt-5.5', ?3, 1000, 0, 1000)",
            (at, id, cwd),
        )
        .unwrap();
    }
}

fn move_mouse(x: f32, y: f32, window: &mut Window, cx: &mut App) {
    let event = MouseMoveEvent {
        position: point(px(x), px(y)),
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseMove(event), cx);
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
    assert_eq!(test.label("session-count").unwrap(), "1 Session");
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

#[gpui_kit::test]
async fn shortcuts_survive_the_button_that_was_pressed(cx: &mut TestAppContext) {
    let database = Database::new("focus");
    let mut test = Test::new(&database, |_| {}, cx).await;
    // 點分佈表的一列後只剩一個工具，那張表就不見了。
    test.click(("share", 0usize));
    assert!(test.label(("share", 0usize)).is_none());
    test.press("secondary-[");
    assert_eq!(test.period(), "2026-12-01");
}

#[gpui_kit::test]
async fn the_mouse_may_move_before_new_data_is_drawn(cx: &mut TestAppContext) {
    let database = Database::new("race");
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.press("secondary-[");
    let area = test.update(|window, cx| {
        window.render_frame(cx);
        window.find("kline").bounds()
    });
    let (x, y) = (
        f32::from(area.right()) - 40.0,
        f32::from(area.top()) + 200.0,
    );
    // 24 根變成 6 根，還沒重畫時滑鼠仍在最右邊。
    test.update(|window, cx| {
        window.click(("interval", 240usize), cx);
        move_mouse(x, y, window, cx);
        window.render_frame(cx);
    });
}

#[gpui_kit::test]
async fn the_page_scrolls_with_the_keyboard_and_follows_the_focus(cx: &mut TestAppContext) {
    let database = Database::new("keys");
    let mut test = Test::sized(&database, (1440.0, 800.0), |_| {}, cx).await;
    let start = test.top("card-total");
    for (key, back) in [
        ("pagedown", "pageup"),
        ("space", "shift-space"),
        ("end", "home"),
    ] {
        test.press(key);
        assert!(test.top("card-total") < start - 500.0, "{key}");
        test.press(back);
        assert_eq!(test.top("card-total"), start, "{back}");
    }
    // 一直按 Tab，焦點不可以跑到畫面外。
    let mut reached = 0;
    for _ in 0..70 {
        test.press("tab");
        // 捲動在畫完這一格之後才執行，所以分兩次更新。
        test.update(|window, cx| window.render_frame(cx));
        test.cx.run_until_parked();
        let at = test.update(|window, cx| {
            window.render_frame(cx);
            let ids: [gpui_kit::ElementId; 5] = [
                "chart-mode".into(),
                ("interval", 60usize).into(),
                ("model-toggle", 0usize).into(),
                "folder".into(),
                ("session-name", 2usize).into(),
            ];
            let found = ids.into_iter().filter_map(|id| window.try_find(id));
            let focused = found.filter(|found| found.focused() == Some(true));
            focused.map(|found| found.bounds()).next()
        });
        if let Some(at) = at {
            reached += 1;
            let (top, end) = (f32::from(at.top()), f32::from(at.bottom()));
            assert!(top > 90.0 && end < 800.0, "{at:?}");
        }
    }
    assert_eq!(reached, 5);
}

#[gpui_kit::test]
async fn sideways_scrolling_leaves_the_page_alone(cx: &mut TestAppContext) {
    let database = Database::new("sideways");
    let mut test = Test::sized(&database, (1440.0, 800.0), |_| {}, cx).await;
    let before = test.top("card-total");
    test.update(|window, cx| {
        let event = ScrollEvent {
            position: point(px(900.0), px(150.0)),
            delta: ScrollDelta::Pixels(point(px(-300.0), px(0.0))),
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::Scroll(event), cx);
    });
    assert_eq!(test.top("card-total"), before);
}

#[gpui_kit::test]
async fn popups_close_from_the_keyboard(cx: &mut TestAppContext) {
    let database = Database::new("popups");
    let mut test = Test::new(&database, |_| {}, cx).await;
    for id in ["folder", "date-select", "more"] {
        for key in ["tab", "shift-tab", "escape"] {
            test.click(id);
            test.press(key);
            // 清單還開著時，底下的遮罩會擋住快捷鍵以外的操作。
            let open = test.update(|window, cx| {
                window.render_frame(cx);
                window.try_find("popup-shade").is_some()
            });
            assert!(!open, "{id} {key}");
        }
    }
}

#[gpui_kit::test]
async fn the_month_that_was_open_is_remembered(cx: &mut TestAppContext) {
    let database = Database::new("month");
    let mut test = Test::new(&database, |settings| settings.monthly = true, cx).await;
    test.insert(&database, "2026-10-05T05:00:00Z", "autumn", "/work/a");
    test.press("secondary-[");
    test.press("secondary-[");
    assert_eq!(test.period(), "2026-10");
    test.click(("day", 0usize));
    assert_eq!(test.period(), "2026-10-05");
    test.click("period-monthly");
    assert_eq!(test.period(), "2026-10");
}

#[gpui_kit::test]
async fn a_long_paste_keeps_the_first_part(cx: &mut TestAppContext) {
    let database = Database::new("paste");
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.click("session-search");
    test.update(|window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("字".repeat(300)));
        window.press("secondary-v", cx);
    });
    assert_eq!(test.label("session-count").unwrap(), "Searching…");
}

#[gpui_kit::test]
async fn opened_sessions_stay_where_they_were_after_a_refresh(cx: &mut TestAppContext) {
    let database = Database::new("drill");
    let mut test = Test::new(&database, |_| {}, cx).await;
    for ix in 0..40 {
        let at = format!("2026-12-02T00:{ix:02}:00Z");
        test.insert(&database, &at, &format!("many{ix:02}"), "/work/many");
    }
    test.press("secondary-r");
    // 用量第二大的是 gpt-5.5，有 42 個會話。
    test.click(("model-toggle", 1usize));
    test.until(|test| test.label(("session", 3usize)).is_some());
    let first = |test: &mut Test| {
        test.update(|window, cx| {
            window.render_frame(cx);
            let seen = |ix: &usize| {
                let row = window.try_find(("session", *ix));
                row.is_some_and(|row| row.visible())
            };
            (0usize..60).find(seen)
        })
    };
    let start = first(&mut test);
    test.update(|window, cx| {
        let position = window.find(("session", 3usize)).bounds().center();
        let event = ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-600.0))),
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::Scroll(event), cx);
    });
    let moved = first(&mut test);
    assert!(moved > start);
    test.press("secondary-r");
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(5));
        test.cx.run_until_parked();
    }
    assert_eq!(first(&mut test), moved);
}

#[gpui_kit::test]
async fn a_narrow_window_puts_the_sidebar_over_the_page(cx: &mut TestAppContext) {
    let database = Database::new("narrow");
    let mut test = Test::sized(&database, (960.0, 900.0), |_| {}, cx).await;
    assert!(test.label("agent-all").is_none());
    let left = |test: &mut Test| {
        test.update(|window, cx| {
            window.render_frame(cx);
            f32::from(window.find("card-total").bounds().origin.x)
        })
    };
    assert_eq!(left(&mut test), 20.0);
    test.click("sidebar-toggle");
    test.cx.executor().advance_clock(Duration::from_millis(400));
    assert!(test.label("agent-all").is_some());
    // 內容留在原位，側欄蓋在上面。
    assert_eq!(left(&mut test), 20.0);
    test.press("escape");
    test.cx.executor().advance_clock(Duration::from_millis(400));
    assert!(test.label("agent-all").is_none());
    // 寬視窗的設定不受影響。
    assert_ne!(database.store().load().collapsed, Some(true));
}

#[gpui_kit::test]
async fn a_failed_agent_is_not_remembered(cx: &mut TestAppContext) {
    let database = Database::new("agent");
    let mut test = Test::new(&database, |_| {}, cx).await;
    let conn = Connection::open(&database.0).unwrap();
    conn.execute_batch("ALTER TABLE usage_entries RENAME TO gone")
        .unwrap();
    test.click((gpui_kit::ElementId::from("agent"), "claude"));
    assert_eq!(database.store().load().agent, "all");
    conn.execute_batch("ALTER TABLE gone RENAME TO usage_entries")
        .unwrap();
    test.click((gpui_kit::ElementId::from("agent"), "claude"));
    assert_eq!(database.store().load().agent, "claude");
}

#[gpui_kit::test]
async fn a_computer_that_disappeared_falls_back_to_all(cx: &mut TestAppContext) {
    let database = Database::new("device");
    let conn = Connection::open(&database.0).unwrap();
    let id = "0190a0a0-0000-7000-8000-000000000001";
    conn.execute_batch(&format!(
        "INSERT INTO sync_devices VALUES ('{id}', 'Office', 'macos', '1.0', '2026-12-01T00:00:00Z');
         INSERT INTO remote_usage_entries (device_id, month, assistant_type, timestamp, date,
            session_id, session_name, turn_no, source_kind, model, delta_input, delta_output,
            delta_total)
         VALUES ('{id}', '2026-12', 'codex', '2026-12-02T02:30:00Z', '2026-12-02', 'far', 'far',
            1, 'legacy', 'gpt-5.5', 70000, 0, 70000)"
    ))
    .unwrap();
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.click("device");
    test.click(("choice", 2usize));
    assert!(test.label("card-total").unwrap().contains("70k"));
    conn.execute_batch("DELETE FROM sync_devices; DELETE FROM remote_usage_entries;")
        .unwrap();
    test.press("secondary-r");
    assert!(test.label("card-total").unwrap().contains("840k"));
}

/// 換回全部電腦之前會先重畫一次，那時的列要屬於新的一天。
#[gpui_kit::test]
async fn a_removed_computer_and_a_shorter_day_can_be_drawn(cx: &mut TestAppContext) {
    let database = Database::new("shorter");
    let conn = Connection::open(&database.0).unwrap();
    conn.execute_batch(
        "INSERT INTO sync_devices VALUES ('far', 'Office', 'macos', '1.0', '2026-12-01T00:00:00Z');
         INSERT INTO remote_usage_entries (device_id, month, assistant_type, timestamp, date,
            session_id, turn_no, source_kind, model, delta_input, delta_output, delta_total)
         VALUES ('far', '2026-12', 'codex', '2026-12-02T02:30:00Z', '2026-12-02', 'far', 1,
            'legacy', 'gpt-5.5', 70000, 0, 70000);",
    )
    .unwrap();
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.click("device");
    test.click(("choice", 1usize));
    assert_eq!(test.sessions().len(), 4);
    conn.execute_batch("DELETE FROM sync_devices; DELETE FROM remote_usage_entries;")
        .unwrap();
    test.cx
        .update_window(test.window, |_, window, cx| {
            window.render_frame(cx);
            window.press("secondary-[", cx);
        })
        .unwrap();
    // 和真的視窗一樣，讀取期間也一直重畫。
    test.until(|test| {
        test.label("period");
        test.view.read_with(test.cx, |view, _| !view.is_loading())
    });
    assert_eq!(test.sessions(), ["old"]);
}

/// 滑鼠停在會上移的元件下緣時，畫面要停得下來。
#[gpui_kit::test]
async fn resting_on_a_lower_edge_does_not_shake(cx: &mut TestAppContext) {
    let database = Database::new("edge");
    let mut test = Test::new(&database, |_| {}, cx).await;
    for id in [
        "card-input".into(),
        "older".into(),
        ("session-row", 0usize).into(),
    ] {
        let id: gpui_kit::ElementId = id;
        let area = |test: &mut Test| {
            test.cx
                .update_window(test.window, |_, window, cx| {
                    window.render_frame(cx);
                    window.find(id.clone()).bounds()
                })
                .unwrap()
        };
        let at = area(&mut test);
        let position = point(at.center().x, at.bottom() - px(0.4));
        let event = MouseMoveEvent {
            position,
            ..Default::default()
        };
        test.cx
            .update_window(test.window, |_, window, cx| {
                window.dispatch_event(PlatformInput::MouseMove(event), cx);
            })
            .unwrap();
        for _ in 0..40 {
            test.cx.executor().advance_clock(Duration::from_millis(16));
            assert_eq!(area(&mut test).origin.y, at.origin.y, "{id:?}");
        }
    }
}

/// 記錄檔的日期可能無法辨識。
#[gpui_kit::test]
async fn an_unreadable_date_is_never_opened_first(cx: &mut TestAppContext) {
    let database = Database::new("unreadable");
    let conn = Connection::open(&database.0).unwrap();
    for date in ["unknown", "2026-13-45"] {
        conn.execute(
            "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, turn_no,
                source_kind, model, delta_input, delta_output, delta_total)
             VALUES ('codex', '', ?1, ?1, 1, 'legacy', 'gpt-5.5', 1000, 0, 1000)",
            [date],
        )
        .unwrap();
    }
    let mut test = Test::new(&database, |_| {}, cx).await;
    assert_eq!(test.label("period").unwrap(), "2026-12-02");
    test.click("period-monthly");
    assert_eq!(test.label("period").unwrap(), "2026-12");
    test.click("period-yearly");
    assert_eq!(test.label("period").unwrap(), "2026");
}

impl Test<'_> {
    /// 另一個連線寫入一筆用量，和看板在背景同步時相同。
    fn arrive(&mut self, database: &Database, at: &str, id: &str, tokens: i64) {
        let conn = Connection::open(&database.0).unwrap();
        conn.execute(
            "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id,
                session_name, turn_no, source_kind, model, cwd, delta_input, delta_output,
                delta_total)
             VALUES ('codex', ?1, substr(?1, 1, 10), ?2, ?2, 9, 'legacy', 'gpt-5.5', '/work/a',
                ?3, 0, ?3)",
            (at, id, tokens),
        )
        .unwrap();
    }

    /// 時鐘往前走，等背景的檢查與讀取都結束。
    fn pass(&mut self, seconds: u64) {
        for _ in 0..seconds * 2 {
            self.cx.executor().advance_clock(Duration::from_millis(500));
            for _ in 0..10 {
                self.cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        self.ready();
    }

    fn total(&mut self) -> String {
        self.label("card-total").unwrap()
    }

    fn toasts(&mut self) -> usize {
        let shown = |ix: &usize| self.label(("toast-box", *ix)).is_some();
        (1usize..20).filter(shown).count()
    }
}

#[gpui_kit::test]
async fn new_usage_appears_without_a_reload(cx: &mut TestAppContext) {
    let database = Database::new("follow");
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.pass(3);
    assert!(test.total().contains("840k"));
    test.arrive(&database, "2026-12-02T02:50:00Z", "fresh", 60_000);
    test.pass(5);
    assert!(test.total().contains("900k"), "{}", test.total());
    assert!(test.sessions().contains(&"fresh".to_string()));
    assert_eq!(test.toasts(), 0);

    // 清單開著時不換掉底下的內容，關閉後才補上。
    test.click("folder");
    test.arrive(&database, "2026-12-02T02:55:00Z", "later", 100_000);
    test.pass(5);
    assert!(test.total().contains("900k"));
    test.press("escape");
    test.pass(5);
    assert!(test.total().contains("1m"), "{}", test.total());
}

#[gpui_kit::test]
async fn the_latest_day_follows_new_usage_but_an_older_day_stays(cx: &mut TestAppContext) {
    let database = Database::new("next-day");
    let mut test = Test::new(&database, |_| {}, cx).await;
    test.pass(3);
    test.arrive(&database, "2026-12-03T00:10:00Z", "new-day", 5_000);
    test.pass(5);
    assert_eq!(test.label("period").unwrap(), "2026-12-03");
    test.press("secondary-[");
    test.arrive(&database, "2026-12-04T00:10:00Z", "newer-day", 5_000);
    test.pass(5);
    assert_eq!(test.label("period").unwrap(), "2026-12-02");
}

#[gpui_kit::test]
async fn a_link_opens_its_report_and_can_be_copied(cx: &mut TestAppContext) {
    let database = Database::new("link");
    let mut test = Test::new(&database, |_| {}, cx).await;
    let open = |test: &mut Test, text: &str| {
        let item = ClipboardItem::new_string(text.to_string());
        test.cx.write_to_clipboard(item);
        test.press("secondary-shift-o");
    };
    open(
        &mut test,
        "http://localhost:3003/?agent=codex&tab=daily&date=2026-12-02&dir=b&chart=trend",
    );
    assert_eq!(test.label("period").unwrap(), "2026-12-02");
    assert_eq!(test.sessions(), ["free"]);
    let saved = database.store().load();
    assert!(saved.agent == "codex" && saved.trend);
    test.press("secondary-shift-c");
    let copied = test.cx.read_from_clipboard().unwrap().text().unwrap();
    for part in [
        "agent=codex",
        "date=2026-12-02",
        "dir=%2Fwork%2Fb",
        "chart=trend",
    ] {
        assert!(copied.contains(part), "{copied}");
    }

    open(&mut test, "?tab=yearly&date=2026&agent=all");
    assert_eq!(test.label("period").unwrap(), "2026");
    // 複製的網址可以回到同一份報表。
    open(&mut test, &copied);
    assert_eq!(test.sessions(), ["free"]);
    // 其他文字不會改變畫面。
    open(&mut test, "https://example.com/?tab=yearly");
    assert_eq!(test.label("period").unwrap(), "2026-12-02");
}

/// 面板送來的更新要等得到：檢查在另一條執行緒上跑。
fn follow(test: &mut Test, mut done: impl FnMut(&mut Test) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(test) {
        assert!(Instant::now() < deadline, "沒有自動更新");
        let clock = test.cx.executor();
        clock.advance_clock(Duration::from_millis(2100));
        test.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
        test.ready();
    }
}

/// 沒寫目錄的網址代表全部；複製當下的報表，之後怎麼篩選都回得來。
#[gpui_kit::test]
async fn a_copied_link_returns_to_the_same_report(cx: &mut TestAppContext) {
    let database = Database::new("same-link");
    let mut test = Test::new(&database, |_| {}, cx).await;
    let all = test.sessions();
    let link = test.view.read_with(test.cx, |view, _| view.link());
    assert!(link.url().contains("device=all"), "{}", link.url());

    test.click("folder");
    test.click(("choice", 1usize));
    assert_ne!(test.sessions(), all);
    test.view
        .update(test.cx, |view, cx| view.open_link(&link, cx));
    test.ready();
    assert_eq!(test.sessions(), all);

    test.click("session-search");
    test.update(|window, cx| window.input("nothing like this", cx));
    test.view
        .update(test.cx, |view, cx| view.open_link(&link, cx));
    test.ready();
    assert_eq!(test.sessions(), all);
}

/// Token 沒變、只補上模型時也要更新；資料庫換成另一份時要重新開啟。
#[gpui_kit::test]
async fn corrected_usage_and_a_rebuilt_database_are_noticed(cx: &mut TestAppContext) {
    let database = Database::new("corrected");
    let mut test = Test::new(&database, |_| {}, cx).await;
    let before = test.label("card-cost").unwrap();
    let conn = Connection::open(&database.0).unwrap();
    conn.execute("UPDATE usage_entries SET model = 'gpt-5.5'", [])
        .unwrap();
    drop(conn);
    follow(&mut test, |test| test.label("card-cost").unwrap() != before);

    let total = test.label("card-total").unwrap();
    let other = Database::new("corrected-other");
    let conn = Connection::open(&other.0).unwrap();
    conn.execute("UPDATE usage_entries SET delta_total = delta_total * 2", [])
        .unwrap();
    drop(conn);
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", database.0.display()));
    }
    std::fs::rename(&other.0, &database.0).unwrap();
    follow(&mut test, |test| test.label("card-total").unwrap() != total);
}

/// 用鍵盤選到的 Agent，在自動更新改變順序後仍是同一個。
#[gpui_kit::test]
async fn the_keyboard_stays_on_the_same_agent_when_the_order_changes(cx: &mut TestAppContext) {
    let database = Database::new("same-row");
    let mut test = Test::new(&database, |_| {}, cx).await;
    let focused = |test: &mut Test| {
        test.update(|window, cx| {
            window.render_frame(cx);
            let mut rows = (0usize..9).map_while(|ix| window.try_find(("share", ix)));
            let row = rows.find(|row| row.focused() == Some(true))?;
            Some(row.label()?.split(" for ").next()?.to_string())
        })
    };
    let order = |test: &mut Test| test.label(("share", 0usize)).unwrap();
    for _ in 0..60 {
        test.press("tab");
        if focused(&mut test).is_some() {
            break;
        }
    }
    let (name, first) = (focused(&mut test).unwrap(), order(&mut test));
    // 滑鼠移動不會讓鍵盤的焦點消失。
    test.update(|window, cx| {
        move_mouse(900.0, 500.0, window, cx);
        assert!(token_panel::ui::by_keyboard(window));
    });
    let conn = Connection::open(&database.0).unwrap();
    conn.execute(
        "UPDATE usage_entries SET delta_input = delta_input * 900, delta_total = delta_total * 900
         WHERE assistant_type = (SELECT assistant_type FROM usage_entries
            WHERE date = '2026-12-02' GROUP BY 1 ORDER BY SUM(delta_total) LIMIT 1)",
        [],
    )
    .unwrap();
    drop(conn);
    follow(&mut test, |test| order(test) != first);
    assert_eq!(focused(&mut test).unwrap(), name);
}

/// 對話內容：搜尋、篩選、展開、複製，以及 Esc 與焦點。
#[gpui_kit::test]
async fn a_conversation_opens_and_gives_the_focus_back(cx: &mut TestAppContext) {
    let database = Database::new("chat");
    let mut test = Test::new(&database, |_| {}, cx).await;
    // 這個資料庫沒有記錄檔，要說明原因，畫面仍可操作。
    test.click(("session-name", 0usize));
    test.chat_ready();
    assert!(test.label("chat-title").is_some());
    let note = test.label("chat-note").unwrap();
    assert!(!note.is_empty() && !note.contains("Restoring"), "{note}");
    // 抽屜開著時，換日期的快捷鍵不會動到底下的報表以外的東西；Esc 關閉它。
    test.press("escape");
    assert_eq!(test.label("chat-title"), None);
    test.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(("session-name", 0usize)).focused(), Some(true));
    });
    // 在抽屜外按下並放開也會關閉。
    test.click(("session-row", 1usize));
    test.chat_ready();
    assert!(test.label("chat-title").is_some());
    test.update(|window, cx| {
        let position = point(px(40.0), px(400.0));
        for down in [true, false] {
            let event = if down {
                PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                    position,
                    ..Default::default()
                })
            } else {
                PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                    position,
                    ..Default::default()
                })
            };
            window.dispatch_event(event, cx);
        }
    });
    assert_eq!(test.label("chat-title"), None);
}

/// 全域搜尋：輸入、範圍、時間、方向鍵、載入更多，以及開啟結果。
#[gpui_kit::test]
async fn searching_everything_opens_the_message_that_was_found(cx: &mut TestAppContext) {
    let database = Database::new("finder");
    let conn = Connection::open(&database.0).unwrap();
    let transcript = database.0.with_extension("jsonl");
    std::fs::write(
        &transcript,
        r#"{"type":"event_msg","payload":{"type":"user_message","message":"question"}}"#,
    )
    .unwrap();
    let conversation = talk(&database);
    for ix in 0..45 {
        // 最近七天的最後一列指向可讀的第六則提問，確實驗證跳轉位置。
        if ix == 2 {
            conn.execute(
                "INSERT INTO search_documents (session_key, assistant_type, session_id,
                    source_kind, date, timestamp, turn_no, item_index, content_kind, content)
                 VALUES (?1, 'claude', ?1, 'legacy', '2026-12-01', '2026-12-01T00:00:00Z',
                    6, 10, 'user_prompt', 'question-5')",
                [conversation],
            )
            .unwrap();
            continue;
        }
        let (kind, day) = match ix {
            0 => ("agent_reply", "2026-12-02"),
            1 => ("user_prompt", "2026-10-01"),
            _ => ("user_prompt", "2026-12-01"),
        };
        conn.execute(
            "INSERT INTO search_documents (session_key, assistant_type, session_id, source_kind,
                date, timestamp, turn_no, item_index, content_kind, content)
             VALUES (?1, 'codex', ?1, 'legacy', ?2, ?2 || 'T01:00:00Z', 1, 0, ?3, ?4)",
            (
                format!("s{ix:02}"),
                day,
                kind,
                format!("find the question {ix}"),
            ),
        )
        .unwrap();
        // 第一列只有孤立的索引摘要。其餘使用舊版的單檔路徑，仍可跳轉。
        if ix > 0 {
            conn.execute(
                "INSERT INTO search_indexed_files (session_key, assistant_type, session_id,
                 source_kind, date, last_timestamp, file_path, file_size, file_mtime)
                 VALUES (?1, 'codex', ?1, 'legacy', ?2, ?2, ?3, 1, 1)",
                (format!("s{ix:02}"), day, transcript.to_str().unwrap()),
            )
            .unwrap();
        }
    }
    let mut test = Test::sized(&database, (1440.0, 900.0), |_| {}, cx).await;
    let status = |test: &mut Test| test.label("finder-status").unwrap();
    test.press("secondary-k");
    assert!(status(&mut test).starts_with("Type keywords"));
    // 最後一個範圍不能取消。
    test.click(("finder-scope", 0usize));
    assert_eq!(status(&mut test), "Select at least one search scope");
    test.click("finder-input");
    test.update(|window, cx| window.input("question", cx));
    test.search_ready();
    assert_eq!(status(&mut test), "Found 44 matching results");
    test.click(("finder-scope", 1usize));
    test.search_ready();
    assert_eq!(status(&mut test), "Found 45 matching results");
    let first = test.label(("finder-hit", 0usize)).unwrap();
    assert!(
        first.contains("AI Reply")
            && first.contains("s00")
            && first.contains("Indexed excerpt only"),
        "{first}"
    );

    // 選「最近 7 天」，只剩十二月的。
    test.click(("finder-select", 10usize));
    test.click(("choice", 1usize));
    test.search_ready();
    assert_eq!(status(&mut test), "Found 44 matching results");

    // 往上會繞到最後一筆；載入更多後接在後面。
    test.click("finder-input");
    test.press("up");
    assert!(test.label(("finder-hit", 39usize)).is_some());
    test.press("end");
    test.update(|window, cx| {
        let event = ScrollEvent {
            position: point(px(720.0), px(600.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-9000.0))),
            ..Default::default()
        };
        window.render_frame(cx);
        window.dispatch_event(PlatformInput::Scroll(event), cx);
    });
    test.click("finder-more");
    test.search_ready();
    assert_eq!(test.label("finder-more"), None);
    test.update(|window, cx| {
        let event = ScrollEvent {
            position: point(px(720.0), px(600.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-9000.0))),
            ..Default::default()
        };
        window.render_frame(cx);
        window.dispatch_event(PlatformInput::Scroll(event), cx);
    });
    assert!(test.label(("finder-hit", 43usize)).is_some());

    // 後面的報表不受影響。
    let period = test.period();
    test.press("secondary-[");
    assert_eq!(test.period(), period);

    // 開啟結果後關閉對話，再搜尋時文字與結果都還在。
    test.click(("finder-hit", 43usize));
    test.chat_ready();
    assert_eq!(test.label("finder"), None);
    assert!(test.label("chat-title").is_some());
    let found = test.label(("chat-message", 10usize)).unwrap();
    assert!(found.contains("question-5"), "{found}");
    assert!(test.label(("chat-message", 0usize)).is_none());
    test.press("secondary-k");
    assert_eq!(test.label("chat-title"), None);
    assert_eq!(status(&mut test), "Found 44 matching results");
    // 第一次 Esc 清除文字，第二次關閉。
    test.press("escape");
    test.search_ready();
    assert!(status(&mut test).starts_with("Type keywords"));
    test.press("escape");
    assert_eq!(test.label("finder"), None);
}

/// 看板正在建索引時說明進度，建完就不再顯示。
#[gpui_kit::test]
async fn searching_says_when_the_index_is_not_finished(cx: &mut TestAppContext) {
    let database = Database::new("index");
    let conn = Connection::open(&database.0).unwrap();
    conn.execute("INSERT INTO search_index_progress VALUES (1, 84, 1213)", [])
        .unwrap();
    let mut test = Test::sized(&database, (1440.0, 900.0), |_| {}, cx).await;
    test.press("secondary-k");
    test.update(|window, cx| window.input("needle", cx));
    test.search_ready();
    assert!(test.label("finder-retry").is_some());
    conn.execute("UPDATE search_index_progress SET indexed = total", [])
        .unwrap();
    test.click("finder-retry");
    test.search_ready();
    assert_eq!(test.label("finder-retry"), None);
}

/// 費用標準：搜尋、展開改價紀錄，以及 Esc 與焦點。
#[gpui_kit::test]
async fn the_price_list_can_be_searched_and_opened(cx: &mut TestAppContext) {
    let database = Database::new("prices");
    let mut test = Test::sized(&database, (1440.0, 900.0), |_| {}, cx).await;
    test.click("more");
    for key in ["end", "up", "up", "enter"] {
        test.press(key);
    }
    assert_eq!(
        test.label("sheet-title").as_deref(),
        Some("AI Model Pricing Rates")
    );
    test.until(|test| test.label(("price-row", 0usize)).is_some());
    test.update(|window, cx| window.input("OPUS 5.6", cx));
    let row = test.label(("price-row", 0usize)).unwrap();
    assert!(row.starts_with("claude-opus-5-6"), "{row}");
    let before = test.height(("price-row", 0usize));
    test.click(("price-more", 0usize));
    assert!(test.height(("price-row", 0usize)) > before + 30.0);
    // 後面的報表不受影響。
    let period = test.period();
    test.press("secondary-[");
    assert_eq!(test.period(), period);
    // 第一次 Esc 清除搜尋，第二次關閉。
    test.click("prices-search");
    test.press("escape");
    assert!(test.label(("price-row", 5usize)).is_some());
    test.press("escape");
    assert_eq!(test.label("sheet-title"), None);
}

/// 匯出的檔案可以匯入，撤銷後只刪掉那一次新增的。
#[gpui_kit::test]
async fn exported_usage_can_be_imported_and_undone(cx: &mut TestAppContext) {
    let database = Database::new("import");
    let folder = std::env::temp_dir().join(format!("token-panel-import-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("usage.json");
    let setup = |settings: &mut Settings| settings.agent = "codex".into();
    let mut test = Test::sized(&database, (1440.0, 900.0), setup, cx).await;
    let count = |database: &Database| -> (i64, i64) {
        let conn = Connection::open(&database.0).unwrap();
        let query = "SELECT count(*), count(import_batch_id) FROM usage_entries";
        conn.query_row(query, [], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
    };
    let before = count(&database);

    // 按了取消就什麼都不做。
    test.menu(2);
    test.until(|test| test.cx.did_prompt_for_new_path());
    test.cx.simulate_new_path_selection(|_| None);
    test.written();
    assert!(!file.exists());
    test.menu(2);
    test.until(|test| test.cx.did_prompt_for_new_path());
    let chosen = file.clone();
    test.cx.simulate_new_path_selection(move |_| Some(chosen));
    test.written();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "留下暫存檔");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut whole: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (&whole["assistant"], &whole["date"]),
        (&"codex".into(), &"2026-12-02".into())
    );
    let records = whole["records"].as_array().unwrap().len();
    assert_eq!(records, 3);

    // 換成別的會話，才不會全部都是重複的。
    for record in whole["records"].as_array_mut().unwrap() {
        record["session_id"] = format!("new-{}", record["session_id"].as_str().unwrap()).into();
        record["parent_session_id"] = serde_json::Value::Null;
        record["import_source_id"] = serde_json::Value::Null;
    }
    std::fs::write(&file, whole.to_string()).unwrap();
    let choose = |test: &mut Test, path: &std::path::Path| {
        test.menu(3);
        let path = path.to_path_buf();
        test.cx
            .simulate_path_prompt_response(move |_| Some(vec![path]));
        test.written();
    };
    choose(&mut test, &file);
    assert_eq!(
        test.label("sheet-title").as_deref(),
        Some("Confirm import target")
    );
    // 沒有選擇目標，或目標和來源不同時不能匯入。
    test.click("import-confirm");
    test.written();
    assert_eq!(count(&database), before);
    test.click("import-target");
    test.click(("choice", 1usize));
    assert!(
        test.label("import-check")
            .unwrap()
            .contains("cannot be imported")
    );
    test.click("import-confirm");
    test.written();
    assert_eq!(count(&database), before);
    test.click("import-target");
    test.click(("choice", 3usize));
    test.click("import-confirm");
    test.written();
    assert_eq!(test.label("sheet-title"), None);
    assert_eq!(count(&database), (before.0 + 3, 3));

    // 再匯入一次，全部都是重複的。
    choose(&mut test, &file);
    test.click("import-target");
    test.click(("choice", 3usize));
    test.click("import-confirm");
    test.written();
    assert_eq!(count(&database), (before.0 + 3, 3));

    // 第一次按只會要求確認。沒有新增資料的那一次不能撤銷。
    test.menu(4);
    test.until(|test| test.label(("import-batch", 1usize)).is_some());
    assert_eq!(test.label(("import-undo", 0usize)), None);
    test.click(("import-undo", 1usize));
    test.written();
    assert_eq!(count(&database), (before.0 + 3, 3));
    test.click(("import-undo", 1usize));
    test.written();
    assert_eq!(count(&database), before);
    test.until(|test| test.label(("import-undo", 1usize)).is_none());
    test.press("escape");
    assert_eq!(test.label("sheet-title"), None);

    // 內容有問題的檔案不會開啟確認視窗。
    std::fs::write(&file, "{ not json").unwrap();
    choose(&mut test, &file);
    assert_eq!(test.label("sheet-title"), None);
    std::fs::remove_dir_all(folder).unwrap();
}

/// 從資料來源清單進入某個 Agent 的教學，再返回。
#[gpui_kit::test]
async fn the_guide_lists_every_source_and_copies_commands(cx: &mut TestAppContext) {
    let database = Database::new("guide");
    let mut test = Test::sized(&database, (1440.0, 900.0), |_| {}, cx).await;
    test.menu(6);
    test.until(|test| test.label(("source", 9usize)).is_some());
    assert_eq!(test.label(("source-guide", 8usize)), None);
    let list = test.label("sheet-title").unwrap();
    test.click(("source-guide", 1usize));
    assert!(test.label("sheet-title").unwrap().contains("Copilot"));
    test.click(("guide-copy", 3usize));
    let copied = test.cx.read_from_clipboard().and_then(|item| item.text());
    assert!(copied.unwrap().starts_with("git clone https://github.com/"));
    test.click("guide-back");
    assert_eq!(test.label("sheet-title").unwrap(), list);
}

/// 在兩點之間按著滑鼠拖曳。
fn drag(from: (f32, f32), to: (f32, f32), window: &mut Window, cx: &mut App) {
    let spot = |(x, y): (f32, f32)| point(px(x), px(y));
    let pressed_button = Some(gpui_kit::MouseButton::Left);
    let down = gpui_kit::MouseDownEvent {
        position: spot(from),
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseDown(down), cx);
    for position in [
        point(px((from.0 + to.0) / 2.0), px((from.1 + to.1) / 2.0)),
        spot(to),
    ] {
        let moved = MouseMoveEvent {
            position,
            pressed_button,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseMove(moved), cx);
        window.render_frame(cx);
    }
    let up = gpui_kit::MouseUpEvent {
        position: spot(to),
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseUp(up), cx);
    window.render_frame(cx);
}

/// 報表上的文字可以拖曳選取並複製；拖曳不會開啟那一列，按鈕不能選。
#[gpui_kit::test]
async fn text_on_the_report_can_be_selected_and_copied(cx: &mut TestAppContext) {
    let database = Database::new("select");
    let mut test = Test::new(&database, |_| {}, cx).await;
    let copied = |test: &mut Test| {
        test.cx
            .write_to_clipboard(ClipboardItem::new_string("-".into()));
        test.press("secondary-c");
        let item = test.cx.read_from_clipboard();
        item.and_then(|item| item.text()).unwrap_or_default()
    };
    let area = |test: &mut Test, id: gpui_kit::ElementId| {
        test.update(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let bounds = window.find(id).bounds();
            let [left, top] = [bounds.left(), bounds.top()].map(f32::from);
            let [right, bottom] = [bounds.right(), bounds.bottom()].map(f32::from);
            (left, top, right, bottom)
        })
    };
    // 兩列會話表：同一列的各欄用 Tab 隔開。
    let first = area(&mut test, ("session-row", 0usize).into());
    let second = area(&mut test, ("session-row", 1usize).into());
    let names = test.sessions();
    test.update(|window, cx| {
        drag(
            (first.0 + 2.0, first.1 + 3.0),
            (second.2 - 2.0, second.3 - 3.0),
            window,
            cx,
        );
    });
    let text = copied(&mut test);
    assert!(
        text.contains(&names[0]) && text.contains(&names[1]),
        "{text}"
    );
    assert!(
        text.lines().any(|line| line.matches('\t').count() >= 4),
        "{text}"
    );
    test.chat_ready();
    assert_eq!(test.label("chat-title"), None, "拖曳不可以開啟會話");

    // 按一下會取消選取，並開啟會話。
    test.click(("session-row", 0usize));
    test.chat_ready();
    assert!(test.label("chat-title").is_some());
    test.press("escape");
    assert_eq!(copied(&mut test), "-");

    // 從可以點的列開始拖曳也能選，而且不會切換 Agent。
    let share = area(&mut test, ("share", 0usize).into());
    let next = area(&mut test, ("share", 1usize).into());
    test.update(|window, cx| {
        let (from, to) = ((share.0 + 1.0, share.1 + 2.0), (next.2 - 2.0, next.3 - 2.0));
        drag(from, to, window, cx);
    });
    test.ready();
    let text = copied(&mut test);
    assert!(
        text.contains("Codex") && text.contains("Claude Code"),
        "{text}"
    );
    assert!(
        test.label(("share", 0usize)).is_some(),
        "拖曳不可以切換 Agent"
    );

    // 側欄的日期按鈕是按鈕，不能選。
    let date = area(&mut test, "date-select".into());
    test.update(|window, cx| {
        let middle = (date.1 + date.3) / 2.0;
        drag((date.0 + 4.0, middle), (date.2 - 4.0, middle), window, cx);
    });
    assert_eq!(copied(&mut test), "-");
}

impl Test<'_> {
    fn copied(&mut self) -> String {
        let item = ClipboardItem::new_string("-".into());
        self.cx.write_to_clipboard(item);
        self.press("secondary-c");
        let item = self.cx.read_from_clipboard();
        item.and_then(|item| item.text()).unwrap_or_default()
    }

    /// 左、上、右、下。
    fn area(&mut self, id: impl Into<gpui_kit::ElementId>) -> (f32, f32, f32, f32) {
        let id = id.into();
        self.update(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let bounds = window.find(id).bounds();
            let [left, top] = [bounds.left(), bounds.top()].map(f32::from);
            let [right, bottom] = [bounds.right(), bounds.bottom()].map(f32::from);
            (left, top, right, bottom)
        })
    }

    /// 在一塊範圍裡從左上拖到右下。
    fn sweep(&mut self, (left, top, right, bottom): (f32, f32, f32, f32)) {
        self.update(|window, cx| {
            let (from, to) = ((left + 3.0, top + 3.0), (right - 3.0, bottom - 3.0));
            drag(from, to, window, cx);
        });
    }
}

/// 滑過時上移的元件不會複製兩次；只選一張卡片時不會帶到旁邊的；拖曳後鍵盤仍然有用。
#[gpui_kit::test]
async fn a_selection_is_copied_once_and_stays_in_its_card(cx: &mut TestAppContext) {
    let database = Database::new("once");
    let mut test = Test::new(&database, |_| {}, cx).await;
    let card = test.area("card-total");
    test.sweep(card);
    let text = test.copied();
    assert_eq!(text.lines().count(), 2, "{text}");
    test.update(|window, cx| move_mouse(2.0, 2.0, window, cx));
    test.pass(1);
    assert_eq!(test.copied(), text, "滑鼠移開後相同");

    let row = test.area(("share", 0usize));
    test.sweep(row);
    let text = test.copied();
    let cells: Vec<_> = text.split('\t').collect();
    assert_eq!((cells[0], cells.len()), ("Codex", 9), "{text}");
    // 沒有再碰滑鼠，直接用鍵盤換到那個 Agent。
    for _ in 0..80 {
        let focused = |window: &mut Window, _: &mut App| {
            let row = window.find(("share", 0usize));
            row.focused() == Some(true)
        };
        if test.update(focused) {
            break;
        }
        test.press("tab");
    }
    test.press("enter");
    test.ready();
    assert_eq!(test.label(("share", 0usize)), None);

    // 模型名稱是按鈕，也可以選；拖曳不會展開它。
    let model = test.area(("model-toggle", 0usize));
    test.sweep(model);
    let text = test.copied();
    assert!(!text.is_empty() && !text.contains('›'), "{text}");
    assert_eq!(test.label(("session", 2usize)), None);
}

/// 長表格只畫看得到的列，沒畫過的也要複製；背景更新沒有改變選到的文字時仍然選著。
#[gpui_kit::test]
async fn a_selection_covers_rows_that_were_not_drawn(cx: &mut TestAppContext) {
    const COUNT: usize = 150;
    let database = Database::new("rows");
    let conn = Connection::open(&database.0).unwrap();
    for ix in 0..COUNT {
        conn.execute(
            "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, session_name,
                turn_no, source_kind, model, cwd, delta_input, delta_output, delta_total)
             VALUES ('codex', ?1, '2026-12-02', 'id-' || ?2, ?2, 1, 'legacy', 'gpt-5.5', '/work/c', 900,
                100, 1000)",
            (
                format!("2026-12-02T03:{:02}:{:02}Z", ix / 60, ix % 60),
                format!("{ix:03}"),
            ),
        )
        .unwrap();
    }
    let mut test = Test::sized(&database, (1440.0, 900.0), |_| {}, cx).await;
    while test.area(("session-row", 0usize)).1 > 500.0 {
        test.press("pagedown");
    }
    // 從第一列拖到視窗下緣，停在那裡等它自己捲到底。
    let first = test.area(("session-row", 0usize));
    let (from, edge) = ((first.0 + 3.0, first.1 + 3.0), (first.2.min(1400.0), 896.0));
    let spot = |(x, y): (f32, f32)| point(px(x), px(y));
    test.update(|window, cx| {
        let down = gpui_kit::MouseDownEvent {
            position: spot(from),
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        let moved = MouseMoveEvent {
            position: spot(edge),
            pressed_button: Some(gpui_kit::MouseButton::Left),
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseMove(moved), cx);
        for _ in 0..1500 {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        let up = gpui_kit::MouseUpEvent {
            position: spot(edge),
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
    let text = test.copied();
    let missing: Vec<_> = (0..COUNT)
        .filter(|ix| text.matches(&format!("id-{ix:03}")).count() != 1)
        .collect();
    assert!(missing.is_empty(), "少了或重複 {missing:?}\n{text}");
    let shape = |line: &str| line.matches('\t').count();
    let lines: Vec<_> = text.lines().filter(|line| line.contains("id-")).collect();
    // 最後一列只選到滑鼠的位置。
    let whole = &lines[..lines.len() - 1];
    assert!(whole.iter().all(|line| shape(line) == shape(whole[0])));

    // 另一天的新用量不影響，這一天的會取消選取。
    let mut arrive = |at: &str, id: &str| {
        test.insert(&database, at, id, "/work/d");
        test.pass(6);
        test.copied()
    };
    assert_eq!(arrive("2026-12-01T06:00:00Z", "elsewhere"), text);
    assert_eq!(arrive("2026-12-02T06:00:00Z", "here"), "-");
}

/// 側欄收起來之後看不到選取，⌘C 不可以複製到它。
#[gpui_kit::test]
async fn a_hidden_sidebar_keeps_no_selection(cx: &mut TestAppContext) {
    let database = Database::new("hidden");
    let mut test = Test::sized(&database, (900.0, 1300.0), |_| {}, cx).await;
    for close in ["escape", "secondary-b"] {
        test.press("secondary-b");
        test.pass(1);
        let card = test.area("quick-tokens");
        test.sweep(card);
        assert!(test.copied().lines().count() > 1);
        test.press(close);
        test.pass(1);
        assert_eq!(test.copied(), "-", "{close}");
    }
}

/// 滾輪在展開的明細上時只捲明細；捲整頁時經過明細，仍然捲整頁。
#[gpui_kit::test]
async fn one_wheel_moves_the_list_or_the_page(cx: &mut TestAppContext) {
    let database = Database::new("wheel");
    let conn = Connection::open(&database.0).unwrap();
    for ix in 0..40 {
        conn.execute(
            "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, turn_no,
                source_kind, model, cwd, delta_input, delta_output, delta_total)
             VALUES ('codex', ?1, '2026-12-02', ?2, 1, 'legacy', 'gpt-5.5', '/work/c', 900, 100,
                1000)",
            (format!("2026-12-02T04:{ix:02}:00Z"), format!("many-{ix}")),
        )
        .unwrap();
    }
    let mut test = Test::sized(&database, (1440.0, 900.0), |_| {}, cx).await;
    let wheel = |test: &mut Test, spot: (f32, f32), by: f32| {
        test.update(|window, cx| {
            let event = gpui_kit::ScrollEvent {
                position: point(px(spot.0), px(spot.1)),
                delta: gpui_kit::ScrollDelta::Pixels(point(px(0.0), px(by))),
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::Scroll(event), cx);
            window.render_frame(cx);
        });
    };
    while test.area(("model-toggle", 1usize)).1 > 300.0 {
        wheel(&mut test, (900.0, 700.0), -60.0);
    }
    test.click(("model-toggle", 1usize));
    test.until(|test| test.label(("session", 3usize)).is_some());
    let row = test.area(("session", 3usize)).1;
    test.update(|window, cx| move_mouse(900.0, row + 20.0, window, cx));
    test.pass(1);
    let tops = |test: &mut Test| {
        let page = test.area(("model-toggle", 1usize)).1;
        (page, test.area(("session", 3usize)).1)
    };
    let (page, row) = tops(&mut test);
    let spot = (900.0, row + 20.0);
    wheel(&mut test, spot, -40.0);
    assert_eq!(tops(&mut test), (page, row - 40.0), "只捲明細");
    wheel(&mut test, spot, 40.0);
    wheel(&mut test, spot, 40.0);
    assert_eq!(
        tops(&mut test),
        (page, row),
        "捲到頂之後，同一次滾輪不會接著捲整頁"
    );
    // 停一下，或滑鼠移到明細外面，才捲整頁。
    test.pass(1);
    wheel(&mut test, spot, 30.0);
    assert_eq!(tops(&mut test), (page + 30.0, row + 30.0));
    // 還沒停下來，而且明細往下還能捲。
    wheel(&mut test, spot, -30.0);
    assert_eq!(tops(&mut test), (page, row), "仍然捲整頁");
}

/// 只能推估與沒有價格的費用，在側欄、K 線摘要與對話內容也要標明。
#[gpui_kit::test]
async fn guessed_and_missing_costs_are_marked_everywhere(cx: &mut TestAppContext) {
    let database = Database::new("marks");
    Connection::open(&database.0)
        .unwrap()
        .execute(
            "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, session_name,
                turn_no, source_kind, model, cwd, delta_input, delta_output, delta_total)
             VALUES ('copilot', '2026-12-02T02:50:00Z', '2026-12-02', 'guess', 'guess', 1,
                'legacy', 'gpt-6.2-sol', '/work/c', 900000, 1000, 901000)",
            (),
        )
        .unwrap();
    let mut test = Test::new(&database, |_| {}, cx).await;
    for id in ["quick-cost", "market-cost"] {
        let text = test.label(id).unwrap();
        assert!(text.ends_with(" partly est. +Unpriced"), "{id}: {text}");
    }
    assert_eq!(test.sessions()[0], "guess");
    test.click(("session-row", 0usize));
    test.chat_ready();
    test.click("chat-details");
    let text = test.label("chat-cost").unwrap();
    assert!(text.starts_with('$') && text.ends_with(" est."), "{text}");
}

/// 建立一段 30 則的 Claude 對話，回傳會話的編號。
fn talk(database: &Database) -> &'static str {
    const ID: &str = "aaaaaaaa-0000-4000-8000-00000000000a";
    static FOLDER: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let folder =
            std::env::temp_dir().join(format!("token-panel-claude-{}", std::process::id()));
        let project = folder.join("projects/-work-app");
        std::fs::create_dir_all(&project).unwrap();
        let mut lines = String::new();
        for ix in 0..15 {
            let at = format!("2026-12-02T02:{ix:02}:00.000Z");
            let line = |kind: &str, message: serde_json::Value| {
                let line = serde_json::json!({
                    "type": kind, "sessionId": ID, "timestamp": at, "cwd": "/work/app",
                    "version": "2.1.88", "uuid": format!("{kind}{ix}"), "message": message,
                });
                format!("{line}\n")
            };
            lines += &line(
                "user",
                serde_json::json!({"role": "user", "content": format!("question-{ix}")}),
            );
            let text = format!("answer-{ix} **bold**");
            lines += &line(
                "assistant",
                serde_json::json!({
                    "id": format!("msg_{ix}"), "role": "assistant", "model": "claude-opus-5-6",
                    "content": [{"type": "text", "text": text}],
                    "usage": {"input_tokens": 100, "output_tokens": 20},
                }),
            );
        }
        std::fs::write(project.join(format!("{ID}.jsonl")), lines).unwrap();
        // SAFETY: 這個檔案裡只有對話的測試會讀取它，而且都先經過這裡。
        unsafe { std::env::set_var("CLAUDE_DIR", &folder) };
        folder
    });
    let conn = Connection::open(&database.0).unwrap();
    let path = FOLDER.join(format!("projects/-work-app/{ID}.jsonl"));
    conn.execute(
        "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, session_name,
            transcript_path, turn_no, source_kind, model, cwd, delta_input, delta_output,
            delta_total)
         VALUES ('claude', '2026-12-02T02:55:00Z', '2026-12-02', ?1, 'talk', ?2, 1, 'legacy',
            'claude-opus-5-6', '/work/app', 100, 20, 120)",
        (ID, path.to_string_lossy()),
    )
    .unwrap();
    ID
}

/// 清單只畫看得到的訊息，選取很長一段時仍要複製到全部。
#[gpui_kit::test]
async fn a_long_selection_copies_every_message(cx: &mut TestAppContext) {
    let database = Database::new("talk");
    talk(&database);
    let mut test = Test::sized(&database, (1440.0, 700.0), |_| {}, cx).await;
    // 會話表在畫面下方，先捲下去。
    test.press("end");
    test.click(("session-row", 0usize));
    test.chat_ready();
    let copied = |test: &mut Test| {
        test.press("secondary-c");
        let item = test.cx.read_from_clipboard();
        item.and_then(|item| item.text()).unwrap_or_default()
    };
    let press = |test: &mut Test, id: usize, shift: bool| {
        test.update(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let bounds = window.find(("chat-message", id)).bounds();
            let position = bounds.origin + point(px(40.0), bounds.size.height - px(24.0));
            for down in [true, false] {
                let modifiers = gpui_kit::Modifiers {
                    shift,
                    ..Default::default()
                };
                let event = if down {
                    PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                        position,
                        modifiers,
                        click_count: 1,
                        ..Default::default()
                    })
                } else {
                    PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                        position,
                        modifiers,
                        click_count: 1,
                        ..Default::default()
                    })
                };
                window.dispatch_event(event, cx);
                window.render_frame(cx);
            }
        });
    };
    // 點第一則，跳到最後，按住 Shift 再點最後一個問題。
    press(&mut test, 0, false);
    test.press("end");
    press(&mut test, 28, true);
    let text = copied(&mut test);
    for ix in 1..14 {
        assert!(text.contains(&format!("question-{ix}\n")), "{text}");
        assert!(text.contains(&format!("answer-{ix} bold")), "{text}");
    }
    // 全選，順序和畫面相同。
    test.press("secondary-a");
    let text = copied(&mut test);
    let all: Vec<String> = (0..15)
        .map(|ix| format!("question-{ix}\nanswer-{ix} bold"))
        .collect();
    assert_eq!(text, all.join("\n"));
    // 搜尋時只選到符合的訊息。
    test.click("chat-search");
    test.update(|window, cx| window.input("question-7", cx));
    test.update(|window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    });
    test.press("tab");
    test.press("tab");
    test.press("secondary-a");
    assert_eq!(copied(&mut test), "question-7");
}

/// 剛開啟的對話還沒量過每一則的高度，拖到下緣時也要自己往下捲。
#[gpui_kit::test]
async fn dragging_to_the_edge_scrolls_a_conversation(cx: &mut TestAppContext) {
    let database = Database::new("talk-edge");
    talk(&database);
    let mut test = Test::sized(&database, (1440.0, 700.0), |_| {}, cx).await;
    test.press("end");
    test.click(("session-row", 0usize));
    test.chat_ready();
    let first = test.area(("chat-message", 0usize));
    test.update(|window, cx| {
        let from = point(px(first.0 + 40.0), px(first.3 - 24.0));
        let edge = point(px(first.0 + 60.0), px(696.0));
        let down = gpui_kit::MouseDownEvent {
            position: from,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        let moved = MouseMoveEvent {
            position: edge,
            pressed_button: Some(gpui_kit::MouseButton::Left),
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseMove(moved), cx);
        for _ in 0..600 {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        assert!(window.try_find(("chat-message", 29usize)).is_some());
        let up = gpui_kit::MouseUpEvent {
            position: edge,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
    let text = test.copied();
    assert!(
        (1..14).all(|ix| text.contains(&format!("answer-{ix} bold"))),
        "{text}"
    );
}

/// 搜尋結果的位置不對時（記錄檔後來改變），開啟內容真的符合的那一則。
#[gpui_kit::test]
async fn a_search_result_finds_its_message_after_the_log_changed(cx: &mut TestAppContext) {
    let database = Database::new("moved");
    let id = talk(&database);
    let conn = Connection::open(&database.0).unwrap();
    conn.execute(
        "INSERT INTO search_documents (session_key, assistant_type, session_id, source_kind,
            date, timestamp, turn_no, item_index, content_kind, content)
         VALUES (?1, 'claude', ?1, 'legacy', '2026-12-02', '2026-12-02T02:05:00Z', 5, 3,
            'user_prompt', 'question-5')",
        [id],
    )
    .unwrap();
    drop(conn);
    let mut test = Test::sized(&database, (1440.0, 900.0), |_| {}, cx).await;
    test.press("secondary-k");
    test.click("finder-input");
    test.update(|window, cx| window.input("question-5", cx));
    test.search_ready();
    test.press("enter");
    test.chat_ready();
    // 標示的那一則會捲到畫面上方。
    let found = test.label(("chat-message", 10usize)).unwrap();
    assert!(found.contains("question-5"), "{found}");
    assert!(
        test.label(("chat-message", 0usize)).is_none(),
        "沒有捲到那一則"
    );
}
