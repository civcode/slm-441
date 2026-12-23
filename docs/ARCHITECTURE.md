# Architecture

`slm` turns the SLM-441 into a sensor that people, loggers and AI agents can use at the same time. Steps 1 to 3 of the [plan](#plan) exist. Step 1 works on a real meter, steps 2 and 3 were tested with the simulated meter.

## Core rules

1. **One owner.** Only one process talks to the meter at a time. Replies do not say which request they belong to, so two programs would misread each other's data.
2. **Everything else is a client.** The GUI, the MCP server and loggers use the same local API.
3. **It just works.** A program that needs data looks for a running service and starts one inside itself if there is none.

## Crates

| Crate | Job | Must not contain | State |
|---|---|---|---|
| `slm-protocol` | Encode, decode, parse recordings | USB, threads, clocks | done |
| `slm-device` | USB access, retries, simulated meter | Storage, network | done |
| `slm-api` | Messages between service and interface, averages | Anything that cannot run in a browser | done |
| `slm-core` | Continuous measurement, storage, events | HTTP, GUI | done |
| `slm-ui` | `egui` interface for desktop and browser | USB or database access | done |
| `slm` | The program: commands, HTTP service, window, later MCP | Measuring or storing by itself | MCP planned |

On Windows there will be two programs, `slm.exe` and `slm-gui.exe`, because a program is either a console or a windowed application there.

The interface always is a client of the service, over the WebSocket `/v1/stream`. The window starts a service inside itself if none is running, so other programs can use the meter while it is open.

## Service

- One thread owns the USB connection and works through a queue (`slm-core/src/hub.rs`). Everyone else sends requests and gets events. A lock file stops a second program from using the same meter.
- It reads as often as the meter has new values: every 0.5 s in `fast`, every second in `slow`.
- Downloading recordings pauses live readings.
- Being unplugged is a normal state, not an error. The settings are restored after a reconnect, except MAX hold.
- The meter has no serial number, so two meters can only be told apart by their USB port.

## Data (SQLite)

The tables are described in `slm-core/src/store.rs`.

- **Never average decibels directly.** Use `Leq = 10 * log10(mean(10^(L/10)))`. The table `minutes` stores sums of energy, which can be added, so longer averages stay exact.
- **Weighting is stored with every value.** It can change at any time.
- **Gaps stay gaps**, never 0 dB. Events explain them.
- **MAX hold is not a measurement.** Such readings are stored but not averaged.
- **Known recordings are skipped.** The meter always sends its whole memory.
- **Single readings are kept for 90 days**, minutes forever.

## Interfaces

- **HTTP:** see [API.md](API.md)
- **MCP:** `get_level`, `get_statistics`, `get_history`, `list_events`. Answers include unit, weighting and age. Changing settings needs `--allow-control`.
- **Security:** local access only by default, a token for access from other computers, and checks of the `Host` and `Origin` headers against requests from websites.

## Plan

| Step | Result | Done when |
|---|---|---|
| 1 | Protocol, device layer, CLI | The checks in the README pass on a real meter |
| 2 | Service, storage, `/metrics` | A logger records for 24 hours, including an unplug |
| 3 | Desktop and web GUI | Same screen in both |
| 4 | MCP server | An agent can answer "how loud was it last night?" |
| 5 | Packages, background start | A non-technical user can install it |

Not planned for now: MQTT, plugins, cloud services.
