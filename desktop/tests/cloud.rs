//! 多台電腦同步的設定畫面。只檢查還沒連線的部分；連線與同步在後端測試。

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, TestAppContext, Window, WindowBounds,
    WindowOptions, px, size, test::TestWindowExt as _,
};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use token_panel::{
    app,
    lane::Lane,
    panel::Panel,
    report,
    settings::{Settings, Store},
};
use token_usage_insights::{db, reader::Connection, sync::cloud::config};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("panel-cloud-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        db::init_db(&Connection::open(path.join("usage.db")).unwrap()).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Test<'a> {
    window: AnyWindowHandle,
    view: Entity<Panel>,
    cx: &'a mut TestAppContext,
}

impl<'a> Test<'a> {
    async fn new(folder: &Folder, cx: &'a mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let settings = Settings {
            language: Some("en".into()),
            ..Settings::default()
        };
        let store = Store(Some(folder.0.join("panel.json")));
        store.save(&settings);
        cx.update(|cx| app::init(&settings, cx));
        let lane = Rc::new(Lane::new("cloud", folder.0.join("usage.db")));
        let bounds = Bounds::new(Default::default(), size(px(1440.0), px(1200.0)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        let load = Arc::new(report::load);
        let opened = cx.update(|cx| {
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Panel::with_loader(lane, load, store, window, cx))
            })
        });
        let (window, view) = opened.await.unwrap();
        let mut test = Self { window, view, cx };
        test.until(|test| !(test.view).read_with(test.cx, |view, _| view.is_loading()));
        test.click("more");
        for key in ["down", "down", "enter"] {
            test.press(key);
        }
        // 電腦名稱帶進來就代表設定讀完了。
        test.until(|test| test.label("cloud-save").is_some());
        for _ in 0..50 {
            test.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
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

    fn update<R>(&mut self, change: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self.cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            change(window, cx)
        });
        self.cx.run_until_parked();
        result.unwrap()
    }

    fn click(&mut self, id: &'static str) {
        self.update(|window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        });
    }

    fn press(&mut self, keys: &str) {
        self.update(|window, cx| window.press(keys, cx));
    }

    fn label(&mut self, id: &'static str) -> Option<String> {
        self.update(|window, cx| {
            window.render_frame(cx);
            Some(window.try_find(id)?.label()?.to_string())
        })
    }

    /// 在輸入框裡重新輸入。
    fn fill(&mut self, id: &'static str, text: &str) {
        self.click(id);
        self.press("secondary-a");
        self.update(|window, cx| window.input(text, cx));
    }

    fn message(&mut self) -> String {
        self.label("cloud-message").unwrap_or_default()
    }

    /// 剪貼簿裡的文字；先放記號，沒有變就是沒有複製到。
    fn copied(&mut self, id: &'static str) -> String {
        let mark = gpui_kit::ClipboardItem::new_string("-".into());
        self.cx.write_to_clipboard(mark);
        self.click(id);
        self.press("secondary-a");
        self.press("secondary-c");
        let item = self.cx.read_from_clipboard();
        item.and_then(|item| item.text()).unwrap_or_default()
    }
}

#[gpui_kit::test]
async fn mistakes_are_named_before_anything_is_sent(cx: &mut TestAppContext) {
    let folder = Folder::new("wrong");
    let mut test = Test::new(&folder, cx).await;
    test.click("cloud-save");
    assert_eq!(test.message(), "Endpoint: Please fill this in");
    let secret = "not-a-real-secret";
    for (id, text, expected) in [
        ("cloud-endpoint", "http://s3.example.com", "Bucket: Please"),
        ("cloud-bucket", "token-usage", "Endpoint: Use https://"),
        (
            "cloud-endpoint",
            "https://token-usage.s3.example.com",
            "Endpoint: Leave the bucket",
        ),
        (
            "cloud-endpoint",
            "https://s3.example.com",
            "Access key ID: Please",
        ),
        ("cloud-access", "AKEXAMPLE", "Secret access key: Please"),
        ("cloud-secret", secret, "Sync key: Please"),
        ("cloud-key", "hello", "Sync key: This is not a sync key"),
        ("cloud-prefix", "a//b", "Folder prefix: Use only"),
    ] {
        test.fill(id, text);
        assert_eq!(test.message(), "", "改了內容就收起舊的說明");
        test.click("cloud-save");
        assert!(
            test.message().starts_with(expected),
            "{id}: {}",
            test.message()
        );
    }
    // 沒有通過檢查就不會存下任何東西。
    assert!(config::load(&folder.0).unwrap().is_none());
    // 秘密金鑰不能從畫面複製，也不會出現在給螢幕報讀的內容。
    assert_eq!(test.copied("cloud-secret"), "-");
    assert_eq!(test.copied("cloud-access"), "AKEXAMPLE");
    let value = test.update(|window, _| {
        let field = window.try_find("cloud-secret");
        field.and_then(|field| field.value().map(str::to_string))
    });
    assert!(value.is_none_or(|value| !value.contains(secret)));
}

#[gpui_kit::test]
async fn a_new_sync_key_is_shown_once_and_can_be_hidden(cx: &mut TestAppContext) {
    let folder = Folder::new("key");
    let mut test = Test::new(&folder, cx).await;
    assert_eq!(test.label("cloud-key-show"), None);
    test.click("cloud-key-new");
    let code = test.copied("cloud-key");
    assert!(code.starts_with("TUI1-") && code.len() == 70, "{code}");
    assert_eq!(test.label("cloud-key-show").unwrap(), "Hide sync key");
    test.click("cloud-key-show");
    assert_eq!(test.copied("cloud-key"), "-", "隱藏後不能複製");
    test.click("cloud-key-show");
    assert_eq!(test.copied("cloud-key"), code);
    // 沒有設定過的電腦，沒有可以中斷或暫停的連線。
    for id in ["cloud-leave", "cloud-pause", "cloud-sync", "cloud-force"] {
        assert_eq!(test.label(id), None, "{id}");
    }
    test.press("escape");
    assert_eq!(test.label("cloud-save"), None);
}

/// 連不上時說明是哪一步，而且不會存下設定。
#[gpui_kit::test]
async fn a_failed_connection_saves_nothing(cx: &mut TestAppContext) {
    let folder = Folder::new("offline");
    let mut test = Test::new(&folder, cx).await;
    // 連接埠 9 沒有人在聽。
    for (id, text) in [
        ("cloud-endpoint", "http://127.0.0.1:9"),
        ("cloud-bucket", "token-usage"),
        ("cloud-access", "AKEXAMPLE"),
        ("cloud-secret", "not-a-real-secret"),
    ] {
        test.fill(id, text);
    }
    test.click("cloud-key-new");
    test.click("cloud-save");
    test.until(|test| !test.view.read_with(test.cx, |view, _| view.is_writing()));
    let text = test.message();
    assert!(
        text.starts_with("Listing files failed: cannot reach the server"),
        "{text}"
    );
    assert!(config::load(&folder.0).unwrap().is_none());
    // 失敗之後，填過的內容還在。
    assert_eq!(test.copied("cloud-bucket"), "token-usage");
}
