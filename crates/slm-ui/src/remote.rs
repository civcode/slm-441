use std::time::Duration;

use eframe::egui::Context;
use ewebsock::{Options, WsEvent, WsMessage, WsReceiver, WsSender};
use slm_api::{Event, Request};

use crate::Backend;

const RETRY_SECONDS: f64 = 2.0;

/// The service, reached over a WebSocket. Reconnects by itself.
pub struct Remote {
    url: String,
    ctx: Context,
    connection: Option<(WsSender, WsReceiver)>,
    retry_at: f64,
    reported: bool,
}

impl Remote {
    pub fn new(url: String, ctx: Context) -> Self {
        Self { url, ctx, connection: None, retry_at: 0.0, reported: false }
    }

    fn time(&self) -> f64 {
        self.ctx.input(|i| i.time)
    }

    fn connect(&mut self) {
        let ctx = self.ctx.clone();
        // the library wakes us up just before the message can be read
        let wake = move || ctx.request_repaint_after(Duration::from_millis(20));
        self.connection = ewebsock::connect_with_wakeup(&self.url, Options::default(), wake).ok();
        self.retry_at = self.time() + RETRY_SECONDS;
    }
}

impl Backend for Remote {
    fn request(&mut self, request: Request) {
        if let Some((sender, _)) = &mut self.connection {
            let json = serde_json::to_string(&request).expect("plain data");
            sender.send(WsMessage::Text(json));
        }
    }

    fn next_event(&mut self) -> Option<Event> {
        let Some((_, receiver)) = &self.connection else {
            if self.time() >= self.retry_at {
                self.connect();
            }
            return None;
        };
        while let Some(event) = receiver.try_recv() {
            match event {
                WsEvent::Message(WsMessage::Text(json)) => {
                    // a newer service may send something this version does not know
                    if let Ok(event) = serde_json::from_str(&json) {
                        self.reported = false;
                        return Some(event);
                    }
                }
                WsEvent::Error(_) | WsEvent::Closed => {
                    self.connection = None;
                    self.retry_at = self.time() + RETRY_SECONDS;
                    if std::mem::replace(&mut self.reported, true) {
                        return None;
                    }
                    let problem = "The connection to the slm service was lost. Trying again ...";
                    return Some(Event::Disconnected { problem: Some(problem.into()) });
                }
                _ => {}
            }
        }
        None
    }
}
