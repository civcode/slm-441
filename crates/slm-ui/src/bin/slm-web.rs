//! The interface as a web page. Built with `scripts/build-web.sh`.

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("This program runs in a browser, see scripts/build-web.sh");
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use slm_ui::{App, Remote, apply_style};
    use wasm_bindgen::JsCast;

    wasm_bindgen_futures::spawn_local(async {
        let window = web_sys::window().expect("a browser");
        let location = window.location();
        let part = |v: Result<String, _>| v.unwrap_or_default();
        let scheme = if part(location.protocol()) == "https:" { "wss" } else { "ws" };
        // the query contains the token, if there is one
        let (host, query) = (part(location.host()), part(location.search()));
        let url = format!("{scheme}://{host}/v1/stream{query}");
        let canvas = window
            .document()
            .and_then(|d| d.get_element_by_id("app"))
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .expect("the page has a canvas");
        let started = eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(move |cc| {
                    apply_style(&cc.egui_ctx);
                    let remote = Remote::new(url, cc.egui_ctx.clone());
                    Ok(Box::new(App::new(Box::new(remote))))
                }),
            )
            .await;
        if started.is_err()
            && let Some(note) = window.document().and_then(|d| d.get_element_by_id("note"))
        {
            note.set_text_content(Some(
                "This browser cannot show the interface (WebGL is needed).",
            ));
        }
    });
}
