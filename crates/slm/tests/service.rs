//! Runs the real service with the simulated meter and talks to it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Service {
    process: Child,
    address: String,
    query: String,
}

impl Service {
    fn start(args: &[&str]) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_slm"))
            .args(["serve", "--sim", "-i", "0.125"])
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(process.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let url = line.trim().split_once("http://").unwrap().1.to_owned();
        let (address, query) = url.split_once('/').unwrap();
        let address = address.replace("COMPUTER", "127.0.0.1");
        let service = Self { process, address, query: query.to_owned() };
        let start = Instant::now();
        while !service.get(&format!("/v1/level{query}")).1.contains("level_db") {
            assert!(start.elapsed() < Duration::from_secs(10), "no reading");
            std::thread::sleep(Duration::from_millis(50));
        }
        service
    }

    fn send(&self, method: &str, path: &str, headers: &str, body: &str) -> (u16, String) {
        let mut s = TcpStream::connect(&self.address).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let length = body.len();
        write!(s, "{method} {path} HTTP/1.0\r\n{headers}Content-Length: {length}\r\n\r\n{body}")
            .unwrap();
        let mut answer = Vec::new();
        s.read_to_end(&mut answer).unwrap();
        let answer = String::from_utf8_lossy(&answer);
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (head.split(' ').nth(1).unwrap().parse().unwrap(), body.to_owned())
    }

    fn get(&self, path: &str) -> (u16, String) {
        self.send("GET", path, &format!("Host: {}\r\n", self.address), "")
    }

    fn json(&self, path: &str) -> serde_json::Value {
        let (status, body) = self.get(path);
        assert_eq!(status, 200, "{path}: {body}");
        serde_json::from_str(&body).unwrap()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn data_settings_and_recordings() {
    let s = Service::start(&["--listen", "127.0.0.1:0", "--response", "slow"]);
    assert_eq!(s.json("/v1/status")["connected"], true);
    let level = s.json("/v1/level");
    assert_eq!((&level["weighting"], &level["response"]), (&"A".into(), &"slow".into()));
    assert!(level["leq_1m_db"].is_f64());

    let host = format!("Host: {}\r\n", s.address);
    let (status, body) = s.send("PUT", "/v1/settings", &host, r#"{"weighting":"C"}"#);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(r#""weighting":"C""#));
    assert_eq!(s.send("PUT", "/v1/settings", &host, r#"{"weighting":"B"}"#).0, 400);

    let samples = s.json("/v1/samples");
    assert!(samples.as_array().unwrap().len() >= 2);
    let stats = s.json("/v1/stats");
    let weightings: Vec<_> = stats.as_array().unwrap().iter().map(|x| &x["weighting"]).collect();
    assert_eq!(weightings, ["A", "C"]);
    assert_eq!(
        s.json("/v1/stats?from=2020-01-01T00:00:00Z&to=2020-01-02T00:00:00Z"),
        serde_json::json!([])
    );
    assert_eq!(s.get("/v1/stats?from=yesterday").0, 400);
    let events = s.json("/v1/events").to_string();
    assert!(events.contains("connected") && events.contains("dB(C)"), "{events}");

    let (status, csv) = s.send("POST", "/v1/import?format=csv", &host, "");
    assert_eq!((status, csv.lines().count()), (200, 95));
    let metrics = s.get("/metrics").1;
    assert!(metrics.contains("slm_up 1") && metrics.contains("slm_leq_1m_db{weighting=\"C\""));
    assert!(s.get("/").1.contains("<canvas"));
}

#[test]
fn websites_and_strangers_are_refused() {
    let s = Service::start(&["--listen", "127.0.0.1:0"]);
    let local = format!("Host: {}\r\n", s.address);
    let get = |headers: &str| s.send("GET", "/v1/level", headers, "").0;
    assert_eq!(get(&local), 200);
    assert_eq!(get("Host: localhost:9999\r\n"), 200); // SSH tunnel
    assert_eq!(get("Host: evil.example\r\n"), 403); // DNS rebinding
    assert_eq!(get(&format!("{local}Origin: https://evil.example\r\n")), 403);
    assert_eq!(get(&format!("{local}Origin: http://{}\r\n", s.address)), 200);
    let headers = format!("{local}Origin: null\r\n");
    assert_eq!(s.send("PUT", "/v1/settings", &headers, "{}").0, 403);
}

#[test]
fn other_computers_need_the_token() {
    let folder = std::env::temp_dir().join(format!("slm-token-{}", std::process::id()));
    let s = Service::start(&["--listen", "0.0.0.0:0", "--data", folder.to_str().unwrap()]);
    let host = "Host: 192.168.0.5:4410\r\n";
    assert_eq!(s.send("GET", "/v1/level", host, "").0, 401);
    assert_eq!(s.send("GET", "/v1/level?token=wrong", host, "").0, 401);
    assert_eq!(s.send("GET", &format!("/v1/level{}", s.query), host, "").0, 200);
    let token = s.query.split_once('=').unwrap().1;
    let header = format!("{host}Authorization: Bearer {token}\r\n");
    assert_eq!(s.send("GET", "/metrics", &header, "").0, 200);
    std::fs::remove_dir_all(folder).unwrap();
}
