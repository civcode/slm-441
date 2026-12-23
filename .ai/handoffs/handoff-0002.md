# Handoff 0002

## Tier
2

## Objective
Bring up the background service and the web interface on the workstation with the real meter, and show that it measures without gaps and recovers from a meter that was switched off.

**First rule: send only the commands `B3`, `56`, `B5` and `C4` to the meter.** The program cannot send anything else.

## Context
- Report 0001 is worked into the code and `docs/PROTOCOL.md`.
- New: `slm-api` (messages), `slm-core` (measurement, SQLite), `slm serve` (HTTP, WebSocket, `/metrics`), the web interface, and the window as a client of the service. See `docs/ARCHITECTURE.md` and `docs/API.md`.
- **Tested only with the simulated meter.** On real hardware these parts are new:
  1. After the first request without a reply, the device is reopened at once (`Meter::request`, `HidTransport::restart`). This should cut the start after switch-on from about 6 s to about 0.5 s.
  2. A lock file in the temporary folder keeps a second program away from the meter (`slm-device/src/lock.rs`).
  3. After a reconnect, the service restores weighting, response and range (`slm-core/src/hub.rs`).
- Downloads allowed for this turn: Rust target `wasm32-unknown-unknown`, `wasm-bindgen-cli` in the version `scripts/build-web.sh` asks for, and crates. Keep tools under `out/shared/` as before.

## Tasks

### A. Without anyone at the meter
1. Run the project checks. Build the web interface with `scripts/build-web.sh`, then `slm` in release mode.
2. Start `slm serve --response slow --data out/handoff-0002/data` and let it run for 8 minutes. Meanwhile check every request in `docs/API.md` with `curl`, and run `slm read`, `slm watch -n 5`, `slm config --response fast`, then back to `slow`, and `slm dump`. All of them must work next to the running service.
3. From the database or `/v1/samples`: number of readings, longest interval, and gaps. A gap during `slm dump` is expected.
4. While the service runs, `slm read --device /dev/hidrawN` must be refused with "in use by another slm program".
5. Stop the service with Ctrl+C or SIGTERM, start it again with the same data folder, and check that old readings are still there and new ones follow.

### B. With the Human User
Ask once whether the Human User has time now. If not, skip B and list it as not done.
1. With the service running, the Human User opens `ssh -L 4410:localhost:4410 USER@WORKSTATION` and then `http://localhost:4410`. Does the page load, does the level follow the display, do A/C, Fast/Slow, "Load from meter" and "Save as CSV" work?
2. The Human User switches the meter off, waits 20 seconds and switches it on again. How long after switch-on does the first new reading arrive, is `slow` restored, and do `/v1/events` and the page show the interruption?
3. Repeat step 2 without the service, with `slm read --trace` right after switch-on. Keep the trace.
4. Ask whether the Human User wants the service to run permanently. Only if yes, install `slm` and `packaging/linux/slm.service` as described in the README and check it with `systemctl --user status slm`.

## Constraints
- Fix defects you find. Do not change the HTTP interface, the database schema or the crate boundaries; report such needs instead.
- Do not install a permanent service without the Human User's yes.
- Delete no recordings from the meter.

## Completion Criteria
Part A has a result for every task, part B is done or listed as skipped, all project checks pass, and the meter has its previous settings unless the permanent service is installed.

## Reporting
- Build problems and what they needed, so the README can be corrected
- Readings, longest interval and gaps of the 8 minute run
- The trace of the first request after switch-on, and the times of B2
- Whether every request of `docs/API.md` behaved as described
- Observations of the Human User about the web interface, in their words
- Defects found and fixed
