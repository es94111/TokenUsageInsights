use gpui_kit::{
    App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use std::rc::Rc;
use token_panel::{app, i18n, lane::Lane, monthly::Monthly};
use token_usage_insights::{db, prices};

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            app::init(cx.window_appearance().into(), None, cx);
            // 使用看板每天下載的價格，兩邊的費用才會一致。
            prices::feed::load_saved();
            let lane = Rc::new(Lane::new("reports", db::database_path()));
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(i18n::t(i18n::k::BRAND_TITLE, cx).into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(900.)),
                    cx,
                ))),
                ..Default::default()
            };
            let window = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Monthly::new(lane, window, cx))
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
