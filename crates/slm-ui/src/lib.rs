//! Graphical interface for the sound level meter, for windows and browsers.
//!
//! The interface knows nothing about USB or databases. It talks to a
//! [`Backend`], which normally is the service ([`Remote`]).

mod app;
mod live;
mod recordings;
mod remote;
mod save;
mod style;

pub use app::App;
pub use remote::Remote;
pub use slm_api as api;
pub use style::apply as apply_style;

use slm_api::{Event, Request};

/// The source of the data.
pub trait Backend {
    fn request(&mut self, request: Request);
    /// Returns the next waiting event without blocking.
    fn next_event(&mut self) -> Option<Event>;
}

/// Opens a window for the service at a `ws://` address and returns when the
/// window is closed.
#[cfg(not(target_arch = "wasm32"))]
pub fn run(url: String) -> Result<(), String> {
    use eframe::egui::ViewportBuilder;

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Sound Meter")
            .with_app_id("slm")
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "slm",
        options,
        Box::new(move |cc| {
            style::apply(&cc.egui_ctx);
            Ok(Box::new(App::new(Box::new(Remote::new(url, cc.egui_ctx.clone())))))
        }),
    )
    .map_err(|e| e.to_string())
}
