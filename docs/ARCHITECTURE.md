# Architecture

`slm` turns the SLM-441 into a sensor that people, loggers and AI agents can use at the same time. Step 1 of the [plan](#plan) is done and works on a real meter; the rest is a design.

## Core rules

1. **One owner.** Only one process talks to the meter at a time. Replies do not say which request they belong to, so two programs would misread each other's data.
2. **Everything else is a client.** The GUI, the MCP server and loggers use the same local API.
3. **It just works.** A program that needs data looks for a running service and starts one inside itself if there is none.

## Crates

| Crate | Job | Must not contain | State |
|---|---|---|---|
| `slm-protocol` | Encode, decode, parse recordings | USB, threads, clocks | done |
| `slm-device` | USB access, retries, simulated meter | Storage, network | done |
| `slm` | The program: CLI, later service, MCP, window | Business logic | CLI done |
| `slm-core` | Scheduling, averages, storage, events | HTTP, GUI | planned |
| `slm-api` | Shared message types and client | Anything that cannot run in a browser | planned |
| `slm-ui` | `egui` interface for desktop and browser | Direct USB, file or database access | desktop done |

On Windows there will be two programs, `slm.exe` and `slm-gui.exe`, because a program is either a console or a windowed application there.

The interface talks to a `Backend`. Until the service exists, `crates/slm/src/gui.rs` connects it directly to the meter, so the window cannot run at the same time as `slm watch`. Later the same interface uses the service, in the window and in the browser.

## Service

- A device thread owns the USB connection and works through a queue. Downloading recordings pauses live readings, and the pause is stored as a gap.
- Being unplugged is a normal state, not an error.
- The meter has no serial number, so two meters can only be told apart by their USB port.
- Each reading goes to the database, the averages and all connected clients.

## Data (SQLite)

| Table | Content |
|---|---|
| `samples` | UTC time, level in tenths of a dB, flags, device |
| `minutes` | Count, minimum, maximum and energy sum per weighting |
| `events` | Connected, disconnected, settings changed, gap |
| `imports` | Recordings downloaded from the meter |

- **Never average decibels directly.** Use `Leq = 10 * log10(mean(10^(L/10)))`. Energy sums can be added, so longer averages stay exact.
- **Store the weighting with every value.** It can change at any time.
- **Store gaps as gaps**, never as 0 dB.
- **Skip known recordings.** The meter always sends its whole memory.

## Interfaces

- **HTTP:** `/v1/status`, `/v1/level`, `/v1/samples`, `/v1/stats`, `/v1/settings`, `/v1/imports`, `/v1/stream` for live data and `/metrics` for Prometheus
- **MCP:** `get_level`, `get_statistics`, `get_history`, `list_events`. Answers include unit, weighting and age. Changing settings needs `--allow-control`.
- **Security:** local access only by default, a token for remote access, and checks of the `Host` and `Origin` headers against requests from websites.

## Plan

| Step | Result | Done when |
|---|---|---|
| 1 | Protocol, device layer, CLI | The checks in the README pass on a real meter |
| 2 | Service, storage, `/metrics` | A logger records for 24 hours, including an unplug |
| 3 | Desktop and web GUI | Same screen in both |
| 4 | MCP server | An agent can answer "how loud was it last night?" |
| 5 | Packages, background start | A non-technical user can install it |

Not planned for now: MQTT, plugins, cloud services.
