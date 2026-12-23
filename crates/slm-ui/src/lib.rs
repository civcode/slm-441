//! Graphical interface for the sound level meter.
//!
//! The interface knows nothing about USB, files or the network. It talks to a
//! [`Backend`], so the same code runs in a desktop window and in a browser.

mod app;
mod live;
mod recordings;
mod stats;
mod style;

pub use app::App;
pub use slm_protocol as protocol;
pub use style::apply as apply_style;

use slm_protocol::{Flags, Response, Session, Weighting};

/// One reading with the time it was taken.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Seconds since 1970-01-01 UTC.
    pub time: f64,
    pub tenths_db: i16,
    pub flags: Flags,
}

impl Level {
    pub fn db(&self) -> f64 {
        f64::from(self.tenths_db) / 10.0
    }
}

/// What the interface asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    SetWeighting(Weighting),
    SetResponse(Response),
    /// Download the recordings stored in the meter.
    Import,
    SaveLevels(Vec<Level>),
    SaveRecordings(Vec<Session>),
}

/// What the interface is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected {
        name: String,
    },
    /// No meter. `problem` explains it, unless none is plugged in.
    Disconnected {
        problem: Option<String>,
    },
    Level(Level),
    /// Number of bytes received so far. The total is not known.
    ImportProgress(usize),
    Imported(Vec<Session>),
    /// Where the file was saved.
    Saved(String),
    Failed(String),
}

/// The source of the data.
pub trait Backend {
    fn request(&mut self, request: Request);
    /// Returns the next waiting event without blocking.
    fn next_event(&mut self) -> Option<Event>;
}

/// Opens a window and returns when it is closed. `connect` gets the context to
/// wake up the interface with `request_repaint` when there are new events.
#[cfg(not(target_arch = "wasm32"))]
pub fn run(
    connect: impl FnOnce(&eframe::egui::Context) -> Box<dyn Backend> + 'static,
) -> Result<(), String> {
    use eframe::egui::ViewportBuilder;

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Sound Meter")
            .with_app_id("slm")
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "slm",
        options,
        Box::new(move |cc| {
            style::apply(&cc.egui_ctx);
            Ok(Box::new(App::new(connect(&cc.egui_ctx))))
        }),
    )
    .map_err(|e| e.to_string())
}
