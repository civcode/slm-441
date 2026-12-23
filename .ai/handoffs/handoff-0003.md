# Handoff 0003

## Tier
2

## Objective
Show that the MCP server works with the real meter, with and without the service, and settle whether the measuring range changes the measurement.

**First rule: send only the commands `B3`, `56`, `B5` and `C4` to the meter.** The program cannot send anything else.

## Context
- Report 0002 is worked in: the tab is now called "Recordings on the meter", the range selector is gone from the interface (a button to return to 30-130 dB appears only if another range is set), and the service logs a `started` event.
- New: `slm mcp` (`crates/slm/src/mcp.rs`), the mathematics (`crates/slm-api/src/analysis.rs`), and tests that talk to the server over standard input and output (`crates/slm/tests/mcp.rs`). Scope and rules: "MCP server" in `docs/ARCHITECTURE.md`. Setup and tools: "AI agents" in `README.md`.
- **Tested only with the simulated meter**, through the tests and the official Python client. New on real hardware:
  1. Without a service, every tool call opens the meter and closes it again. So far each program opened it once.
  2. `measure` reads every 0.5 s in `fast` and every second in `slow` for the requested time.
- Downloads allowed for this turn: crates, and the Python package `mcp` in a virtual environment under `out/shared/`.

## Tasks

### A. Without anyone at the meter
1. Run the project checks, build the web interface and the release version.
2. Without a service, connect an MCP client to `slm mcp --allow-control --recordings out/handoff-0003/recordings`:
   - `get_level` 30 times in a row: all succeed; note the shortest, median and longest time.
   - `measure` for 10 and 60 seconds in `fast`, and for 10 seconds in `slow`: the number of readings is as expected (about 20, 120 and 10).
   - `set_settings` to C and slow, then back. `get_settings` confirms both.
   - `download_recordings` twice: the first call creates one file per recording, the second reports `new: false` for each. Compare one file with `slm dump`.
   - `analyze_levels` with one of the files gives the same values as the summary of the download.
   - Between two calls, `slm read` in another terminal works. During a `measure`, it is refused with "in use by another slm program".
   - Cancel a `measure` of 60 seconds after a few seconds: the next `get_level` answers at once.
3. Repeat `get_level`, `measure` for 10 seconds, `set_settings` and `download_recordings` while `slm serve` runs. `/v1/events` must show a `started` event.
4. Range: in a quiet moment, read about 10 levels in the ranges 30-130, 80-130 and 30-130 again (`slm config --range`). Do levels below 80 dB still arrive unchanged in 80-130? Correct open question 1 and the notes in section 5 of `docs/PROTOCOL.md`.

### B. With the Human User
Ask once whether the Human User has time now. If not, skip B and list it as not done.
1. Ask which agent the Human User wants to use the meter with, and on which computer. Give them the matching configuration, for example with `ssh` as in the README. Change the configuration of an agent only with their yes.
2. The Human User asks that agent "How loud is it now?", "Measure for 10 seconds" and "Download all recordings and file them". Note what worked and what was confusing.
3. The Human User switches the meter off during a `measure` of 20 seconds: the tool returns an error, no value. After switching it on, `get_level` works again.

## Constraints
- Fix defects you find. Do not add, remove or rename tools, and do not change the HTTP interface or the database schema; report such needs instead.
- Delete no recordings from the meter.
- Do not install a permanent service.

## Completion Criteria
Part A has a result for every task, part B is done or listed as skipped, all project checks pass, and the meter has its previous settings, including the range 30-130.

## Reporting
- Times of the 30 calls, readings and intervals of the measurements
- Result of the range test with the levels
- Observations of the Human User in their words, and the agent they used
- Defects found and fixed
