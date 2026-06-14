//! ファイル保存のプラットフォーム差分。
//!
//! - native: 実行ディレクトリ (cargo run / バイナリを起動した場所) へ書き出す。
//!   保存ダイアログは使わず、依存を増やさない。
//! - web: web-sys でブラウザのダウンロードをトリガする。
//!
//! ロードはどちらも egui のドラッグ&ドロップ (app 側) で受けるため、ここには無い。

/// テキストファイルを保存する。成功時は保存先の説明を返す。
#[cfg(not(target_arch = "wasm32"))]
pub fn save(name: &str, contents: &str) -> Result<String, String> {
    save_bytes(name, contents.as_bytes())
}

/// バイナリファイルを保存する。
#[cfg(not(target_arch = "wasm32"))]
pub fn save_bytes(name: &str, bytes: &[u8]) -> Result<String, String> {
    std::fs::write(name, bytes).map_err(|e| e.to_string())?;
    let where_ = std::env::current_dir()
        .map(|d| d.join(name).display().to_string())
        .unwrap_or_else(|_| name.to_string());
    Ok(where_)
}

#[cfg(target_arch = "wasm32")]
pub fn save(name: &str, contents: &str) -> Result<String, String> {
    let array = js_sys::Array::new();
    array.push(&wasm_bindgen::JsValue::from_str(contents));
    let blob = web_sys::Blob::new_with_str_sequence(&array).map_err(|_| "blob 作成失敗")?;
    trigger_download(name, &blob)
}

#[cfg(target_arch = "wasm32")]
pub fn save_bytes(name: &str, bytes: &[u8]) -> Result<String, String> {
    let u8arr = js_sys::Uint8Array::from(bytes);
    let array = js_sys::Array::new();
    array.push(&u8arr.into());
    let blob = web_sys::Blob::new_with_u8_array_sequence(&array).map_err(|_| "blob 作成失敗")?;
    trigger_download(name, &blob)
}

/// Blob をダウンロードさせる (<a download> をクリック)。
#[cfg(target_arch = "wasm32")]
fn trigger_download(name: &str, blob: &web_sys::Blob) -> Result<String, String> {
    use wasm_bindgen::JsCast;

    let url = web_sys::Url::create_object_url_with_blob(blob).map_err(|_| "URL 作成失敗")?;
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("document が無い")?;
    let anchor = document
        .create_element("a")
        .map_err(|_| "anchor 作成失敗")?
        .dyn_into::<web_sys::HtmlAnchorElement>()
        .map_err(|_| "anchor キャスト失敗")?;
    anchor.set_href(&url);
    anchor.set_download(name);
    anchor.click();
    web_sys::Url::revoke_object_url(&url).ok();
    Ok(format!("downloaded {name}"))
}
