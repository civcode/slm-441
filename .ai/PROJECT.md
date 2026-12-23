# Project: slm-441

> **FIRST RULE: send only the four known commands to the meter: `B3`, `56`, `B5`, `C4`.**
> Never send any other opcode and never flash its firmware. Unknown commands might erase recordings or change the calibration. In code, build requests only with `slm_protocol::Command`.

## What this is

`slm` reads, logs and configures the SLM-441 USB sound level meter (`64bd:74e3`). Later steps add a background service, a GUI and an MCP server. Read when needed: `docs/ARCHITECTURE.md` (design and plan), `docs/PROTOCOL.md` (USB protocol).

## Standing rules

- **The repository is public.** Commit no vendor files (installer, manual, decompiled code), no credentials, no personal data such as user names, host names or home paths.
- **Ask before deleting.** Recordings stored on the meter belong to the Human User.
- **Restore the settings** of the meter (weighting, response, range, MAX hold) after a test.
- **One program at a time** may use the meter. Stop your own before starting another.
- **Crate boundaries** follow the table in `docs/ARCHITECTURE.md`. `slm-protocol` has no dependencies and does no I/O.
- **No `unsafe` code.** Rust stable, current version.
- **Checks before a commit:** `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`. Use `--sim` for anything that does not need the real meter.
- **GitHub Actions** are manual only. Do not start them unless the Human User asks.

## Working environment

- Branch: `main`
- Working directory: the existing clone on the workstation, `~/workspace/slm-441`. No further clones or worktrees.
- Hardware in use: one SLM-441 over USB, Linux drivers `usbhid`, `hid-generic` and `hidraw`
- Runs on the meter need access to `/dev/hidraw*`. If a sandbox hides it, ask the Human User to allow the device or turn the sandbox off for the run.

## Storage

- Run outputs: `out/handoff-NNNN/`, shared material in `out/shared/`. `out/` is ignored by Git; delete nothing there and never run `git clean -x` or `-X`.
- Large-input location: none
- Data manifest: `.ai/DATA.md`

## Hardware tests

- Project stage: early development
- Default budget: 15 minutes of meter time per agent turn
- After each run on the meter, check that `slm list` still shows it, that no process you started is still running, and that the kernel log has no new USB or HID errors. If one of these fails, make no further hardware runs in this turn, do not force-kill anything, and report `Stopped (safety)`.
