# Usage Manual · Qiyang × Guangxiang Plant Engine

> Primary doc: [简体中文](USAGE.md) · English (supplement)
> **This English file is a supplementary translation. The Chinese USAGE.md is authoritative.**
>
> A day-to-day guide for deployed users. For "what is this / how to run locally", see [README](../README.md).
> Covers: feature list, reading the dashboard, API, webhook push, daily ops and troubleshooting.

---

## 1. Feature list

### 1.1 Core decision pipeline (4 pure functions, Python + Rust dual impl)
| Step | Module | What it does |
|---|---|---|
| ① Qiyang input | `drivers` | wind/rain/thunder/electricity drivers, dual grading: quantile (P75/P90/P97) + threshold |
| ② Preprocess | `preprocess` | missing-rate check / time alignment / FAO-56 ET0 / single-layer root-zone balance / GDD+vernalization / S0 degrade |
| ③ Guangxiang calibration | `gxi` | four-dim perception (light/chemical/mechanical/physical) → GXI → Alert 0–3, with hysteresis |
| ④ Decision output | `decide` | priority/time-limit, action list, work-order chain Y-F/Y-W/Y-O/Y-E/Y-S/Y-R, Songshu reversibility gate |

### 1.2 Runtime and audit
- Rust single binary `qy-runtime`: SQLite hash chain, HMAC-SHA256 signing, idempotency keys, watermark incremental fetch
- Clock-quality gate: execution commands auto-degrade when the clock is untrusted (AUTO→manual confirm→record only)
- Action state machine (11 states) + automatic command expiry (`--action-state` / `--expire-actions`)
- Cross-language golden: Python and Rust agree bit-for-bit on four hashes across three assessment days

### 1.3 Dashboard and web service
- Single-page dashboard: four-driver radar, GXI gauge, action list, 7-day trend, specialization modules, action state machine
- Plain-language first screen: three questions ("should I worry / why / what to do") + spherical quantile heatmap + tornado chart
- HTTP API + SSE stream + execution receipts + SQLite online backup

### 1.4 Specialization modules (derived views, not in hashes)
Huashu (five-phase) / Yaoliao (six-pattern) / Songshu (five-dimension decline + reversibility) / Yangzhai (static checkup).

### 1.5 Operations
One-command install / upgrade (with rollback) / download / uninstall / purge; version-upgrade interface (schema version + migration hook).

---

## 2. Reading the dashboard

Open the dashboard in a browser (default `http://<host>:8088/`):

1. **First-screen three questions**: "should I worry" = top Alert level and one-line conclusion; "why" = four-driver radar and spherical quantile heatmap; "what to do" = action list.
2. **Four-driver radar**: strength of wind/rain/thunder/electricity; the prominent one is today's dominant stressor.
3. **GXI gauge + channels**: overall growth index and per-channel health (light/chemical/mechanical/physical).
4. **Action list**: each action carries priority (P3→P0), response time limit, confirmation mode and work-order id.
5. **7-day trend**: recent trajectory of GXI and Alert.
6. **Specialization modules**: Huashu / Yaoliao / Songshu / Yangzhai cards — derived views, do not affect core decision hashes.
7. **Action state machine**: 11-state transitions and execution receipts.
8. **Replay**: `/runs/<date>/` replays a historical day's assessment.

> Alert levels: 0 normal, 1 strong, 2 abnormal, 3 extreme; priorities P3/P2/P1/P0 map to cycles/24h/4h/1h.

---

## 3. Setting up the API

### 3.1 Start the service
```bash
python -m engine.serve \
  --out /var/lib/qiyang-runtime/out \
  --db  /var/lib/qiyang-runtime/qy.sqlite \
  --runtime /opt/qiyang-runtime/bin/qy-runtime \
  --host 0.0.0.0 --port 8088 \
  --auth user:pass \            # optional Basic auth (set when exposed)
  --key  $QY_SIGN_KEY           # optional: passed to --sign-key when advancing actions/events
```
Or use systemd (`rust/deploy/qiyang-api.service`, reads `/etc/qiyang/qy.env`).

### 3.2 Endpoints
| Method | Path | Description |
|---|---|---|
| GET | `/` | latest dashboard |
| GET | `/runs/<date>/...` | replay by assessment date |
| GET | `/api/health` | health check |
| GET | `/api/runs?limit=100` | run list |
| GET | `/api/run/<id\|date>` | a run's full result.json |
| GET | `/api/action-states?run_id=N` | action states for a run (incl. DRAFT) |
| GET | `/api/receipts` | execution receipts (CMD_ACK / ACTUATOR_ON/OFF / RECEIPT) |
| GET | `/api/backup` | online backup metadata (with chain check); `?download=1` downloads .sqlite |
| GET | `/api/stream` | SSE real-time event stream |
| POST | `/api/action` | advance action state (CONFIRMED / EXECUTED / CLOSED / EXPIRED) |
| POST | `/api/exec` | append execution event (ACTUATOR_ON/OFF, CMD_ACK, CMD_ISSUED, RECEIPT) |

### 3.3 Auth
`--auth user:pass` enables Basic auth (also reads `QY_AUTH`). Requests then need `Authorization: Basic ...`; if unset, the API is open (LAN/local only).

```bash
curl -u user:pass http://HOST:8088/api/health
```

