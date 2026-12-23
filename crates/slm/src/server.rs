//! The HTTP interface of the service. Documented in `docs/API.md`.

use std::fmt::Write;
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde::Deserialize;
use serde_json::json;
use slm_api::{Event, Settings, csv};
use slm_core::Hub;

use crate::output::{Reading, StatsJson, sessions_json};

static WEB: Option<(&[u8], &[u8])> = include!(concat!(env!("OUT_DIR"), "/web.rs"));

struct App {
    hub: Hub,
    /// Needed for access from other computers.
    token: Option<String>,
}

type Shared = State<Arc<App>>;

/// Serves in the background until the program ends.
pub fn start(
    hub: Hub,
    listener: TcpListener,
    token: Option<String>,
) -> std::io::Result<SocketAddr> {
    let address = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let app = Arc::new(App { hub, token });
    let data = Router::new()
        .route("/v1/status", get(status))
        .route("/v1/level", get(level))
        .route("/v1/samples", get(samples))
        .route("/v1/stats", get(stats))
        .route("/v1/events", get(events))
        .route("/v1/settings", put(settings))
        .route("/v1/import", post(import))
        .route("/v1/stream", get(stream))
        .route("/metrics", get(metrics))
        .layer(middleware::from_fn_with_state(app.clone(), guard));
    let router = Router::new()
        .route("/", get(|| page("text/html; charset=utf-8", include_str!("../web/index.html"))))
        .route("/start.js", get(|| page("text/javascript", include_str!("../web/start.js"))))
        .route("/slm-web.js", get(web_js))
        .route("/slm-web_bg.wasm", get(web_wasm))
        .merge(data)
        .with_state(app);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("http")
        .enable_io()
        .enable_time()
        .build()?;
    std::thread::spawn(move || {
        runtime.block_on(async {
            let served = match tokio::net::TcpListener::from_std(listener) {
                Ok(l) => axum::serve(l, router).await,
                Err(e) => Err(e),
            };
            if let Err(e) = served {
                eprintln!("slm: the service stopped: {e}");
            }
        });
    });
    Ok(address)
}

// ---------- access

/// Any website can make a browser send requests to local addresses. So this
/// refuses requests from other pages, and names that only pretend to be this
/// computer. Other computers need the token.
async fn guard(State(app): Shared, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let host = text(header::HOST);
    let origin = text(header::ORIGIN);
    if !origin.is_empty() && origin.split_once("://").is_none_or(|(_, o)| o != host) {
        return fail(StatusCode::FORBIDDEN, "requests from other websites are not allowed");
    }
    let allowed = match &app.token {
        None => is_local_name(host),
        Some(token) => {
            let bearer = text(header::AUTHORIZATION).strip_prefix("Bearer ");
            let query = request.uri().query().unwrap_or_default();
            let in_query = query.split('&').find_map(|p| p.strip_prefix("token="));
            bearer.or(in_query).is_some_and(|t| same(t, token))
        }
    };
    if allowed {
        next.run(request).await
    } else if app.token.is_some() {
        fail(StatusCode::UNAUTHORIZED, "the token is missing or wrong")
    } else {
        fail(StatusCode::FORBIDDEN, "use localhost to access this service")
    }
}

/// With any port, because an SSH tunnel may use another one.
fn is_local_name(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

/// Takes the same time for every wrong token.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn fail(status: StatusCode, message: &str) -> Response {
    json_response(status, &json!({ "error": message }))
}

fn json_response(status: StatusCode, value: &serde_json::Value) -> Response {
    let kind = [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")];
    (status, kind, value.to_string()).into_response()
}

fn ok(value: &impl serde::Serialize) -> Response {
    json_response(StatusCode::OK, &serde_json::to_value(value).expect("plain data"))
}

// ---------- web page

async fn page(kind: &'static str, text: &'static str) -> Response {
    let policy = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; \
                  connect-src 'self' ws: wss:; style-src 'unsafe-inline'; frame-ancestors 'none'";
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CONTENT_SECURITY_POLICY, policy),
        // the address may contain the token
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-cache"),
    ];
    (headers, text).into_response()
}

