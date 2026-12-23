//! Runs the real program against the simulated meter.

use std::process::{Command, Output};

fn slm(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slm")).args(args).output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn watch_prints_one_json_object_per_line() {
    let o = slm(&["watch", "--sim", "--json", "-n", "3", "-i", "0.125"]);
    assert!(o.status.success());
    let text = stdout(&o);
    assert_eq!(text.lines().count(), 3);
    for line in text.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(v["level_db"].as_f64().unwrap() >= 30.0);
        assert!(v["leq_1m_db"].is_f64());
        assert_eq!(v["weighting"], "A");
        assert!(v["time"].as_str().unwrap().ends_with('Z'));
    }
}

#[test]
fn config_reports_the_new_settings() {
    let o = slm(&["config", "--sim", "--weighting", "c", "--response", "slow"]);
    assert!(o.status.success());
    let text = stdout(&o);
    assert!(text.contains("weighting  C") && text.contains("response   slow"), "{text}");
}

#[test]
fn trace_shows_raw_messages_on_standard_error() {
    let o = slm(&["read", "--sim", "--trace"]);
    let log = String::from_utf8(o.stderr.clone()).unwrap();
    assert!(log.contains("-> B3 00 00 00 00 00 00 00") && log.contains("<- 0"), "{log}");
    assert_eq!(stdout(&o).lines().count(), 1);
}

#[test]
fn dump_does_not_touch_existing_files() {
    let dir = std::env::temp_dir().join(format!("slm-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.csv");
    let p = path.to_str().unwrap();

    assert!(slm(&["dump", "--sim", "-o", p]).status.success());
    let first = std::fs::read_to_string(&path).unwrap();
    assert_eq!(first.lines().count(), 95); // header and 94 samples

    assert!(!slm(&["dump", "--sim", "-o", p]).status.success());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
    assert!(slm(&["dump", "--sim", "-o", p, "--force"]).status.success());

    // a failed download leaves nothing behind
    let missing = dir.join("missing.csv");
    let o = slm(&["dump", "--device", "no-such-device", "-o", missing.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!missing.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
