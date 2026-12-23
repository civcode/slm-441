# Report 0001

- **Iteration:** 0001, tier 2
- **Status:** Complete. Part A done; part B done except the odd-length recording in B1.
- **Branch:** `main`, started at `f0c7279`
- **Toolchain:** Rust 1.100.1, installed with rustup under `out/shared/rust/` (the system Cargo 1.75 is too old for this project)
- **Checks:** `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked` pass

## Findings for `docs/PROTOCOL.md`

- Reply time about 16 ms; 400 back-to-back `B3` requests, none lost or invalid; padding makes no difference.
- The level changes about every 500 ms in `fast` and every 1000 ms in `slow`.
- All five range codes and MAX hold are accepted and read back. Whether the range affects the display or the levels was not checked.
- Bytes 3 to 7 of replies look like leftovers, not data: `00` after switch-on, `FF` after a download (inferred from the traces).
- **Response `slow` does not survive switching off**; the meter came back as `fast`.
- A switched-off meter disappears from USB, although still plugged in.
- **After the meter connects, the first request can get no reply, and further writes on the same handle then time out** (see below).
- Several recordings follow each other without gaps or alignment, with one end marker after the last.

## A2: list, config, dump

`slm list` showed exactly one line. Settings at the start: A, fast, 30-130, MAX hold off, battery ok.

## A3: `probe-summary.txt`

```text
settings at the start: Flags { low_battery: false, response: Fast, max_hold: false, weighting: A, range: Range(0) }

== 1. Replies to identical requests, back to back
padding Zero: 200 requests, 0 without reply, 0 invalid; round trip ms: min 14.9 median 16.0 p95 16.0 max 16.1
padding Hash: 200 requests, 0 without reply, 0 invalid; round trip ms: min 14.9 median 16.0 p95 16.0 max 16.1

== 2. How often the level changes, and bytes 3 to 7 of the reply
Fast: 751 polls in 12 s, level changed 22 times, median time between changes 496 ms
  byte 3: 1 different values: FF
  byte 4: 1 different values: FF
  byte 5: 1 different values: FF
  byte 6: 1 different values: FF
  byte 7: 1 different values: FF
Slow: 751 polls in 12 s, level changed 12 times, median time between changes 992 ms
  byte 3: 1 different values: FF
  byte 4: 1 different values: FF
  byte 5: 1 different values: FF
  byte 6: 1 different values: FF
  byte 7: 1 different values: FF

== 3. Ranges and MAX hold
range 0: ack C4 F6 00 FF FF FF FF FF, applied: yes, meter reports range 0
range 1: ack C4 F6 40 FF FF FF FF FF, applied: yes, meter reports range 1
range 2: ack C4 F6 41 FF FF FF FF FF, applied: yes, meter reports range 2
range 3: ack C4 F6 42 FF FF FF FF FF, applied: yes, meter reports range 3
range 4: ack C4 00 43 FF FF FF FF FF, applied: yes, meter reports range 4
MAX hold: ack C4 00 44 FF FF FF FF FF, applied: yes, level never falls: NO
  levels over 5 s: [51.2, 51.2, 47.9, 48.6, 48.6, 48.6, 48.6, 48.6, 48.6, 48.6, 48.6, 48.6, 48.6, 49.9, 49.9, 50.9, 50.9, 50.9, 57.1, 57.1]

settings restored: yes

== 4. Download of recordings
reply to B5: EF 3E 40 FF FF FF FF FF after 22.9 ms, valid: yes
first block: FD 40 41 35 22 19 05 23
last block:  8E 39 E3 E8 FF FF FF FF
14 blocks in 0.32 s, 22.8 ms per block
  start 2023-05-19T22:35:41, every 1 s, 66 samples, 0 not a multiple of 0.1 dB
```

Settings after the run were the same as before. "level never falls: NO": the level dropped once (51.2 to 47.9 dB) about 0.5 s after MAX hold was switched on, and only rose afterwards.

## A4: `watch`

| Run | Readings | Shortest interval | Longest interval | Later than 1.5 intervals | Standard error |
|---|---|---|---|---|---|
| `-n 300` | 300 | 0.999 s | 1.008 s | 0 | empty |
| `-n 800 -i 0.125` | 800 | 0.119 s | 0.128 s | 0 | empty |

## A5: report descriptor

```
06 a0 ff 09 01 a1 01 09 02 a1 00 06 a1 ff 09 03 09 04 15 80 25 7f 35 00 45 ff 75 08 95 08 81 02 09 05 09 06 15 80 25 7f 35 00 45 ff 75 08 95 08 91 02 c0 c0
```

## Download traces