### 3.4 POST examples
Advance action state:
```bash
curl -u user:pass -X POST http://HOST:8088/api/action \
  -H 'Content-Type: application/json' \
  -d '{"run_id":4,"action_code":"GX-ACT-L01","action":"CONFIRMED","idem_key":"conf-1"}'
```
Append execution event (clock gate + idempotency + signing are on the Rust side):
```bash
curl -u user:pass -X POST http://HOST:8088/api/exec \
  -H 'Content-Type: application/json' \
  -d '{"run_id":4,"type":"ACTUATOR_ON","cmd":"OPEN_VALVE","order_id":"QY-Y-E-410-20260603-001","idem_key":"act-1"}'
```
> With `mode: "record-only"`, ACTUATOR_* is rejected even with a good clock and written as RECEIPT (dry-run).

### 3.5 SSE stream
```bash
curl -N http://HOST:8088/api/stream
```
Browsers use `EventSource('/api/stream')`; the server polls the events table and pushes new events.

---

## 4. Setting up webhook push

### 4.1 Enable
Configure via `serve.py` args or environment variables (either works):
```bash
# env vars (recommended, in /etc/qiyang/qy.env)
QY_WEBHOOK_URL=http://your-receiver/hook
QY_WEBHOOK_SECRET=<64-hex secret>
QY_WEBHOOK_POLL_S=5          # optional poll interval (s)
```
```bash
python -m engine.serve ... --webhook-url http://your-receiver/hook --webhook-secret SECRET --webhook-poll 5
```

### 4.2 What and when
A background thread polls new rows in `events` and POSTs filtered events:
- **DECISION events with Alert ≥ 2**
- **execution / state-machine events** (CMD_ACK, ACTUATOR_ON/OFF, RECEIPT, ...)

It starts with the current max rowid as cursor (**no history replay**); retries twice (1s/2s backoff), never throws.

### 4.3 Payload and signature
- `Content-Type: application/json; charset=utf-8`
- header `X-QY-Event`: event type
- header `X-QY-Signature`: `sha256=<HMAC-SHA256(secret, body) hex>`

Receiver verification (Python example):
```python
import hmac, hashlib
def verify(secret: str, raw_body: bytes, sig_header: str) -> bool:
    expect = "sha256=" + hmac.new(secret.encode(), raw_body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expect, sig_header)
```
> Always compute over the **raw request-body bytes**, not a re-serialized payload.

### 4.4 Built-in local receiver
`tools/qy_webhook_sink.py` is a minimal receiver:
```bash
python tools/qy_webhook_sink.py --host 127.0.0.1 --port 8089 --secret SECRET --log webhook_sink.jsonl
```
It verifies HMAC and writes events to JSONL for integration testing.

---

## 5. Daily operations

```bash
bash scripts/qiyang.sh version          # program version + DB schema version
bash scripts/qiyang.sh upgrade          # upgrade (backup -> install -> health-check -> rollback)
bash scripts/build.sh --list            # platform targets (ARM / x86 Windows / x86 Linux)
bash scripts/build.sh --target x86_64-linux   # build one platform binary (with sha256, to dist/)
bash scripts/qiyang.sh install          # install (offline build + systemd + timers)
bash scripts/qiyang.sh uninstall        # uninstall program (data kept by default)
bash scripts/qiyang.sh purge            # purge data (dry-run by default)

systemctl start qiyang-runtime.service # trigger one assessment manually
systemctl list-timers 'qiyang-*'        # list timers
/opt/qiyang-runtime/bin/qy-runtime --verify-only --db /var/lib/qiyang-runtime/qy.sqlite  # verify hash chain
curl -u user:pass http://HOST:8088/api/backup   # backup metadata (with chain check)
```

---

## 6. FAQ and troubleshooting

**Dashboard won't open / 401**
- 401: `--auth` is on; pass `-u user:pass` or log in via the browser prompt.
- Won't open: confirm `qiyang-api.service` is running (`systemctl status qiyang-api`), the port listens (`ss -lntp | grep 8088`), and the firewall allows it.

**Assessment not updating**
- Check timers: `systemctl list-timers 'qiyang-*'`; trigger manually: `systemctl start qiyang-runtime.service`.
- Fetch failure: Open-Meteo needs network; check outbound access, or use `--offline` with the local `data/raw/` cache.

**Chain verification fails**
- `qy-runtime --verify-only --db <db>` reports per-run problems; confirm the DB wasn't modified externally.
- Signed DBs need matching verification rules (Python `engine/backup.py` and Rust `store` are aligned).

**Webhook not arriving**
- Confirm `QY_WEBHOOK_URL` is set and the service restarted; verify the signature over raw body; check receiver logs.

**Strange behavior after upgrade**
- The upgrade script auto-rolls back to `$DATA_DIR/backups/upgrade_<timestamp>/` on failure; manual rollback = copy the backup binaries and `qy.sqlite` back and restart.
- A DB newer than the program is refused — upgrade the program, don't downgrade the DB.

**Actions not executed when clock is untrusted**
- By design: execution commands degrade to record-only when clock quality is not OK. Check chrony/PTP.

---

## 7. Sensor integration (deferred, for reference)

> Current data comes from Open-Meteo online weather; there is **no local sensor entry point**. The engine does not drive devices (no Modbus/MQTT, no `/dev`); wiring belongs in the **gateway layer**, not the engine kernel.

Reserved topology and next steps are in `06_执行闭环网关方案.md`: gateway collects sensors → maps to bundle fields → `--bundle` into assessment; after execution, writes `ACTUATOR_ON/OFF`, `CMD_ACK`, `RECEIPT` via `POST /api/exec`. A P0 dry-run scaffold exists as `tools/qy_gateway.py` (default `--mode record-only`).
