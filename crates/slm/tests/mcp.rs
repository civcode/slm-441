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
        let _ = std::fs::remove_dir_all(&folder);
        Self::again(folder, args)
    }

    /// A session with files from an earlier one.
    fn again(folder: PathBuf, args: &[&str]) -> Self {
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

    fn resources(&mut self) -> Vec<Value> {
        let answer = self.request("resources/list", json!({}));
        answer["result"]["resources"].as_array().unwrap().clone()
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
        "start_measurement",
        "stop_measurement",
    ];
    assert_eq!(tools, expected);
    assert!(agent.call("set_settings", json!({"weighting": "C"})).is_err());
    assert_eq!(agent.call("get_settings", json!({})).unwrap()["can_be_changed"], false);

    let mut agent = Agent::start("control", &["--allow-control"]);
    assert_eq!(agent.tools().len(), 9);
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
        assert_eq!((&r["new"], &r["clock"]), (&json!(true), &json!("meter")));
        let text = std::fs::read_to_string(Path::new(r["path"].as_str().unwrap())).unwrap();
        assert_eq!(text.lines().count() as u64, r["readings"].as_u64().unwrap() + 1);
        let a = agent.call("analyze_levels", json!({"link": r["link"]})).unwrap();
        for field in ["leq_db", "min_db", "max_db", "readings", "weighting"] {
            assert_eq!(a[field], r[field], "{field}");
        }
        let answer = agent.request("resources/read", json!({"uri": r["link"]}));
        assert_eq!(answer["result"]["contents"][0]["text"], text);
        assert!(agent.call("stop_measurement", json!({"link": r["link"]})).is_err());
    }
    let again = agent.call("download_recordings", json!({})).unwrap();
    assert!(again["recordings"].as_array().unwrap().iter().all(|r| r["new"] == false));
    assert_eq!(agent.resources().len(), list.len());

    for link in ["/etc/passwd", "slm://recordings/../../etc/passwd", "missing", ""] {
        assert!(agent.call("analyze_levels", json!({"link": link})).is_err(), "{link}");
        let answer = agent.request("resources/read", json!({"uri": link}));
        assert!(answer["error"].is_object(), "{link}");
    }
}

#[test]
fn measurements_overlap_and_do_not_block_other_requests() {
    let mut agent = Agent::start("overlap", &["--allow-control"]);
    let whole = agent.call("start_measurement", json!({})).unwrap();
    let limit = |v: &Value| v["ends_at_latest"].as_str().unwrap()[11..23].to_owned();
    // 24 hours later at the same time, except when the clocks change
    assert_eq!(limit(&whole)[3..], whole["started"].as_str().unwrap()[14..23]);
    std::thread::sleep(Duration::from_millis(1100));
    let part = agent.call("start_measurement", json!({"max_minutes": 5})).unwrap();
    assert_ne!(whole["link"], part["link"]);

    let resources = agent.resources();
    let descriptions: Vec<_> =
        resources.iter().map(|r| r["description"].as_str().unwrap()).collect();
    assert_eq!(resources.len(), 2);
    assert!(descriptions.iter().all(|d| d.ends_with(".csv (still running)")), "{descriptions:?}");

    assert!(agent.call("get_level", json!({})).is_ok());
    assert_eq!(agent.call("measure", json!({"seconds": 1})).unwrap()["readings"], 2);
    let e = agent.call("set_settings", json!({"weighting": "C"})).unwrap_err();
    assert!(e.contains(whole["link"].as_str().unwrap()), "{e}");

    let stop = |agent: &mut Agent, started: &Value| {
        agent.call("stop_measurement", json!({"link": started["link"], "above_db": 0})).unwrap()
    };
    let part = stop(&mut agent, &part);
    let whole = stop(&mut agent, &whole);
    let readings = |v: &Value| v["statistics"]["readings"].as_u64().unwrap();
    assert!((2..=4).contains(&readings(&part)), "{part}");
    assert!((4..=7).contains(&readings(&whole)) && readings(&whole) > readings(&part), "{whole}");
    for m in [&part, &whole] {
        assert_eq!(m["ended_by"], "request");
        assert!(m["statistics"]["missing_seconds"].is_null(), "{m}");
        let text = std::fs::read_to_string(m["path"].as_str().unwrap()).unwrap();
        assert_eq!(text.lines().count() as u64, readings(m) + 1);
    }
    assert_eq!(stop(&mut agent, &whole), whole); // a second time
    assert!(agent.call("set_settings", json!({"weighting": "C"})).is_ok());
    assert!(!agent.resources()[0]["description"].as_str().unwrap().contains("running"));
}