| Dump | Reply to `B5` | First `C4` | Second `C4` | Last but one `C4` | Last `C4` |
|---|---|---|---|---|---|
| 1 recording, 66 samples | `EF 7E 40 00 00 00 00 00` | `FD 40 41 35 22 19 05 23` | `01 3D 23 3A 3B 43 B2 30` | `3B 43 90 31 43 0A 3A 43` | `8E 39 E3 E8 FF FF FF FF` |
| 3 recordings, 158 samples | `EF 82 40 00 00 00 00 00` | `FD 40 41 35 22 19 05 23` | `01 3D 23 3A 3B 43 B2 30` | `43 18 32 23 16 32 63 04` | `FF FF FF FF FF FF FF FF` |

## Part B

**B1, odd number of samples: not done.** The Human User could not set the amount before recording. All recordings had an even count (66, 28, 64), so the filler for an unused half pair is still unobserved. The one-recording stream ended `8E 39 E3 E8 FF FF FF FF`.

**Several recordings** (requested by the Human User): 66 and 28 samples, later a third with 64. Earlier recordings stayed identical, a repeated download gave identical CSV, and JSON export had the same counts. The header of the second recording starts in the middle of a block.

**B2:** For the second recording, the display showed 28 samples at 1 s, starting 23:09:07 as in the download (first read as 23:09:05, then corrected). Samples 1, 10 and 28 were given as 52.2, 46.5 and 50.1 dB to compare; the Human User's short reply was taken to mean that they match. The meter clock is wrong (year 2023).

**B3: `slm` can read during a recording.** `watch -n 30` got 30 readings, no errors. The recording (64 samples at 1 s) covered that time. Peaks 13 s apart line up with the stored samples (68.6/68.3 and 64.2/65.4 dB), so no gap is visible there; other short peaks differ, as the two sample at different moments in `fast`.

**B4:** `slm watch` matches the display in `slow`, but not in `fast`. Probably because the level changes faster than one reading per second can follow; not tested.

**B5: no, `slow` is not kept.** Set over USB and confirmed, meter switched off and on, then `fast` was reported. `fast` was also the setting before the test.

With the meter off and plugged in:

```text
15:29:55
$ slm list
slm: no sound level meter found (USB ID 64bd:74e3). Is it switched on and connected?
exit=1
$ slm read --trace
slm: no sound level meter found (USB ID 64bd:74e3). Is it switched on and connected?
exit=1
```

## "Connection timed out"

First seen on the first `slm read` after the udev rule changed. Kernel log around that time (local time):

```
14:53:14 usb 3-4: USB disconnect, device number 10
14:53:25 usb 3-4: new full-speed USB device number 11 using xhci_hcd
```

There are no USB or HID errors, and no further disconnect until 15:29:41. A switched-off meter disconnects from USB, so **auto off did not cause it**.

The same error came back twice after switching the meter on. Trace with the original retry behaviour plus retrying timed-out writes, which did not help:

```text
15:33:21
    0.001 -> B3 00 00 00 00 00 00 00
    0.404 -> B3 23 23 23 23 23 23 23
    5.493 -> B3 00 00 00 00 00 00 00
   10.613 -> B3 23 23 23 23 23 23 23
   15.734 -> B3 00 00 00 00 00 00 00
slm: connection to the meter lost: Connection timed out (os error 110)
exit=1
15:33:42
```

A new run a few seconds later worked. With the device reopened after a timed-out write:

```text
15:34:41
    0.001 -> B3 00 00 00 00 00 00 00
    0.407 -> B3 23 23 23 23 23 23 23
    5.573 -> B3 00 00 00 00 00 00 00
    5.584 <- 01 8D 40 00 00 00 00 00
weighting  A
response   fast
range      30-130
max hold   off
battery    ok
exit=0
15:34:47
```

The first failure was not traced; that it has the same cause is inferred. It happened about a minute after connecting, so the trigger seems to be the first use after connecting rather than the time since switch-on.

## Defects found and fixed

1. **The first command after the meter connects could fail.** A write timeout now counts as one failed attempt, and the HID device is reopened (`hid.rs`, `meter.rs`, with a test for the retry). Confirmed once on the real meter; the command then takes about 6 s. The reopening itself has no automated test.
2. **The `slm` crate did not inherit the workspace lints**, so `unsafe_code = "forbid"` did not apply to it (`crates/slm/Cargo.toml`).
3. **README:** the udev rule's `uaccess` only covers the user at the local screen. Added a note about `GROUP="plugdev"` (that variant not tested).

## Notes

- For step 2: `fast` returns after every switch-off, so a service reading once per second has to set `slow` again after each reconnect.
- Also for step 2: the 6 s start delay could perhaps be shortened by reopening after the first unanswered request (not tested).
- `slm watch` reconnecting after a switch-off was not tested on the real meter.
- No recordings were deleted by the agent. Run files are in `out/handoff-0001/`.
- At the end: settings as at the start, one line from `slm list`, no process left running, no USB or HID errors in the kernel log.
