# Handoff 0004

## Tier
2

## Objective
Show that the MCP server, including measurements in the background, works with the real meter, with and without the service, and settle whether the measuring range changes the measurement.

**First rule: send only the commands `B3`, `56`, `B5` and `C4` to the meter.** The program cannot send anything else.

## Context
- Replaces handoff 0003, which was cancelled before it started.
- `slm mcp` has nine tools. Scope and rules: "MCP server" in `docs/ARCHITECTURE.md`. Setup and tools: "AI agents" in `README.md`. Code: `crates/slm/src/mcp.rs` (tools), `crates/slm/src/mcp/worker.rs` (access to the meter, measurements in the background), `crates/slm/src/mcp/files.rs` (files, statistics). Tests: `crates/slm/tests/mcp.rs`.
- Report 0002 is worked in: the tab is called "Recordings on the meter", the range selector is gone from the interface (a button to return to 30-130 dB appears only if another range is set), and the service logs a `started` event.
- **Tested only with the simulated meter**, by the tests and the official Python client. New on real hardware:
  1. Without a service, every tool call opens the meter and closes it again. So far each program opened it once.
  2. Measurements read every 0.5 s in `fast` and every second in `slow`, also while other requests are answered.
  3. After the meter was away, a measurement in the background opens it again and continues.
- The Human User has built `chat/start-stop` by hand and connected it to the pi coding agent on the workstation, as `~/.cargo/bin/slm`. That branch is now part of `main`. The working directory may still be on the branch: switch to `main`. Do not replace the installed program; use your own build in `target/release`.
- pi uses the meter only during a request or a measurement. If the meter is unexpectedly in use, ask the Human User instead of ending the other program.
- Rust 1.95 or newer is needed. The one from the distribution (1.75) is too old.
- Downloads allowed for this turn: crates, and the Python package `mcp` in a virtual environment under `out/shared/`.

## Tasks

### A. Without anyone at the meter
1. Run the project checks, build the web interface and the release version.
2. Without a service, keep one session of an MCP client open to `slm mcp --allow-control --recordings out/handoff-0004/recordings`:
   - `get_level` 30 times in a row: all succeed; note the shortest, median and longest time.
   - `measure` for 10 and 60 seconds in `fast`, and for 10 seconds in `slow`: about 20, 120 and 10 readings. The call of 60 seconds sends progress messages.
   - `set_settings` to C and slow, then back. `get_settings` confirms both.
   - `download_recordings` twice: the first call creates one file per recording, the second reports `new: false` for each. Compare one file with `slm dump`.
   - `analyze_levels` with the link of a recording gives the same values as the summary of the download.
   - Cancel a `measure` of 60 seconds after a few seconds: the next `get_level` answers at once.
3. Measurements in the background, in the same session. Use a load on all processor cores as a stand-in for a benchmark: about 20 s idle, 30 s load, 20 s idle.
   - One measurement for the whole run, one for each of the three parts. They overlap.
   - Statistics, `started`, `ended` and the times in the files agree with each other and with the times of the load. No missing seconds. Report the levels of the three parts; a difference is not required, because the meter may be far from the fan.
   - Meanwhile, `get_level` works, `set_settings` is refused, and `slm read` in another process is refused with "in use by another slm program". After the last stop, `slm read` works.
   - The list of resources shows running measurements as such. Reading a resource returns the content of the file.
   - A measurement with `max_minutes: 1` ends by itself; stopping it afterwards reports `time limit` and about 60 seconds.
   - End the session during a measurement: the program exits, the file is kept, and the meter is free again. In a new session, `stop_measurement` reports `earlier`.
4. While `slm serve` runs, repeat `get_level`, `measure` for 10 seconds, `set_settings`, `download_recordings`, and two overlapping measurements from two separate sessions. `/v1/events` must show a `started` event.
5. Range: in a quiet moment, read about 10 levels in the ranges 30-130, 80-130 and 30-130 again (`slm config --range`). Do levels below 80 dB still arrive unchanged in 80-130? Correct open question 1 and the notes in section 5 of `docs/PROTOCOL.md`.

### B. With the Human User
Ask once whether the Human User has time now. If not, skip B and list it as not done. If you changed the program in part A, first ask the Human User to install the new version (`cargo install --locked --path crates/slm`) and to reload pi.
1. In pi, the Human User asks "How loud is it now?", "Start a sound measurement, run this benchmark, then stop it" with any command, "Which file is behind that link?" and "Download all recordings and list them". Note what worked and what was confusing.
2. The Human User starts a measurement in pi, switches the meter off for about 10 seconds and on again, waits a few seconds, and stops the measurement. The result shows the missing seconds, and there are readings after the break.
3. The Human User switches the meter off during a `measure` of 20 seconds: the tool returns an error, no value. After switching it on, `get_level` works again.

## Constraints
- Fix defects you find. Do not add, remove or rename tools, and do not change the HTTP interface or the database schema; report such needs instead.
- Delete no recordings from the meter, and no files of the Human User.
- Do not install a permanent service.

## Completion Criteria
Part A has a result for every task, part B is done or listed as skipped, all project checks pass, and the meter has its previous settings, including the range 30-130.

## Reporting
- Times of the 30 calls, readings and intervals of the measurements
- Levels of the three parts of the run, and how well the times agree
- Result of the range test with the levels
- Observations of the Human User in their words, and the version of pi
- Defects found and fixed
