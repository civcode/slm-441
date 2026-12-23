# HTTP interface

`slm serve` offers this interface at `http://localhost:5000`. The window (`slm`) does the same while it is open. All times are UTC, all levels are in dB. Never combine values with weighting A and C.

| Request | Answer |
|---|---|
| `GET /v1/level` | The current reading |
| `GET /v1/stats` | Averages, minimum and maximum |
| `GET /v1/samples` | Single readings |
| `GET /v1/events` | Service started, meter connected or disconnected, settings changed, recordings downloaded |
| `GET /v1/status` | State of the service and the meter |
| `PUT /v1/settings` | Changes settings of the meter |
| `POST /v1/import` | Downloads the recordings of the meter. `?format=csv` for a table |
| `GET /metrics` | Values for Prometheus |

Errors have a matching HTTP status and look like `{"error":"no sound level meter connected"}`. `/v1/stream` is only for the interface of `slm` and can change with every version.

## Current reading

```sh
curl http://localhost:5000/v1/level
```

```json
{"time":"2026-12-23T13:11:44.088Z","level_db":39.8,"leq_1m_db":40.2,"weighting":"A","response":"slow","max_hold":false,"range":"30-130","low_battery":false}
```

- `leq_1m_db` is the energy average of the last 60 seconds. Use it instead of averaging `level_db` yourself, since the plain mean of decibels is too low.
- While `max_hold` is `true`, `level_db` is a held maximum and not the current level.
- Without a meter, the answer is an error with status 503, never an old value.

## Stored values

`from` and `to` limit the time, for example `from=2026-12-22T21:00:00Z`.

| Request | Default time | Other parameters |
|---|---|---|
| `/v1/stats` | last hour | `step_minutes=60` gives one result per hour |
| `/v1/samples` | last 10 minutes | `limit`, default 10000, at most 200000. Returns the newest ones |
| `/v1/events` | last 24 hours | |

```sh
curl "http://localhost:5000/v1/stats?from=2026-12-22T21:00:00Z&to=2026-12-23T05:00:00Z&step_minutes=60"
```

```json
[{"start":"2026-12-22T21:00:00.000Z","weighting":"A","leq_db":38.4,"min_db":31.2,"max_db":61.0,"readings":3600}]
```

Statistics work in whole minutes: `from` and `to` are rounded down, so the minute that contains `to` is missing. They leave out readings taken with MAX hold. Single readings are deleted after 90 days, statistics are kept.

## Settings

```sh
curl -X PUT http://localhost:5000/v1/settings -d '{"weighting":"A","response":"slow"}'
```

Possible fields: `weighting` (`A`, `C`), `response` (`fast`, `slow`), `range` (`30-130`, `30-80`, `50-100`, `60-110`, `80-130`) and `max_hold` (`true`, `false`). The answer is the next reading.

## Prometheus

```yaml
scrape_configs:
  - job_name: sound
    scrape_interval: 15s
    static_configs:
      - targets: ["localhost:5000"]
```

| Metric | Meaning |
|---|---|
| `slm_up` | 1 if the meter is connected |
| `slm_leq_1m_db` | Energy average of the last 60 s, best suited for graphs |
| `slm_min_1m_db`, `slm_max_1m_db` | Minimum and maximum of the last 60 s |
| `slm_level_db` | Current level |
| `slm_battery_low` | 1 if the battery is low |

All values except `slm_up` are missing while no meter is connected.

## Access from other computers

The safest way is an SSH tunnel. It needs no further setup and is encrypted:

```sh
ssh -L 5000:localhost:5000 USER@COMPUTER
```

Then open `http://localhost:5000` on your own computer. If port 5000 is in use there, as often on macOS because of AirPlay, use `-L 5001:localhost:5000` and open port 5001. To run `slm serve` itself on such a computer, choose another port with `--listen`, but then other `slm` commands do not find the service.

Without SSH, start `slm serve --listen 0.0.0.0:5000`. Every request to `/v1` and `/metrics` then needs the token that `slm` prints at the start, as `?token=...` or as the header `Authorization: Bearer ...`. The connection is not encrypted, so use this only in a network you trust.
