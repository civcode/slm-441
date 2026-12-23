# slm-441

`slm` reads, logs and configures the **SLM-441** USB sound level meter on Linux, Windows and macOS, without the vendor's Windows software. It has a window, a web interface, commands for scripts and loggers, and an [MCP server for AI agents](#ai-agents).

> **Status: early.** The commands, `slm serve` with its web interface and `slm mcp` were tested with a real SLM-441 on Linux, the window only with a simulated one. Windows and macOS have only been tested with a simulated meter, see [Checks with a real meter](#checks-with-a-real-meter).

## Supported meters

| Meter | Status |
|---|---|
| SLM-441 | Works on Linux |
| Benetech GT1355A | Probably the same hardware, not tested |
| GM1356, BAFX3608 | Same USB ID; live readings may work, not tested |

All of them use the USB ID `64bd:74e3`. `lsusb` may show `NATIONS N32g45xCustm HID`.

## Install

There are no ready-made downloads yet. You need Rust 1.95 or newer. The version from Linux distributions is often older (`cargo --version`); an error such as "`resolver` setting `3` is not valid" means the same. Then install the current one with [rustup](https://rustup.rs).

```sh
git clone https://github.com/civcode/slm-441
cd slm-441
cargo install --locked --path crates/slm
```

**Linux only:** allow access to the meter without root, then reconnect it.

```sh
sudo cp packaging/linux/60-slm-441.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

This rule gives access to the user at the local screen. For a computer without a screen, or over SSH, make your user the owner instead:

```sh
sed "s/TAG+=\"uaccess\"/OWNER=\"$USER\"/" packaging/linux/60-slm-441.rules | sudo tee /etc/udev/rules.d/60-slm-441.rules
sudo udevadm control --reload
```

### With the web interface

The web interface has to be built once before installing. The script says what to install if something is missing.

```sh
rustup target add wasm32-unknown-unknown
scripts/build-web.sh
cargo install --locked --path crates/slm
```

`--no-default-features` leaves out the window, for servers. The web interface stays.

## Use

Switch the meter on and connect it over USB. Add `--sim` to any command to try it without a meter.

```sh
slm                                        # open the window
slm serve                                  # measure and store all the time, with web interface
slm list                                   # connected meters
slm read                                   # 51.4 dB(A)
slm watch                                  # one reading per second
slm watch --json                           # one JSON object per line, for loggers
slm config                                 # show the settings
slm config --weighting A --response slow   # change them
slm dump -o recordings.csv                 # download recordings from the meter
slm mcp                                    # for AI agents, started by the agent
```

### Permanent measurement

`slm serve` measures all the time, stores every reading and shows it at <http://localhost:5000>. All other commands and the window then use this service, so they work at the same time. It keeps the settings of the meter, which the meter itself forgets when it is switched off.

- **From another computer:** `ssh -L 5000:localhost:5000 USER@COMPUTER`, then open <http://localhost:5000>. If port 5000 is in use on your own computer, as often on macOS, take another one: `ssh -L 5001:localhost:5000 USER@COMPUTER`
- **For loggers:** `GET /v1/level` or `/metrics` for Prometheus, see [HTTP interface](docs/API.md)
- **In the background on Linux:** see `packaging/linux/slm.service`
- **Data:** in `slm.db` (SQLite) in the data folder of the user, on Linux `~/.local/share/slm`. Expect 1 to 3 MB per day.

Turn off "auto off" in the menu of the meter. Otherwise it switches itself off, even while connected.

### AI agents

`slm mcp` lets an AI agent use the meter through the [Model Context Protocol](https://modelcontextprotocol.io). Add it to the configuration of the agent, for example `~/.pi/agent/mcp.json` for [pi](https://pi.dev):

```json
{
  "mcpServers": {
    "slm": {
      "command": "/home/YOU/.cargo/bin/slm",
      "args": ["mcp", "--allow-control", "--recordings", "/path/to/recordings"]
    }
  }
}
```

Use the full path of the program: many agents do not search in `~/.cargo/bin`, and then report "failed to spawn" or `ENOENT`. For pi, this command does the same:

```sh
pi mcp add slm -- ~/.cargo/bin/slm mcp --allow-control --recordings ~/slm-recordings
pi mcp list
```

| Tool | What it does |
|---|---|
| `get_level` | Reads the current level |
| `measure` | Measures for 1 to 300 seconds: average (Leq), minimum, maximum, percentiles, time above a level |
| `start_measurement` | Starts measuring in the background, for example while a program runs |
| `stop_measurement` | Stops it and returns the same statistics as `measure` |
| `get_settings` | Shows weighting, response, range, MAX hold and battery |
| `set_settings` | Changes weighting and response. Only with `--allow-control` |
| `download_recordings` | Saves each recording of the meter as a CSV file |
| `analyze_levels` | Statistics of a measurement, a downloaded recording or a list of levels |
| `combine_levels` | Adds sources, subtracts background noise, converts to pascals |

**Files.** Measurements and recordings are CSV files in the folder `--recordings`. Each has a link such as `slm://recordings/measurement-2026-12-23T19-40-00`, which the agent can open as an MCP resource. The description of the resource is the path of the file, so you can ask the agent which file is behind a link. Existing files are never changed, and files outside the folder cannot be read.

**Measurements in the background**

- Up to 10 can overlap, such as one for a whole benchmark and one for each phase.
- They end after 24 hours at the latest, or when the session of the agent ends. The readings until then are kept, and `stop_measurement` still returns the statistics.
- If the meter is disconnected for a while, the measurement continues afterwards and the result shows the missing time.
- Without `slm serve`, a measurement keeps the meter busy for all other programs, also for a second session of the agent. With the service, everything works at the same time.

**Times.** Measurements use the clock of the computer, with the offset from UTC. Recordings made on the meter use the clock of the meter, which cannot be read over USB and may be wrong. To compare the clocks of two computers, use the time in the answer of `get_level`.

To try it without a meter, add `"--sim"` to `args`.

### Logging

To add the sound level to a system that already records other values:

| Your logger | Use | Needs `slm serve` |
|---|---|---|
| Prometheus | `http://localhost:5000/metrics`, see [Prometheus](docs/API.md#prometheus) | yes |
| A script that asks for values | `http://localhost:5000/v1/level`, see [Current reading](docs/API.md#current-reading) | yes |
| A script that starts a program | `slm read --json` for one reading, `slm watch --json` for one line per reading | no |

- For permanent logging, run `slm serve`. Then the logger, the window and AI agents can use the meter at the same time.
- When logging about once a minute, record `leq_1m_db`, the average of the last 60 seconds. `level_db` is only the reading at that moment. `slm read --json` has the average only while `slm serve` is running.
- Without a meter, there is an error or no line, never an old value. So the log has a gap instead of a wrong number.
- Turn off "auto off" in the menu of the meter.

### Readings as JSON

```json
{"time":"2026-12-23T13:11:44.088Z","level_db":39.8,"leq_1m_db":40.2,"weighting":"A","response":"slow","max_hold":false,"range":"30-130","low_battery":false}
```

- `time` is UTC from the computer.
- `leq_1m_db` is the average of the last 60 seconds. Use it instead of averaging `level_db` yourself: decibels are logarithmic, so their plain mean is too low.
- Do not mix dB(A) and dB(C) values. The buttons on the meter can change `weighting` at any time.
- If the meter is disconnected, `slm watch` writes a message to standard error and nothing to standard output, then continues by itself. Add `--wait` to start before the meter is connected.
- When reading once per second, set the meter to `slow`. In `fast` it has two new values per second.

### Recordings from the meter

- Stop a running recording before `slm dump`, otherwise the memory looks empty.
- The times come from the clock of the meter, which can only be set in its own menu (SET, date&time). Check it before recording.

## Checks with a real meter

1. `slm list` shows the meter.
2. `slm read` shows about the same level as the display.
3. `slm config --weighting C`, then `--weighting A`: the display follows.
4. `slm watch -n 60`, and unplug the meter for a few seconds: readings continue afterwards.
5. Make a short recording on the meter, run `slm dump`, and compare it with "read data" on the display.

If something goes wrong, `--trace` shows the raw messages. Please open an issue with the results, the output of `lsusb -v -d 64bd:74e3` (Linux) and the name printed on the meter.

## Limits of the meter

Over USB, only the weighting, the response, the range and MAX hold can be changed. The clock, alarms, automatic switch-off, starting and deleting recordings are only available on the meter itself.

This is not a certified measuring instrument. The accuracy is that of the meter.

## Documentation

- [USB protocol](docs/PROTOCOL.md), complete enough for implementations in other languages
- [HTTP interface](docs/API.md) for loggers and scripts
- [Architecture and plan](docs/ARCHITECTURE.md)

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

`cargo run --release -p slm-device --example probe -- out/probe` measures how a connected meter behaves.

## Licence

Either [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option. This project is not affiliated with the manufacturer or sellers of the meter.
