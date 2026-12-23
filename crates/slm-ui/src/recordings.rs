use eframe::egui::{CentralPanel, Panel, ScrollArea, Spinner, Ui};
use egui_plot::{GridMark, Line, Plot, PlotPoints, uniform_grid_spacer};
use slm_api::protocol::{DateTime, Session};

use slm_api::Request;

use crate::app::{Save, State, placeholder, point_label, time_steps};
use crate::style;

pub(crate) fn show(ui: &mut Ui, state: &mut State) {
    Panel::left("list").exact_size(240.0).resizable(false).show(ui, |ui| {
        ui.add_space(8.0);
        let ready = state.connected.is_some() && state.importing.is_none();
        if ui
            .add_enabled(ready, eframe::egui::Button::new("Load from meter"))
            .on_disabled_hover_text("Needs a connected meter")
            .clicked()
        {
            state.importing = Some(0);
            state.requests.push(Request::Import);
        }
        if let Some(bytes) = state.importing {
            ui.horizontal(|ui| {
                ui.add(Spinner::new());
                // three bytes hold two values
                ui.label(format!("{} values", bytes * 2 / 3));
            });
            ui.weak("Live readings pause meanwhile. A full memory takes a few minutes.");
        }
        let Some(list) = state.recordings.as_ref().filter(|l| !l.is_empty()) else { return };
        if ui.button("Save all as CSV").clicked() {
            state.save = Some(Save::Recordings);
        }
        ui.separator();
        ScrollArea::vertical().show(ui, |ui| {
            for (i, s) in list.iter().enumerate() {
                let text = format!("{}\n{} values", title(s), s.samples.len());
                ui.selectable_value(&mut state.selected, i, text);
            }
        });
    });

    CentralPanel::default().show(ui, |ui| match state.recordings.as_deref() {
        None => placeholder(
            ui,
            "Recordings stored in the meter",
            "Load them to see and save them. They stay on the meter.",
        ),
        Some([]) => placeholder(
            ui,
            "No recordings on the meter",
            "If one is still running, stop it on the meter first.",
        ),
        Some(list) => {
            if let Some(s) = list.get(state.selected) {
                details(ui, s, state.selected);
            }
        }
    });
}

fn title(s: &Session) -> String {
    s.start.map_or("Unknown time".into(), |t| t.to_string().replace('T', " "))
}

fn details(ui: &mut Ui, s: &Session, index: usize) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(title(s));
        ui.label(format!(
            "dB({}), {}, one value every {} s",
            s.flags.weighting.as_str(),
            s.flags.response.as_str(),
            s.interval_s
        ));
    });
    ui.weak("The time comes from the clock of the meter.");
    let start = s.start.map_or(0, DateTime::to_seconds);
    let step = i64::from(s.interval_s);
    let points: PlotPoints = (s.samples.iter().enumerate())
        .map(|(i, x)| [(start + i as i64 * step) as f64, x.db()])
        .collect();
    let time = |x: f64| {
        let text = DateTime::from_seconds(x as i64).to_string();
        text.split_once('T').map(|(_, t)| t.to_owned()).unwrap_or_default()
    };
    let accent = style::accent(ui);
    // a new ID per recording resets the zoom
    Plot::new(("recording", index))
        .show_crosshair(false)
        .y_axis_label("dB")
        .include_y(30.0)
        .include_y(80.0)
        .x_grid_spacer(uniform_grid_spacer(time_steps))
        .x_axis_formatter(move |mark: GridMark, _| time(mark.value))
        .label_formatter(move |at| point_label(at, time))
        .show(ui, |plot| plot.line(Line::new("level", points).color(accent).width(1.6)));
}
