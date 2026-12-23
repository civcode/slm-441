//! Talks to the real MCP server over standard input and output.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Agent {
    process: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    folder: PathBuf,
    id: u64,
}

impl Agent {
    fn start(name: &str, args: &[&str]) -> Self {
        let folder = std::env::temp_dir().join(format!("slm-mcp-{name}-{}", std::process::id()));
        let mut process = Command::new(env!("CARGO_BIN_EXE_slm"))
            .args(["mcp", "--sim", "--recordings"])
            .arg(&folder)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = process.stdin.take();
        let output = BufReader::new(process.stdout.take().unwrap());
        let mut agent = Self { process, input, output, folder, id: 0 };
        let hello = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"},
        });
        let answer = agent.request("initialize", hello);
        assert_eq!(answer["result"]["serverInfo"]["name"], "slm");
        agent.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        agent
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let answer = self.receive();
        assert_eq!(answer["id"], id);
        answer
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, String> {
        let answer = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &answer["result"];
        if result.is_null() || result["isError"] == true {
            return Err(answer.to_string());
        }
        Ok(result["structuredContent"].clone())
    }

    fn tools(&mut self) -> Vec<String> {
        let answer = self.request("tools/list", json!({}));
        let tools = answer["result"]["tools"].as_array().unwrap();
        tools.iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn settings_can_only_be_changed_when_allowed() {
    let mut agent = Agent::start("read-only", &[]);
    let mut tools = agent.tools();
    tools.sort();
    let expected = [
        "analyze_levels",
        "combine_levels",
        "download_recordings",
        "get_level",
        "get_settings",
        "measure",
    ];
    assert_eq!(tools, expected);
    assert!(agent.call("set_settings", json!({"weighting": "C"})).is_err());
    assert_eq!(agent.call("get_settings", json!({})).unwrap()["can_be_changed"], false);

    let mut agent = Agent::start("control", &["--allow-control"]);
    assert_eq!(agent.tools().len(), 7);
    let s = agent.call("set_settings", json!({"weighting": "C", "response": "slow"})).unwrap();
    assert_eq!((&s["weighting"], &s["response"]), (&json!("C"), &json!("slow")));
    let level = agent.call("get_level", json!({})).unwrap();
    assert_eq!((&level["weighting"], &level["max_hold"]), (&json!("C"), &json!(false)));
    assert!(agent.call("set_settings", json!({})).is_err());
    assert!(agent.call("set_settings", json!({"weighting": "B"})).is_err());
    assert!(agent.call("set_settings", json!({"range": "30-80"})).is_err());
}

#[test]
fn measures_for_the_requested_time() {
    let mut agent = Agent::start("measure", &[]);
    let start = Instant::now();
    let r = agent.call("measure", json!({"seconds": 2, "above_db": 0})).unwrap();
    assert!(start.elapsed() > Duration::from_millis(1400), "{:?}", start.elapsed());
    assert_eq!((&r["readings"], &r["interval_s"]), (&json!(4), &json!(0.5)));
    assert_eq!(r["seconds_above"], json!({"level_db": 0.0, "seconds": 2.0}));
    assert_eq!(r["weighting"], "A");
    assert!(r["min_db"].as_f64() <= r["leq_db"].as_f64());
    assert!(agent.call("measure", json!({"seconds": 0})).is_err());
    assert!(agent.call("measure", json!({"seconds": 301})).is_err());
}

#[test]
fn a_cancelled_measurement_makes_room_for_the_next_request() {
    let mut agent = Agent::start("cancel", &[]);
    let params = json!({"name": "measure", "arguments": {"seconds": 300}});
    agent.send(&json!({"jsonrpc": "2.0", "id": 99, "method": "tools/call", "params": params}));
    std::thread::sleep(Duration::from_millis(300));
    agent.send(&json!({
        "jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 99},
    }));
    let start = Instant::now();
    assert!(agent.call("get_level", json!({})).is_ok());
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn recordings_become_files_that_can_be_analyzed() {
    let mut agent = Agent::start("recordings", &[]);
    let first = agent.call("download_recordings", json!({})).unwrap();
    let list = first["recordings"].as_array().unwrap();
    assert!(!list.is_empty());
    for r in list {
        assert_eq!(r["new"], true);
        let text = std::fs::read_to_string(Path::new(r["path"].as_str().unwrap())).unwrap();
        assert_eq!(text.lines().count() as u64, r["readings"].as_u64().unwrap() + 1);
        let a = agent.call("analyze_levels", json!({"recording": r["recording"]})).unwrap();
        for field in ["leq_db", "min_db", "max_db", "readings", "weighting"] {
            assert_eq!(a[field], r[field], "{field}");
        }
    }
    let again = agent.call("download_recordings", json!({})).unwrap();
    assert!(again["recordings"].as_array().unwrap().iter().all(|r| r["new"] == false));
    assert_eq!(std::fs::read_dir(&agent.folder).unwrap().count(), list.len());

    for name in ["/etc/passwd", "../../etc/passwd", "missing.csv", ""] {
        assert!(agent.call("analyze_levels", json!({"recording": name})).is_err(), "{name}");
    }
}

#[test]
fn calculates_without_the_meter() {
    let mut agent = Agent::start("maths", &[]);
    let input = json!({"levels_db": [60, 80], "interval_s": 2, "above_db": 70, "weighting": "A"});
    let r = agent.call("analyze_levels", input).unwrap();
    assert_eq!((&r["leq_db"], &r["readings"]), (&json!(77.0), &json!(2)));
    assert_eq!(r["seconds_above"]["seconds"], 2.0);
    assert!(agent.call("analyze_levels", json!({"levels_db": [60], "above_db": 5})).is_err());
    assert!(agent.call("analyze_levels", json!({"levels_db": vec![50; 1001]})).is_err());
    assert!(agent.call("analyze_levels", json!({})).is_err());

    let levels = json!([{"level_db": 48, "weighting": "A"}, {"level_db": 40, "weighting": "A"}]);
    let input = json!({"operation": "subtract_background", "levels": levels});
    assert_eq!(agent.call("combine_levels", input).unwrap(), json!({"level_db": 47.3}));
    let input = json!({"operation": "to_pascals", "levels": [{"level_db": 94}]});
    assert_eq!(agent.call("combine_levels", input).unwrap(), json!({"pascals": 1.0}));
}

#[test]
fn ends_when_the_agent_closes_the_connection() {
    let mut agent = Agent::start("end", &[]);
    let params = json!({"name": "measure", "arguments": {"seconds": 300}});
    agent.send(&json!({"jsonrpc": "2.0", "id": 99, "method": "tools/call", "params": params}));
    agent.input = None;
    let start = Instant::now();
    while agent.process.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}
