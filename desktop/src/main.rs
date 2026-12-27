use gpui_kit::{
    App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use std::rc::Rc;
use token_panel::{app, assets::Assets, chart, i18n, lane::Lane, panel::Panel, settings::Store};
use token_usage_insights::{db, prices};

fn main() {
    gpui_kit::application()
        .with_assets(Assets)
        .run(|cx: &mut App| {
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
            let window = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Panel::new(lane, store, window, cx).with_title_bar())
            });
            cx.spawn(async move |cx| match window.await {
                Ok(_) => cx.update(|cx| cx.activate(true)),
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
