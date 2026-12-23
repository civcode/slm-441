use std::ops::RangeInclusive;

use eframe::egui::{self, CentralPanel, ComboBox, DragValue, Panel, ProgressBar, RichText, Ui};
use egui_plot::{GridMark, HLine, Line, Plot, PlotPoints, uniform_grid_spacer};
use slm_api::protocol::{Range, Response, Weighting};

use slm_api::{Level, Request, Settings, Stats, range_text};

use crate::app::{Save, State, clock, placeholder, point_label, time_steps};
use crate::style;

/// Readings further apart than this are not connected by a line.
const GAP_SECONDS: f64 = 3.0;

pub(crate) struct Options {
    pub minutes: u32,
    pub alarm: bool,
    pub alarm_db: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self { minutes: 5, alarm: false, alarm_db: 70.0 }
    }
}

pub(crate) fn show(ui: &mut Ui, state: &mut State) {
    let Some(newest) = state.levels.back().copied() else {
        CentralPanel::default().show(ui, |ui| no_data(ui, state));
        return;
    };
    let since = newest.time - f64::from(state.live.minutes) * 60.0;
    let first = state.levels.partition_point(|l| l.time < since);

    Panel::left("readings").exact_size(240.0).resizable(false).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(8.0);
            side(ui, state, newest, first);
        });
    });
    CentralPanel::default().show(ui, |ui| {
        ui.horizontal(|ui| {
            let label = ui.label("Show the last").id;
            let text = |m| if m == 1 { "1 minute".to_owned() } else { format!("{m} minutes") };
            let window = ComboBox::from_id_salt("window").selected_text(text(state.live.minutes));
            let window = window.show_ui(ui, |ui| {
                for m in [1, 5, 15, 60] {
                    ui.selectable_value(&mut state.live.minutes, m, text(m));
                }
            });
            window.response.labelled_by(label);
            let hint = "Saves all readings loaded here: the last hour, and everything since this \
                        window was opened";
            if ui.button("Save as CSV").on_hover_text(hint).clicked() {
                state.save = Some(Save::Levels);
            }
        });
        chart(ui, state, first, since..=newest.time);
    });
}

fn no_data(ui: &mut Ui, state: &State) {
    match (&state.connected, &state.problem) {
        (Some(_), _) => placeholder(ui, "Waiting for the first reading", ""),
        (None, None) => placeholder(
            ui,
            "No sound level meter found",
            "Switch the meter on and connect it over USB. This window finds it by itself.",
        ),
        (None, Some(problem)) => placeholder(ui, "The meter cannot be used", problem),
    }
}

