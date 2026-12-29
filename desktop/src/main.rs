use futures::StreamExt as _;
use gpui_kit::{
    App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use std::{cell::RefCell, rc::Rc};
use token_panel::{
    app, assets::Assets, chart, i18n, lane::Lane, link::Link, panel::Panel, settings::Store,
};
use token_usage_insights::{db, prices};

fn main() {
    // `token-panel '<網址>'` 開啟指定的報表；系統也可能在啟動後才交來網址。
    let asked = std::env::args().skip(1).find_map(|text| Link::parse(&text));
    let (links, mut incoming) = futures::channel::mpsc::unbounded();
    let app = gpui_kit::application().with_assets(Assets);
    app.on_open_urls(move |urls| {
        for link in urls.iter().filter_map(|url| Link::parse(url)) {
            let _ = links.unbounded_send(link);
        }
    });
    app.run(move |cx: &mut App| {
        let database = db::database_path();
        let store = Store(Some(database.with_file_name("panel.json")));
        app::init(&store.load(), cx);
        chart::warm_up(cx);
        // 使用看板每天下載的價格，兩邊的費用才會一致。
        prices::feed::load_saved();
        let lane = Rc::new(Lane::new("reports", database));
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(i18n::t(i18n::k::BRAND_TITLE, cx).into()),
                // 內容延伸到最上面，標題列才會和側欄、頁首同色。
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: Some(point(px(10.0), px(8.0))),
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1440.0), px(928.0)),
                cx,
            ))),
            window_min_size: Some(size(px(900.0), px(600.0))),
            ..Default::default()
        };
        let made = Rc::new(RefCell::new(None));
        let slot = made.clone();
        let window = gpui_kit::open_window(options, cx, move |window, cx| {
            let panel = cx.new(|cx| {
                let mut panel = Panel::new(lane, store, window, cx).with_title_bar();
                if let Some(link) = &asked {
                    panel.open_link(link, cx);
                }
                panel
            });
            *slot.borrow_mut() = Some(panel.downgrade());
            panel
        });
        cx.spawn(async move |cx| match window.await {
            Ok(_) => {
                cx.update(|cx| cx.activate(true));
                let Some(panel) = made.borrow_mut().take() else {
                    return;
                };
                while let Some(link) = incoming.next().await {
                    let opened = panel.update(cx, |panel, cx| panel.open_link(&link, cx));
                    if opened.is_err() {
                        return;
                    }
                    cx.update(|cx| cx.activate(true));
                }
            }
            Err(error) => {
                eprintln!("無法開啟視窗: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        // 還沒有選單列圖示，關閉視窗就結束。
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}
