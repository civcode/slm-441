# Handoff 0001

## Tier
2

## Objective
Establish how the real SLM-441 behaves where the protocol specification is still uncertain, and confirm the latest changes on hardware. The results decide the timing and scheduling of the background service (step 2).

**First rule: send only the commands `B3`, `56`, `B5` and `C4`.** The tools below cannot send anything else.

## Context
- All `slm` commands already work on the real meter at commit `d767e91`.
- New since then and tested only with the simulated meter: `slm list` shows each meter once, `--trace`, the message for an empty download, and the example `crates/slm-device/examples/probe.rs`.
- `probe` measures reply times, the update rate, ranges, MAX hold and the download. It restores the settings at the end, takes about one minute, and writes `probe-summary.txt` and `probe-raw.csv`.
- If the meter cannot be opened, the udev rule is probably missing (see README). Installing it needs root; ask the Human User.

## Tasks

### A. Without anyone at the meter
1. Build and run the project checks from `.ai/PROJECT.md`.
2. Run `slm list`, `slm config` and `slm dump --trace` on the meter. Expect exactly one line from `list`. Keep the trace.
3. Run `cargo run --release -p slm-device --example probe -- out/handoff-0001/probe`. Confirm afterwards with `slm config` that the settings are as before.
4. Run `slm watch --json -n 300` (5 minutes) and `slm watch --json -n 800 -i 0.125` (100 seconds). Check from the timestamps whether readings are missing or late, and whether anything appeared on standard error.
5. Save the report descriptor: `/sys/class/hidraw/hidrawN/device/report_descriptor`, as hex.

### B. With the Human User at the meter
Ask once whether the Human User can press a few buttons now. If not, skip B and list it as not done; that alone does not make the turn `Partial`.
1. In SET, save data, set the amount to 11 and make a recording (it stops by itself). Run `slm dump --trace`. How many samples arrive, and what are the last bytes of the stream?
2. Compare the start time and three values of that recording with "read data" on the display.
3. While a longer recording is running: does `slm read` work, and does the recording continue undisturbed?
4. Does the level from `slm watch` match the display?
5. Set `slm config --response slow`, switch the meter off and on, and check whether it still reports `slow`. Then restore the previous setting.

## Constraints
- Fix defects you find in the existing code. Do not redesign crates or change the JSON output.
- Do not edit `docs/PROTOCOL.md`; put the findings in the report.
- Delete no recordings from the meter.

## Hardware Test Budget
15 minutes, without the time for part B.

## Completion Criteria
Every task of part A has a result, part B is done or listed as skipped, the settings of the meter are restored, and all project checks pass.

## Reporting
- The complete content of `probe-summary.txt`
- For each `watch` run: number of readings, longest and shortest interval, messages on standard error
- From the `dump` traces: the reply to `B5`, the first two and the last two `C4` replies
- The report descriptor as hex
- The answers of part B
- Defects found and fixed