#[test]
fn start_and_stop_return_links() {
    let mut agent = Agent::start("links", &[]);
    let params = json!({"name": "start_measurement", "arguments": {}});
    let answer = agent.request("tools/call", params);
    let result = &answer["result"];
    let content = result["content"].as_array().unwrap();
    assert_eq!(
        (&content[0]["type"], &content[1]["type"]),
        (&json!("text"), &json!("resource_link"))
    );
    assert_eq!(content[1]["uri"], result["structuredContent"]["link"]);
    assert_eq!(
        serde_json::from_str::<Value>(content[0]["text"].as_str().unwrap()).unwrap(),
        result["structuredContent"]
    );
    for minutes in [0, 1441] {
        assert!(agent.call("start_measurement", json!({"max_minutes": minutes})).is_err());
    }
    for _ in 1..10 {
        agent.call("start_measurement", json!({})).unwrap();
    }
    assert!(agent.call("start_measurement", json!({})).unwrap_err().contains("10 measurements"));
}

#[test]
fn a_measurement_from_an_earlier_session_can_still_be_read() {
    let mut agent = Agent::start("earlier", &[]);
    let link = agent.call("start_measurement", json!({})).unwrap()["link"].clone();
    std::thread::sleep(Duration::from_millis(700));
    let folder = agent.folder.clone();
    let _ = agent.process.kill(); // a crash
    let _ = agent.process.wait();

    let mut agent = Agent::again(folder.clone(), &[]);
    // could still be running in another session
    let e = agent.call("stop_measurement", json!({"link": link})).unwrap_err();
    assert!(e.contains("another session"), "{e}");
    assert!(
        agent.call("analyze_levels", json!({"link": link})).unwrap()["readings"].as_u64()
            >= Some(2)
    );

    let old = "time,level_db,weighting,response,max_hold\n\
               2026-01-01T10:00:00.000+01:00,50.0,A,slow,false\n\
               2026-01-01T10:00:01.000+01:00,60.0,A,slow,false\n\
               2026-01-01T10:00:09.000+01:00,60.0,C,slow,false\n";
    std::fs::write(folder.join("measurement-old.csv"), old).unwrap();
    let link = "slm://recordings/measurement-old";
    let r = agent.call("stop_measurement", json!({"link": link})).unwrap();
    assert_eq!((&r["ended_by"], &r["seconds"]), (&json!("earlier"), &json!(9.0)));
    assert!(r["statistics"].is_null() && r["problem"].as_str().unwrap().contains("weighting"));
    let r = agent.call("analyze_levels", json!({"link": link, "weighting": "A"})).unwrap();
    assert_eq!((&r["leq_db"], &r["readings"]), (&json!(57.4), &json!(2)));
}

#[test]
fn long_calls_report_progress() {
    let mut agent = Agent::start("progress", &[]);
    agent.send(&json!({"jsonrpc": "2.0", "id": 50, "method": "tools/call", "params": {
        "name": "measure", "arguments": {"seconds": 6}, "_meta": {"progressToken": "p"},
    }}));
    let message = agent.receive();
    assert_eq!(message["method"], "notifications/progress");
    assert_eq!(
        (&message["params"]["progressToken"], &message["params"]["progress"]),
        (&json!("p"), &json!(5.0))
    );
    assert_eq!(agent.receive()["id"], 50);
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