async fn web_js() -> Response {
    let headers = [(header::CONTENT_TYPE, "text/javascript"), (header::CACHE_CONTROL, "no-cache")];
    WEB.map_or_else(not_built, |(js, _)| (headers, js).into_response())
}

async fn web_wasm() -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/wasm"),
        (header::CONTENT_ENCODING, "gzip"),
        (header::CACHE_CONTROL, "no-cache"),
    ];
    WEB.map_or_else(not_built, |(_, wasm)| (headers, wasm).into_response())
}

fn not_built() -> Response {
    fail(StatusCode::NOT_FOUND, "this build has no web interface, see scripts/build-web.sh")
}

// ---------- data

async fn status(State(app): Shared) -> Response {
    let s = app.hub.status();
    ok(&json!({
        "service": "slm",
        "version": env!("CARGO_PKG_VERSION"),
        "meter": s.name,
        "connected": s.connected,
        "problem": s.problem,
        "last_reading": s.latest.map(|l| csv::utc(l.time)),
    }))
}

fn current(app: &App) -> Option<Reading> {
    let s = app.hub.status();
    s.latest.filter(|_| s.connected).map(|l| Reading::new(&l, s.last_minute.as_ref()))
}

async fn level(State(app): Shared) -> Response {
    match current(&app) {
        Some(reading) => ok(&reading),
        None => {
            let problem = app.hub.status().problem;
            let text = problem.unwrap_or_else(|| "no sound level meter connected".into());
            fail(StatusCode::SERVICE_UNAVAILABLE, &text)
        }
    }
}

#[derive(Deserialize)]
struct Span {
    from: Option<String>,
    to: Option<String>,
    limit: Option<u32>,
    step_minutes: Option<u32>,
}

impl Span {
    /// Start and end in seconds since 1970.
    fn seconds(&self, default_length: f64) -> Result<(f64, f64), Response> {
        let parse = |text: &Option<String>| match text {
            None => Ok(None),
            Some(t) => t
                .parse::<jiff::Timestamp>()
                .map(|t| Some(t.as_millisecond() as f64 / 1000.0))
                .map_err(|_| {
                    let text = "from and to must be times such as 2026-12-23T18:00:00Z";
                    fail(StatusCode::BAD_REQUEST, text)
                }),
        };
        let to = parse(&self.to)?.unwrap_or_else(|| slm_core::now() + 1.0);
        Ok((parse(&self.from)?.unwrap_or(to - default_length), to))
    }
}

fn stored<T>(
    result: Result<T, slm_core::StoreError>,
    show: impl FnOnce(T) -> Response,
) -> Response {
    match result {
        Ok(value) => show(value),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &format!("database: {e}")),
    }
}

