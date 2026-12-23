use std::collections::VecDeque;
use std::time::Duration;

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Ui, vec2};
use egui_plot::{GridInput, HoverPosition};
use slm_api::protocol::Session;

use slm_api::{Event, Level, Request, csv};

use crate::{Backend, live, recordings, save, style};

/// Readings kept in memory: 12 hours at two per second.
const MAX_LEVELS: usize = 86_400;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Live,
    Recordings,
}

/// Everything on display.
pub(crate) struct State {
    pub connected: Option<String>,
    pub problem: Option<String>,
    pub levels: VecDeque<Level>,
    pub live: live::Options,
    pub recordings: Option<Vec<Session>>,
    pub selected: usize,
    /// Bytes received while a download is running.
    pub importing: Option<usize>,
    pub requests: Vec<Request>,
    pub save: Option<Save>,
}

/// What to save as a file.
pub(crate) enum Save {
    Levels,
    Recordings,
}

/// The application.
pub struct App {
    backend: Box<dyn Backend>,
    state: State,
    view: View,
    /// A message and whether it is an error.
    notice: Option<(String, bool)>,
}

impl App {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        Self {
            backend,
            state: State {
                connected: None,
                problem: None,
                levels: VecDeque::new(),
                live: live::Options::default(),
                recordings: None,
                selected: 0,
                importing: None,
                requests: Vec::new(),
                save: None,
            },
            view: View::Live,
            notice: None,
        }
    }

    fn receive(&mut self) {
        while let Some(event) = self.backend.next_event() {
            let s = &mut self.state;
            match event {
                Event::History(levels) => s.levels = levels.into(),
                Event::Connected { name } => {
                    s.connected = Some(name);
                    s.problem = None;
                }
                Event::Disconnected { problem } => {
                    s.connected = None;
                    s.problem = problem;
                    s.importing = None;
                }
                Event::Level(level) => {
                    if s.levels.len() == MAX_LEVELS {
                        s.levels.pop_front();
                    }
                    s.levels.push_back(level);
                }
                Event::ImportProgress(bytes) => s.importing = Some(bytes),
                Event::Imported(list) => {
                    s.importing = None;
                    s.selected = 0;
                    s.recordings = Some(list);
                }
                Event::Failed(message) => {
                    s.importing = None;
                    self.notice = Some((message, true));
                }
            }
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.view, View::Live, "Live");
            ui.selectable_value(&mut self.view, View::Recordings, "Recordings on the meter");
            ui.separator();
            let (color, text) = match &self.state.connected {
                Some(name) => (style::accent(ui), name.as_str()),
                None => (ui.visuals().weak_text_color(), "No meter"),
            };
            dot(ui, color);
            ui.label(text);
            if self.state.levels.back().is_some_and(|l| l.flags.low_battery) {
                ui.colored_label(style::alarm(ui), "Low battery");
            }
        });
    }

    fn footer(&mut self, ui: &mut Ui) {
        let Some((text, is_error)) = self.notice.clone() else { return };
        egui::Panel::bottom("notice").show(ui, |ui| {
            ui.horizontal(|ui| {
                let text = RichText::new(text);
                ui.label(if is_error { text.color(style::alarm(ui)) } else { text });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Close").clicked() {
                        self.notice = None;
                    }
                });
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl App {
    /// Draws the interface. Public for tests.
    pub fn show(&mut self, ui: &mut Ui) {
        self.receive();
        egui::Panel::top("header").show(ui, |ui| {
            ui.add_space(4.0);
            self.header(ui);
            ui.add_space(4.0);
        });
        self.footer(ui);
        match self.view {
            View::Live => live::show(ui, &mut self.state),
            View::Recordings => recordings::show(ui, &mut self.state),
        }
        for request in self.state.requests.drain(..) {
            self.backend.request(request);
        }
        if let Some(what) = self.state.save.take() {
            let result = match what {
                Save::Levels => save::save("levels", &csv::levels(&self.state.levels)),
                Save::Recordings => {
                    let list = self.state.recordings.as_deref().unwrap_or_default();
                    save::save("recordings", &csv::sessions(list))
                }
            };
            self.notice = Some(match result {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            });
        }
        // keeps the time axis moving when no readings arrive
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

pub(crate) fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
}

/// Shown instead of data when there is nothing to show.
pub(crate) fn placeholder(ui: &mut Ui, title: &str, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.35);
        ui.label(RichText::new(title).size(20.0));
        ui.weak(text);
    });
}

/// Time and level of the measured value under the mouse.
pub(crate) fn point_label(at: &HoverPosition<'_>, time: impl Fn(f64) -> String) -> Option<String> {
    match at {
        HoverPosition::NearDataPoint { position: p, .. } => {
            Some(format!("{}\n{:.1} dB", time(p.x), p.y))
        }
        HoverPosition::Elsewhere { .. } => None,
    }
}

/// Grid lines at round times, such as every minute or every ten minutes.
pub(crate) fn time_steps(grid: GridInput) -> [f64; 3] {
    // each step is a multiple of the previous one
    const STEPS: [f64; 10] =
        [1.0, 5.0, 10.0, 60.0, 300.0, 600.0, 3600.0, 21_600.0, 86_400.0, 604_800.0];
    let width = grid.bounds.1 - grid.bounds.0;
    let fits = |w: &[f64]| width / w[0] <= 30.0;
    let steps = STEPS.windows(3).find(|w| fits(w)).unwrap_or(&STEPS[7..]);
    [steps[0], steps[1], steps[2]]
}

/// Local time of day.
pub(crate) fn clock(seconds: f64) -> String {
    jiff::Timestamp::from_second(seconds as i64)
        .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string())
        .unwrap_or_default()
}
