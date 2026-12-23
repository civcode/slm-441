# Report 0004

- **Iteration:** 0004; **tier:** 2; **status:** complete
- **Base:** `d6b564f208efc8f0fe5822baf2203bd2cee10832` on `main`
- **pi:** 1.11.0

The first attempt was blocked by the sandbox hiding `/dev/hidraw1`; on retry with the sandbox off the release binary accessed the real meter. The installed `~/.cargo/bin/slm` was not replaced. Only the four permitted meter commands were used. No recordings were deleted.

## Build and checks

Rust 1.100.1, the existing toolchain in `out/shared/rust`: `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `scripts/build-web.sh`, and `cargo build --release --locked -p slm` all passed. Tests below used `target/release/slm`, with a persistent MCP JSON-RPC client. Raw results and CSV files are in the local, ignored `out/handoff-0004/` directory.

## Without the service

- All 30 sequential `get_level` calls succeeded. Times in ms, in order: 72.5, 71.3, 71.9, 72.0, 72.2, 71.8, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.1, 71.9, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.1, 71.9, 72.0, 72.0, 72.0, 72.0. Minimum 71.3, median 72.0, maximum 72.5 ms.
- `measure` fast: 10 s gave 20 readings at 0.5 s, Leq 57.4 dB(A); 60 s gave 120 at 0.5 s, Leq 52.1 dB(A), with progress every 5 s. Slow: 10 s gave 10 readings at 1 s, Leq 48.8 dB(C). C/slow and restoration to A/fast were confirmed with `get_settings`.
- Four recordings, 210 samples total, downloaded to four new files; all four reported `new: false` on the second download. All 66 samples of the first file matched `slm dump --format json`; analysis matched its download summary: 66 readings, A, Leq 48.7, min 32.2, max 61.5 dB. The meter's recording clock is not the computer clock.
- Cancelled a 60 s `measure` after 3 s; the next `get_level` took 75 ms.

### Overlapping measurements and CPU load

32 workers, one per CPU in the process affinity, ran from 21:56:45.079 to 21:57:15.113 local time. Each phase was measured separately, with an overlapping whole-run measurement:

| Phase | Started–ended (local, +01:00) | Duration | Readings | Leq dB(A) |
|---|---|---:|---:|---:|
| Idle 1 | 21:56:25.010–21:56:45.052 | 20.0 s | 40 | 33.1 |
| Load | 21:56:45.066–21:57:15.113 | 30.0 s | 60 | 44.1 |
| Idle 2 | 21:57:15.129–21:57:35.150 | 20.0 s | 40 | 50.8 |
| Whole | 21:56:24.978–21:57:35.150 | 70.2 s | 141 | 46.6 |

Load boundaries agreed within 14 ms of the phase timestamps. CSV first/last timestamps lay within each reported span; intervals across the four files ranged from 0.495 to 0.504 s, with no gaps over one second or reported missing seconds. Levels are all sounds at the meter, not necessarily fan noise.

During the run, `get_level` worked; `set_settings` was refused with the running links; `slm read` was refused with “the meter is in use by another slm program”, then succeeded after stopping. Resources listed both running files as such, and reading the whole-run resource returned exactly the CSV content. A one-minute limit ended itself at 60.0 s with 120 readings and `ended_by: time limit`. Closing a session during a measurement exited normally, kept the file, and freed the meter. An immediate stop from a new session was refused by the documented recent-file guard; after the grace period it returned `ended_by: earlier` and the saved readings.

## With the service

A temporary foreground `slm serve` with a separate data folder was stopped after testing; no permanent service was installed. Once connected, `get_level`, a 10 s measurement (20 readings, 0.5 s), C/slow settings and A/fast restoration, and recording download worked. Two separate MCP sessions started overlapping measurements: each returned 11 readings in 5 s, with matching statistics. `/v1/events` included `started`, `connected`, settings and import events. A first request immediately after service startup returned “no sound level meter connected” before the first connection; waiting for connected status resolved it.

## Range

Ten A/fast readings (dB) in each range, in order:

- 30–130: 38.7, 38.0, 38.9, 38.7, 38.4, 38.3, 38.2, 38.2, 38.2, 38.4.
- 80–130: 38.3, 37.6, 38.7, 37.7, 47.6, 47.3, 42.8, 47.3, 35.0, 35.6.
- 30–130 again: 35.3, 34.9, 40.1, 34.6, 50.5, 41.4, 37.1, 43.5, 40.5, 37.0.

Below-80 values still arrived and were not clipped to 80; the initial values were comparable across the switch. Because sound varied and readings were not simultaneous, exact equality or behavior of other codes was not established. Updated section 5 and open question 1 in `docs/PROTOCOL.md` accordingly. Final settings were A, fast, 30–130, MAX off, battery normal, as initially observed.

## Human-assisted tests and defects

The Human User subsequently joined and pointed out: “you are 'in' pi, so i guess you can ask the mcp”. In pi 1.11.0, the connected installed MCP returned 39.5 dB(A); a five-second CPU benchmark measured across 11.1 s returned 39.4 dB(A) Leq and a file link. The link identified the absolute CSV path, and all four meter recordings were downloaded and listed. The user asked “can you determine the absolute path of the recording”; the path was available in the tool's resource description and result. No other user observations were provided.

During a background measurement the user switched the meter off and back on. The 95.3 s result reported 16.6 missing seconds; the CSV shows a 17.111 s gap between adjacent readings, followed by 18 readings. During a separate 20 s foreground measurement the user switched it off; the call returned an interrupted/disconnected error and no value after 8.1 s. After power-on, `get_level` returned 39.0 dB(A). Final settings were A, fast, 30–130, MAX off, battery normal.

No program defects were found or fixed; the recent-file guard and service startup behavior above are noted for users of the interface.
