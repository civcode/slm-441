//! Clicks through the interface without a window, with a scripted backend.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use slm_ui::api::protocol::{Flags, HistoryParser, Response, Weighting};
use slm_ui::api::{Event, Level, Request, Settings};
use slm_ui::{App, Backend};

#[derive(Clone, Default)]
struct Script {
    events: Rc<RefCell<VecDeque<Event>>>,
    requests: Rc<RefCell<Vec<Request>>>,
}

impl Backend for Script {
    fn request(&mut self, request: Request) {
        self.requests.borrow_mut().push(request);
    }

    fn next_event(&mut self) -> Option<Event> {
        self.events.borrow_mut().pop_front()
    }
}

impl Script {
    fn send(&self, event: Event) {
        self.events.borrow_mut().push_back(event);
    }

    fn connect(&self) {
        self.send(Event::Connected { name: "SLM-441".into() });
        for (i, tenths_db) in [400, 600, 800, 514].into_iter().enumerate() {
            let time = 1_766_500_000.0 + i as f64;
            self.send(Event::Level(Level { time, tenths_db, flags: Flags::from_byte(0x40) }));
        }
    }
}

fn harness(script: &Script) -> Harness<'static, App> {
    let app = App::new(Box::new(script.clone()));
    Harness::builder()
        .with_size([1000.0, 640.0])
        .build_ui_state(|ui, app: &mut App| app.show(ui), app)
}

#[test]
fn explains_what_to_do_without_a_meter() {
    let script = Script::default();
    let mut h = harness(&script);
    h.get_by_label("No sound level meter found");
    script.send(Event::Disconnected { problem: Some("no permission".into()) });
    h.step();
    h.get_by_label("no permission");
}

#[test]
fn shows_levels_and_changes_settings() {
    let script = Script::default();
    script.connect();
    let mut h = harness(&script);
    h.step();
    h.get_by_label("51.4");
    h.get_by_label("74.0 dB(A)"); // energy average, the plain mean would be 57.9
    h.get_by_label("80.0");
    h.get_by_label("C").click();
    h.step();
    h.get_by_label("Slow").click();
    h.step();
    // already active, must not send anything
    h.get_by_label("Fast").click();
    h.step();
    assert_eq!(
        *script.requests.borrow(),
        [
            Request::Configure(Settings { weighting: Some(Weighting::C), ..Default::default() }),
            Request::Configure(Settings { response: Some(Response::Slow), ..Default::default() }),
        ]
    );
}

#[test]
fn keeps_the_last_level_after_the_connection_is_lost() {
    let script = Script::default();
    script.connect();
    let mut h = harness(&script);
    script.send(Event::Disconnected { problem: Some("The service is gone".into()) });
    h.step();
    h.get_by_label("The service is gone");
    h.get_by_label("No meter");
    h.get_by_label("Last level before the connection was lost");
    h.get_by_label("51.4");
    h.get_by_label("C").click();
    h.step();
    assert!(script.requests.borrow().is_empty());
}

#[test]
fn loads_and_saves_recordings() {
    let script = Script::default();
    script.connect();
    let mut h = harness(&script);
    h.get_by_label("Recordings on the meter").click();
    h.step();
    h.get_by_label("Load from meter").click();
    h.step();
    assert_eq!(*script.requests.borrow(), [Request::Import]);

    let mut parser = HistoryParser::new();
    parser.feed(&[0xFD, 0x40, 0x28, 0x53, 0x08, 0x30, 0x11, 0x23]).unwrap();
    parser.feed(&[0x01, 0x45, 0x63, 0x2E, 0x3F, 0xC6, 0x04, 0xFF]).unwrap();
    let sessions = parser.into_sessions();
    script.send(Event::Imported(sessions));
    h.step();
    h.get_by_label("2023-11-30 08:53:28");
    h.get_by_label("Save all as CSV");
}

#[test]
fn max_hold_is_explained_and_left_out_of_the_average() {
    let script = Script::default();
    script.connect();
    let held = Level { time: 1_766_500_005.0, tenths_db: 990, flags: Flags::from_byte(0x60) };
    script.send(Event::Level(held));
    let mut h = harness(&script);
    h.step();
    h.get_by_label("99.0");
    h.get_by_label("74.0 dB(A)");
    h.get_by_label_contains("only shows the highest level");
}

#[test]
fn an_empty_memory_is_explained() {
    let script = Script::default();
    script.connect();
    let mut h = harness(&script);
    h.get_by_label("Recordings on the meter").click();
    script.send(Event::Imported(Vec::new()));
    h.run_steps(2);
    h.get_by_label("No recordings on the meter");
}
