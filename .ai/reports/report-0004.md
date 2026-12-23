# Report 0004

- **Iteration:** 0004
- **Tier:** 2
- **Status:** blocked; hardware acceptance incomplete
- **Base:** `d6b564f208efc8f0fe5822baf2203bd2cee10832` on `main`

## Build and checks

Using Rust 1.100.1 and the existing toolchain in `out/shared/rust`, `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` passed. `scripts/build-web.sh` and `cargo build --release --locked -p slm` passed. The installed `~/.cargo/bin/slm` was not replaced. No program defects were found by these checks.

## Hardware access blocker

The pi-connected SLM MCP returned a single 38.1 dB(A) reading (fast, MAX hold off), and its settings reported A, fast, 30–130 dB, MAX hold off, battery normal. This was the previously installed MCP, not the required new `target/release/slm` session, and is not acceptance of the release build.

The release build's `slm list` discovered `/dev/hidraw1` via the available device metadata, but `target/release/slm read` failed to open it: `No such file or directory`. In this execution environment neither `/dev/hidraw1` nor `/dev/bus/usb` exists. The meter is therefore inaccessible to the required release binary, even though the separately hosted pi MCP can access it. This is not an indication that the meter is in use, and no other program was stopped.

Consequently the required 30 timed calls, 10/60/10-second readings and progress/cancellation tests, downloads and dump comparison, background/load/resource/time-limit/session tests, service tests and started event, and range comparison were **not performed**. No timings, intervals, load levels or range conclusions can be reported. The range question and protocol notes remain unchanged. No settings were changed; the last observed settings are as above. No recordings were deleted.

## Human-assisted tests

Asked once whether the Human User had time; no response was available during this run. Part B was skipped, including power-cycle tests and human observations. pi version: 1.11.0.

## Follow-up

Run handoff 0004 part A from an environment exposing the real HID device to the release binary, then complete or explicitly skip part B. The completion criteria have not been met.
