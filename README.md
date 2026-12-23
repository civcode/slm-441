# slm-441

`slm` reads, logs and configures the **SLM-441** USB sound level meter on Linux, Windows and macOS, without the vendor's Windows software.

> **Status: early.** All commands work with a real SLM-441 on Linux. Windows and macOS have only been tested with a simulated meter, see [Checks with a real meter](#checks-with-a-real-meter).

## Supported meters

| Meter | Status |
|---|---|
| SLM-441 | Works on Linux |
| Benetech GT1355A | Probably the same hardware, not tested |
| GM1356, BAFX3608 | Same USB ID; live readings may work, not tested |

All of them use the USB ID `64bd:74e3`. `lsusb` may show `NATIONS N32g45xCustm HID`.

## Install

There are no ready-made downloads yet. With a current stable [Rust](https://rustup.rs) toolchain:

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

The rule gives access to the user logged in at the local screen only. For use over SSH or on a machine without a desktop, add `GROUP="plugdev"` to the rule and make sure your user is in that group.

## Use

Switch the meter on and connect it over USB. Add `--sim` to any command to try it without a meter.

```sh
slm                                        # open the window
slm list                                   # connected meters
slm read                                   # 51.4 dB(A)
slm watch                                  # one reading per second
slm watch --json                           # one JSON object per line, for loggers
slm config                                 # show the settings
slm config --weighting A --response slow   # change them
slm dump -o recordings.csv                 # download recordings from the meter
```

### Window

`slm` without a command opens a window with the live level, a chart, the settings and the recordings of the meter. CSV files are saved to your download folder. It needs a display; on a server, use the commands. A version for the browser is planned.

To build a smaller program without the window: `cargo install --locked --path crates/slm --no-default-features`

### JSON output

```json
{"time":"2026-12-23T13:11:44.088Z","level_db":39.8,"leq_1m_db":40.2,"weighting":"A","response":"fast","max_hold":false,"range":"30-130","low_battery":false}
```

- `time` is UTC from the computer.
- `leq_1m_db` is the average of the last 60 seconds. Use it instead of averaging `level_db` yourself: decibels are logarithmic, so their plain mean is too low.
- Do not mix dB(A) and dB(C) values. The buttons on the meter can change `weighting` at any time.
- If the meter is disconnected, `slm watch` writes messages to standard error and nothing to standard output, then reconnects by itself. Add `--wait` to start before the meter is connected.
- When reading once per second, set the meter to `slow`. In `fast`, short peaks between two readings are missed.

### Recordings from the meter

- Stop a running recording before `slm dump`, otherwise the memory looks empty.
- The times come from the clock of the meter, which can only be set in its own menu (SET, date&time). Check it before recording.

Only one program should use the meter at a time.

## Checks with a real meter

1. `slm list` shows the meter.
2. `slm read` shows about the same level as the display.
3. `slm config --weighting C`, then `--weighting A`: the display follows.
4. `slm watch -n 60`, and unplug the meter for a few seconds: readings continue afterwards.
5. Make a short recording on the meter, run `slm dump`, and compare it with "read data" on the display.

If something goes wrong, `--trace` shows the raw messages. Please open an issue with the results, the output of `lsusb -v -d 64bd:74e3` (Linux) and the name printed on the meter.

## Limits of the meter

Over USB, only the weighting and the response can be changed. The clock, alarms, automatic switch-off, starting and deleting recordings are only available on the meter itself. For long measurements, turn off "auto off" in its menu.

This is not a certified measuring instrument. The accuracy is that of the meter.

## Documentation

- [USB protocol](docs/PROTOCOL.md), complete enough for implementations in other languages
- [Architecture and plan](docs/ARCHITECTURE.md): service, web and desktop interface, MCP server

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

`cargo run --release -p slm-device --example probe -- out/probe` measures how a connected meter behaves.

## Licence

Either [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option. This project is not affiliated with the manufacturer or sellers of the meter.
