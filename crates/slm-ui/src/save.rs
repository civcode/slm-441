//! Hands a file to the user.

/// Local date and time for file names.
fn file_name(kind: &str) -> String {
    format!("sound-{kind}-{}.csv", jiff::Zoned::now().strftime("%Y-%m-%d-%H%M%S"))
}

/// Saves to the download folder and returns a message.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save(kind: &str, text: &str) -> Result<String, String> {
    use std::io::Write;

    let folder = dirs::download_dir().filter(|p| p.is_dir()).or_else(dirs::home_dir);
    let path = folder.unwrap_or_default().join(file_name(kind));
    std::fs::File::create_new(&path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map(|()| format!("Saved to {}", path.display()))
        .map_err(|e| format!("Cannot save {}: {e}", path.display()))
}

/// Starts a download in the browser and returns a message.
#[cfg(target_arch = "wasm32")]
pub(crate) fn save(kind: &str, text: &str) -> Result<String, String> {
    use wasm_bindgen::{JsCast, JsValue};

    let name = file_name(kind);
    let download = || -> Result<(), JsValue> {
        let parts = js_sys::Array::of1(&text.into());
        let blob = web_sys::Blob::new_with_str_sequence(&parts)?;
        let url = web_sys::Url::create_object_url_with_blob(&blob)?;
        let document = web_sys::window().and_then(|w| w.document()).ok_or("no document")?;
        let link: web_sys::HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
        link.set_href(&url);
        link.set_download(&name);
        link.click();
        web_sys::Url::revoke_object_url(&url)
    };
    download().map(|()| format!("Saved as {name}")).map_err(|_| "The download failed".into())
}