fn side(ui: &mut Ui, state: &mut State, newest: Level, first: usize) {
    let connected = state.connected.is_some();
    let unit = format!("dB({})", newest.flags.weighting.as_str());
    let too_loud = state.live.alarm && newest.db() >= state.live.alarm_db;
    let color = match (connected, too_loud) {
        (false, _) => ui.visuals().weak_text_color(),
        (true, true) => style::alarm(ui),
        (true, false) => style::accent(ui),
    };

    ui.label(if connected { "Current level" } else { "Last level before the connection was lost" });
    if let Some(problem) = &state.problem {
        ui.colored_label(style::alarm(ui), problem);
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{:.1}", newest.db())).size(54.0).color(color));
        ui.label(RichText::new(&unit).size(17.0));
    });
    let (low, high) = newest.flags.range.limits().unwrap_or((30, 130));
    let (low, high) = (f64::from(low), f64::from(high));
    let share = ((newest.db() - low) / (high - low)).clamp(0.0, 1.0) as f32;
    ui.add(ProgressBar::new(share).fill(color).desired_height(8.0));
    ui.add_space(4.0);

    if let Some(s) = Stats::of_newest(state.levels.range(first..).rev()) {
        value(ui, "Average (Leq)", &format!("{:.1} {unit}", s.leq())).on_hover_text(
            "Energy average of the time on display. Louder moments count more, \
             as they do for hearing.",
        );
        ui.columns(2, |c| {
            value(&mut c[0], "Minimum", &format!("{:.1}", s.min()));
            value(&mut c[1], "Maximum", &format!("{:.1}", s.max()));
        });
    }
    ui.add_space(4.0);

    ui.add_enabled_ui(connected && state.importing.is_none(), |ui| {
        ui.label("Weighting");
        ui.horizontal(|ui| {
            for w in [Weighting::A, Weighting::C] {
                let active = newest.flags.weighting == w;
                let hint = match w {
                    Weighting::A => "Like human hearing, for most measurements",
                    Weighting::C => "Includes low frequencies, such as bass",
                };
                let button = ui.selectable_label(active, w.as_str()).on_hover_text(hint);
                if button.clicked() && !active {
                    change(state, Settings { weighting: Some(w), ..Default::default() });
                }
            }
        });
        ui.label("Response");
        ui.horizontal(|ui| {
            for (r, text) in [(Response::Fast, "Fast"), (Response::Slow, "Slow")] {
                let active = newest.flags.response == r;
                if ui.selectable_label(active, text).clicked() && !active {
                    change(state, Settings { response: Some(r), ..Default::default() });
                }
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("Range").id;
            let current = newest.flags.range;
            let list = ComboBox::from_id_salt("range")
                .selected_text(format!("{} dB", range_text(current)))
                .show_ui(ui, |ui| {
                    for range in (0..=4).filter_map(Range::new) {
                        let text = format!("{} dB", range_text(range));
                        if ui.selectable_label(range == current, text).clicked() && range != current
                        {
                            change(state, Settings { range: Some(range), ..Default::default() });
                        }
                    }
                });
            list.response.labelled_by(label);
        });
        let mut hold = newest.flags.max_hold;
        if ui.checkbox(&mut hold, "Hold maximum").clicked() {
            change(state, Settings { max_hold: Some(hold), ..Default::default() });
        }
    });
    if newest.flags.max_hold {
        let text = "The meter only shows the highest level. These values are left out of averages.";
        ui.colored_label(style::alarm(ui), text);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.live.alarm, "Mark levels from");
        ui.add(DragValue::new(&mut state.live.alarm_db).range(30.0..=130.0).suffix(" dB"));
    });
}

fn change(state: &mut State, settings: Settings) {
    state.requests.push(Request::Configure(settings));
}

fn value(ui: &mut Ui, name: &str, text: &str) -> egui::Response {
    let frame = style::card(ui);
    let shown = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(name);
        ui.label(RichText::new(text).size(20.0).strong());
    });
    shown.response
}

fn chart(ui: &mut Ui, state: &State, first: usize, span: RangeInclusive<f64>) {
    let accent = style::accent(ui);
    let alarm = state.live.alarm.then_some((state.live.alarm_db, style::alarm(ui)));
    Plot::new("live")
        // always follows the newest reading
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .show_crosshair(false)
        .include_x(*span.start())
        .include_x(*span.end())
        .include_y(30.0)
        .include_y(80.0)
        .x_grid_spacer(uniform_grid_spacer(time_steps))
        .x_axis_formatter(|mark: GridMark, _| clock(mark.value))
        .y_axis_label("dB")
        .label_formatter(|at| point_label(at, clock))
        .show(ui, |plot| {
            for part in split_at_gaps(state.levels.range(first..).copied()) {
                plot.line(Line::new("level", PlotPoints::from(part)).color(accent).width(1.6));
            }
            if let Some((db, color)) = alarm {
                plot.hline(HLine::new("limit", db).color(color));
            }
        });
}

/// A missing reading must not look like a measured one, and dB(A) must not be
/// joined with dB(C).
fn split_at_gaps(levels: impl Iterator<Item = Level>) -> Vec<Vec<[f64; 2]>> {
    let mut parts: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut previous: Option<Level> = None;
    for l in levels {
        let joined = previous.is_some_and(|p| {
            l.time - p.time <= GAP_SECONDS && l.flags.weighting == p.flags.weighting
        });
        if !joined {
            parts.push(Vec::new());
        }
        parts.last_mut().expect("just added").push([l.time, l.db()]);
        previous = Some(l);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_api::protocol::Flags;

    #[test]
    fn lines_stop_at_gaps_and_weighting_changes() {
        let l = |time, flags| Level { time, tenths_db: 500, flags: Flags::from_byte(flags) };
        let levels = [l(0.0, 0), l(1.0, 0), l(9.0, 0), l(10.0, 0x10), l(11.0, 0x10)];
        let sizes: Vec<_> = split_at_gaps(levels.into_iter()).iter().map(Vec::len).collect();
        assert_eq!(sizes, [2, 1, 2]);
    }
}
