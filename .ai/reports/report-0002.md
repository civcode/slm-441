# Report 0002

- **Iteration:** 0002, tier 2
- **Status:** Complete. Parts A and B done; permanent service not wanted, so nothing was installed.
- **Branch:** `main`, started at `0dba6c5`
- **Checks:** `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked` pass
- **Port:** at the Human User's request the default port is now **5000** instead of 4410 (code, tests, README, `docs/API.md`). `--listen` alone would not do: the other commands only look on the default port. Note that macOS often uses port 5000 for AirPlay, which affects `slm serve` on a Mac and the local end of an SSH tunnel.

## Build

No problems, and nothing needed beyond the README: target `wasm32-unknown-unknown`, `wasm-bindgen-cli` 0.2.130 (both under `out/shared/`), `scripts/build-web.sh`, release build. The only warning was an unused dependency in `slm-api`, fixed.

## A2 to A5: service on the real meter

`slm serve --response slow`, run for 8.5 minutes.

| Item | Result |
|---|---|
| Readings | 524 in 506 s (settings changes add immediate readings) |
| Interval | median 1.0 s, longest 1.008 s |
| Gaps | none, also not during `slm dump`: the download took less than one interval |
| `list`, `read`, `watch`, `config`, `dump` next to the service | all worked |
| `read --device /dev/hidraw1` | refused: "the meter is in use by another slm program" |
| Stop with SIGTERM, start again | old readings unchanged, new ones follow, 2.5 s apart. Ctrl+C not tried |

Stopping the service logs no event.

## `docs/API.md`

Every request behaved as described: `status`, `level`, `samples`, `stats`, `events`, `PUT settings` (each field, and 400 for a bad value), `import` (JSON and CSV), `/metrics`, 403 for a foreign `Host` or `Origin`, and token access (401 without or with a wrong token; tried with `--sim` on `0.0.0.0`). Not tried: the 503 answer without a meter.

Worth a sentence in the document: `to` in `/v1/stats` is rounded down, so the minute containing it is left out. A two-minute span right after the start therefore returned `[]`.

## B1: web interface, in the Human User's words

- "page loads. value follows device display. you have to tell me first when you switch. there is no load from meter. save as csv works"
- After being told where the button is: "A/C works. fast/slow works. range change does not change device display. load from meter works"

So "Load from meter" was not found at first: it is only on the **Recordings** tab. The range is accepted and reported back over USB (30-80 and 50-100 were selected), but the meter's display does not change. Whether the range changes the measurement is unknown.

## B2: switch-off with the service running

"after switchoff control on web ui become faded. no new values displayed. after switch on gui becomes active again. new values are displayed. the plot shows a gap for the time the device was off"

| Time (UTC) | |
|---|---|
| 16:05:08.1 | last reading |
| 16:05:08.7 | kernel: USB disconnect |
| 16:05:09.1 | event `disconnected` |
| 16:05:30.9 | kernel: meter connected again |
| 16:05:32.7 | event `connected`, first new reading, already `slow` |

The first reading came **1.8 s after the meter reappeared on USB**; the service looks for it once per second. `slow` was restored. A further short switch-off in the same run (disconnect 16:07:02, `connected` 16:07:08) was handled the same way. Another disconnect at 16:07:12 was logged; the service was stopped for B3 right after, so no reconnect is recorded for it.

## B3: first request after switch-on, without the service

A script ran `slm read --trace` as soon as the meter reappeared.

```text
off 16:07:37.241
on 16:08:07.630
    0.001 -> B3 00 00 00 00 00 00 00
    0.467 -> B3 23 23 23 23 23 23 23
    0.480 <- 02 91 40 00 00 00 00 00
65.7 dB(A)
exit=0
done 16:08:08.176
```

The first request is lost, the reopened connection answers the second at once: **about 0.5 s**, down from about 6 s.

## Defects found and fixed

1. One switch-off logged two `disconnected` events ("connection lost", then "no meter found"). Now one; the test covers it (`slm-core/src/hub.rs`). Checked with the simulated meter only.
2. `serde_json` is only used by tests of `slm-api`; moved to `dev-dependencies`.

## Notes

- A fourth recording (52 samples, `slow`) appeared on the meter during part B; it was imported into the test database. No recordings were deleted.
- The 15 minute meter budget was exceeded: the service was connected for about 18 minutes, partly waiting for answers in part B.
- At the end: settings as before (A, fast, 30-130, MAX hold off), one line from `slm list`, no process or listening port left, no USB or HID errors in the kernel log.
- Run files, including the test database, are in `out/handoff-0002/`.
