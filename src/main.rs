//! native / web 両対応のエントリポイント。
//!
//! コアロジックと GUI は `cmosworld` ライブラリ側にあり、ここはプラットフォーム
//! 固有の起動処理だけを担当する。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    env_logger::init();

    let native_options = eframe::NativeOptions::default();
    eframe::run_native(
        "cmosworld",
        native_options,
        Box::new(|cc| Ok(Box::new(cmosworld::CmosApp::new(cc)))),
    )
}

// ---- web ----
// web version uses `start_web`.
#[cfg(target_arch = "wasm32")]
fn main() {}

/// `wasm-bindgen --target web` で生成した JS の `init()` を呼ぶと自動実行される。
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start_web() {
    use eframe::wasm_bindgen::JsCast as _;

    eframe::WebLogger::init(log::LevelFilter::Debug).ok();

    let web_options = eframe::WebOptions::default();

    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window()
            .expect("No window")
            .document()
            .expect("No document");

        let canvas = document
            .get_element_by_id("the_canvas_id")
            .expect("Failed to find the_canvas_id")
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .expect("the_canvas_id was not a HtmlCanvasElement");

        let start_result = eframe::WebRunner::new()
            .start(
                canvas,
                web_options,
                Box::new(|cc| Ok(Box::new(cmosworld::CmosApp::new(cc)))),
            )
            .await;

        if let Err(e) = start_result {
            log::error!("Failed to start eframe: {e:?}");
        }
    });
}