async fn samples(State(app): Shared, Query(span): Query<Span>) -> Response {
    let (from, to) = match span.seconds(600.0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let limit = span.limit.unwrap_or(10_000).min(200_000);
    stored(app.hub.store().levels(from, to, limit), |levels| {
        ok(&levels.iter().map(|l| Reading::new(l, None)).collect::<Vec<_>>())
    })
}

async fn stats(State(app): Shared, Query(span): Query<Span>) -> Response {
    let (from, to) = match span.seconds(3600.0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    // includes the current minute when no end was given
    let to = if span.to.is_none() { to + 60.0 } else { to };
    stored(app.hub.store().stats(from, to, span.step_minutes), |list| {
        ok(&list.iter().map(StatsJson::from).collect::<Vec<_>>())
    })
}

async fn events(State(app): Shared, Query(span): Query<Span>) -> Response {
    let (from, to) = match span.seconds(86_400.0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    stored(app.hub.store().events(from, to), |list| {
        let entry = |e: &slm_core::LogEntry| json!({ "time": csv::utc(e.time), "event": e.kind, "detail": e.detail });
        ok(&list.iter().map(entry).collect::<Vec<_>>())
    })
}

async fn settings(State(app): Shared, body: String) -> Response {
    let wanted: Settings = match serde_json::from_str(&body) {
        Ok(s) => s,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let result = blocking(app.clone(), move |app| app.hub.configure(wanted)).await;
    match (result, current(&app)) {
        (Ok(_), Some(reading)) => ok(&reading),
        (Err(e), _) => fail(StatusCode::SERVICE_UNAVAILABLE, &e),
        (Ok(_), None) => fail(StatusCode::SERVICE_UNAVAILABLE, "the meter was disconnected"),
    }
}

#[derive(Deserialize)]
struct Format {
    format: Option<String>,
}

async fn import(
    State(app): Shared,
    Query(Format { format }): Query<Format>,
    _headers: HeaderMap,
) -> Response {
    match blocking(app, |app| app.hub.import()).await {
        Err(e) => fail(StatusCode::SERVICE_UNAVAILABLE, &e),
        Ok(list) if format.as_deref() == Some("csv") => {
            ([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], csv::sessions(&list))
                .into_response()
        }
        Ok(list) => {
            ([(header::CONTENT_TYPE, "application/json")], sessions_json(&list)).into_response()
        }
    }
}

async fn blocking<T: Send + 'static>(
    app: Arc<App>,
    work: impl FnOnce(&App) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || work(&app)).await.unwrap_or_else(|e| Err(e.to_string()))
}

/// For Prometheus.
async fn metrics(State(app): Shared) -> Response {
    let s = app.hub.status();
    let mut out = String::new();
    let mut gauge = |name: &str, help: &str, labels: &str, value: f64| {
        let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} gauge\n{name}{labels} {value}");
    };
    gauge(
        "slm_up",
        "1 if the sound level meter is connected",
        "",
        f64::from(u8::from(s.connected)),
    );
    // no values without a meter: a gap must not look like a measurement
    if let Some(l) = s.latest.filter(|_| s.connected) {
        let labels = format!(
            "{{weighting=\"{}\",response=\"{}\"}}",
            l.flags.weighting.as_str(),
            l.flags.response.as_str()
        );
        if l.is_measurement() {
            gauge("slm_level_db", "Sound level in dB", &labels, l.db());
        }
        if let Some(m) = s.last_minute {
            let v = crate::output::tenth(m.leq());
            gauge("slm_leq_1m_db", "Energy average of the last 60 s in dB", &labels, v);
            gauge("slm_min_1m_db", "Minimum of the last 60 s in dB", &labels, m.min());
            gauge("slm_max_1m_db", "Maximum of the last 60 s in dB", &labels, m.max());
        }
        let low = f64::from(u8::from(l.flags.low_battery));
        gauge("slm_battery_low", "1 if the battery of the meter is low", "", low);
    }
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out).into_response()
}

// ---------- live connection of the interface

async fn stream(State(app): Shared, upgrade: WebSocketUpgrade) -> Response {
    upgrade.max_message_size(64 * 1024).on_upgrade(move |socket| serve_client(app, socket))
}

async fn serve_client(app: Arc<App>, mut socket: WebSocket) {
    // a client that cannot keep up is disconnected and then starts again
    let (sender, mut events) = tokio::sync::mpsc::channel::<String>(256);
    app.hub.subscribe(move |event: &Event| {
        let json = serde_json::to_string(event).expect("plain data");
        sender.try_send(json).is_ok()
    });
    loop {
        tokio::select! {
            event = events.recv() => {
                let Some(json) = event else { return };
                if socket.send(Message::Text(json.into())).await.is_err() {
                    return;
                }
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Text(json))) => {
                    if let Ok(request) = serde_json::from_str(&json) {
                        app.hub.request(request);
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_of_this_computer_are_local() {
        for name in ["localhost:4410", "127.0.0.1:9000", "[::1]:4410", "localhost"] {
            assert!(is_local_name(name), "{name}");
        }
        for name in ["", "example.com", "localhost.example.com:4410", "192.168.0.5:4410", "[::1"] {
            assert!(!is_local_name(name), "{name}");
        }
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }
}
