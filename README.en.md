# Xu-qiyang-guangxiang · Qiyang × Guangxiang Plant Engine

> [简体中文主文档](README.md) · English (supplement)
> **This English file is a supplementary translation. The Chinese README is authoritative.**

> Project: Qiyang (plant external drivers) + Guangxiang (plant four-dimensional perception) → a runnable engine.
> Status: **v0 minimal closed loop + Rust runtime working (102 Python tests + 43 Rust unit + 2 CLI + 1 golden) · plain-language dashboard with quantile heatmap and tornado chart · 4 specialization modules wired in (Huashu / Yaoliao / Songshu + Yangzhai static checkup) · A1 Songshu reversibility fully integrated into `decide` (CONTAIN halts incremental input, STOP archives only, `decision.reversibility` enters hash, golden re-frozen) · execution-closure gateway P0 dry-run scaffold · action state machine + expiry + HMAC audit + clock-degradation gate · offline reproducible.**
> Web UI: the light detailed UI is ported to the Rust runtime; the homepage is rebuilt for a lay audience — three questions ("should I worry / why / what to do"), then a spherical quantile heatmap and per-item tornado chart, with professional details below.
> Source material: the original Qiyang and Guangxiang theory documents (archived in this repo).

---

## 0. In one sentence

**The plant version of "Qiyang (external drivers) → Guangxiang (perception calibration) → decision output" is a directly executable 4-step pipeline.**
Compared with the animal version `QiyangAuto/auto_env_rs` (advisory, with an animal-ethics human gate), the plant version is **simpler in that decisions are directly executable** and **more complex in that it adds phenology / thermal time**.

It is not "another crop model": DSSAT/APSIM-style models compute "what the crop becomes" (biomass, yield); this project computes "**how strong the external drivers are**", "**how the plant feels**", and "**which valve to actuate this hour, who signs off, and how to verify afterward**" — outputting action lists and work orders with a closed execution loop and audit trail.

---

## 1. Quick start

```bash
# from the repository root
python -m engine.run                       # today (Zhengzhou winter wheat, 13:00 assessment)
python -m engine.run --date 2026-05-17     # a specific historical day (real archived data)
python -m engine.run --offline             # local cache only
python -m unittest discover -s tests -v    # acceptance tests (102)

# Rust runtime (offline bundle / online fetch / SQLite / real clock / dashboard)
cargo test --offline --manifest-path rust/Cargo.toml   # 43 unit + 2 CLI + golden
./rust/target/debug/qy-runtime --date 2026-06-03 --bundle rust/data/bundle_2026-06-03.json --out rust/out_golden --verify
./rust/target/debug/qy-runtime --fetch --date today --cache-dir rust/data/raw --bundle-out rust/data/bundle_fetched.json --clock system --db rust/data/qy_runtime.sqlite --verify
./rust/target/debug/qy-runtime --verify-only --db rust/data/qy_runtime.sqlite

# Action state machine (DRAFT → CONFIRMED → EXECUTED → CLOSED / → EXPIRED) and command expiry
./rust/target/debug/qy-runtime --action-state --db rust/data/qy_runtime.sqlite --run-id 4
./rust/target/debug/qy-runtime --action-state --db rust/data/qy_runtime.sqlite --run-id 4 --action-code GX-ACT-L01 --action CONFIRMED --action-idem-key conf-1 --sign-key KEY --clock replay --now 2026-06-03T13:10:00Z
./rust/target/debug/qy-runtime --expire-actions --db rust/data/qy_runtime.sqlite --run-id 4 --sign-key KEY --clock replay --now 2026-06-03T14:30:00Z
```

> On Windows the binary is `qy-runtime.exe`; on Linux/macOS drop the suffix. Rust dependencies are vendored in `rust/vendor/`, so `cargo test --offline` needs no network.

Artifacts land in `out/`: `dashboard.html` (dashboard) + `result.json` (full result). Three assessments are included: today 2026-12-16 (Alert 0), case 2026-05-17 (Alert 2), case 2026-06-03 (Alert 3).

### Real-time observation mode (Open-Meteo current, 15-minute granularity)

```bash
python -m engine.run --profile profiles/wheat_hangzhou.json --date today --realtime --out out/hangzhou_live
./rust/target/debug/qy-runtime --profile profiles/wheat_hangzhou.json --fetch --realtime --date today --cache-dir rust/data/raw --out out/hangzhou_rust --clock system --verify
```

---

## 1b. Platform support (three platforms)

The Rust runtime `qy-runtime` ships release binaries for three platforms — one source, one set of goldens:

| Platform | Rust target | Binary | Build environment |
|---|---|---|---|
| **x86 Linux** | `x86_64-unknown-linux-gnu` | `qy-runtime-<ver>-x86_64-linux` | Linux x86_64 host (native) or container |
| **ARM (aarch64 Linux)** | `aarch64-unknown-linux-gnu` | `qy-runtime-<ver>-aarch64-linux` | Linux host + aarch64 cross gcc + sysroot (ARM boards / ARM64 servers) |
| **x86 Windows** | `x86_64-pc-windows-msvc` (or `-gnu`) | `qy-runtime-<ver>-x86_64-windows.exe` | Windows host (MSVC), or Linux + mingw-w64 (→ windows-gnu) |

**Build** (deps vendored, fully `--offline`):
```bash
bash scripts/build.sh --list                 # list platforms / targets / environments
bash scripts/build.sh                        # auto-detect buildable targets on this host
bash scripts/build.sh --target x86_64-linux
bash scripts/build.sh --target aarch64-linux # ARM (needs cross gcc/sysroot)
bash scripts/build.sh --target x86_64-windows
```
Artifacts land in `dist/`: `qy-runtime-<version>-<platform>(.exe)` plus a `.sha256` sidecar. Binaries are not committed; build per-platform then distribute via GitHub Releases (`scripts/download.sh`).

**Run per platform**:
- **x86 Linux / ARM**: `./qy-runtime ...` (on ARM boards, place at `/opt/qiyang-runtime/bin/qy-runtime`, see `scripts/install.sh`).
- **Windows**: `qy-runtime.exe ...`.
- **Python calibration layer** (`engine/`, stdlib only) is platform-neutral.

> Cross-compile note: building Linux/ARM on Windows needs the matching cross gcc (bundled SQLite C code), so **produce Linux/ARM binaries on a Linux host** (CI or ARM build box); Windows binaries on Windows or Linux+mingw.

---

## 2. One-command operations (install / download / uninstall / purge)

All scripts live in `scripts/` and are safe by default (destructive actions require explicit confirmation).

```bash
bash scripts/qiyang.sh help                     # list all commands

# One-command install: offline build + systemd units + timers (keeps data)
sudo bash scripts/qiyang.sh install
sudo bash scripts/qiyang.sh install --arch arm64   # also cross-compile an aarch64 binary

# One-command download: fetch prebuilt binaries / bundles from GitHub Releases + sha256 check
bash scripts/qiyang.sh download --tag v0.1.0 --repo Mark-ymf/Xu-Qiyang-Guangxiang
bash scripts/qiyang.sh download --list            # list release assets

# One-command uninstall: stop services + remove program (keeps data by default)
sudo bash scripts/qiyang.sh uninstall
sudo bash scripts/qiyang.sh uninstall --purge-data   # also delete data (confirmed)

# One-command purge: thoroughly delete ALL data (dry-run by default)
bash scripts/qiyang.sh purge                        # preview only, deletes nothing
bash scripts/qiyang.sh purge --execute              # delete after interactive confirmation
```

Configurable via environment variables: `APP_DIR` (program dir), `DATA_DIR` (data dir), `BACKUP_DIR`, `SECRET_FILE`, `QY_REPO` (GitHub repo), `CARGO_BIN`. No real IPs, hostnames, or keys are embedded — secrets stay in `rust/deploy/qy.env.example` as placeholders.

### Version upgrade (reserved interface)

```bash
bash scripts/qiyang.sh version                       # program version + DB schema version
sudo bash scripts/qiyang.sh upgrade                  # backup → install → health-check → auto-rollback on failure
sudo bash scripts/qiyang.sh upgrade --from-download --repo Mark-ymf/Xu-Qiyang-Guangxiang --tag v0.2.0
```

Two layers are reserved: **ops** (`scripts/upgrade.sh` backs up the DB online via `--backup-db`, keeps the old binary, installs, then checks `qiyang-api` + `qy-runtime --verify-only`, rolling back from the checkpoint on failure); and **code** (Rust `store::SCHEMA_VERSION` + `PRAGMA user_version` with a versioned `migrate_to` hook — old v0 DBs are auto-upgraded in place, newer-than-program DBs are rejected; Python interface `python -m engine.db_version <db> [--check]`). Schema migration only changes structure and never enters any hash chain, so goldens are unaffected. Program version is `0.1.0` in both `engine/__init__.py` and `rust/Cargo.toml`.

---

## 3. Repository layout

| Path | Content |
|---|---|
| `README.md` / `README.en.md` | This file (Chinese / English) |
| `徐农分气阳.md` / `徐农分光相.md` | Source theory documents (Qiyang / Guangxiang) |
| `00_立项与范围.md` | Scope: why / what / what not / acceptance criteria (all checked) |
| `01_架构复用分析.md` | 4-step pipeline, reuse vs. new-write list with auto_env, data-structure draft |
| `02_原文要点摘录.md` | Key formulas, thresholds, grades, work orders from the source |
| `03_v0实现说明.md` | v0 implementation: how to run, code structure, per-item spec mapping, data sources, ms-level traceability, known limits |
| `engine/` | Python calibration layer: `preprocess` / `drivers` / `gxi` / `decide` / `audit` / `fetch` / `pipeline` / `dashboard` / `run` + `serve.py` (HTTP/API/SSE/backup/webhook) + `backup.py` + `specialize/` |
| `rust/` | Rust runtime: pure-function kernel + clock/audit/store/render/fetch + action state machine + vendored offline deps + systemd templates + golden regression |
| `rust/deploy/` | systemd unit templates and `qy.env.example` (placeholder secrets; real values never committed) |
| `scripts/` | One-command install / upgrade (with rollback) / download / uninstall / purge / multi-platform `build.sh` + unified `qiyang.sh` entry |
| `engine/db_version.py` | SQLite schema version interface: reads `PRAGMA user_version`, compatibility check (aligned with Rust `store::SCHEMA_VERSION`) |
| `profiles/*.json` | Crop-pack inheritance chain (global ≺ species ≺ plot): `base.json` + `wheat.json`/`rice.json` + plot packs. Parameters, weights, stages, thresholds and action library all carry provenance |
| `profiles/cities/*.json` | Multi-city flux test packs (domestic + international), for validating the realtime/hash/dashboard path only — not agronomic advice |
| `bench/` | Multi-city realtime bench: `run_bench.sh` (flock / 60s per city / 1500s per round / auto-stop outside window), `cities.tsv` |
| `bench/cases/` | **Offline test-case datasets**: captured real weather cache from production (5 multi-timezone representative cities + Zhengzhou raw/raw-rt + collected DB), reproducible offline; see `bench/cases/README.md` and `bench/run_cases.sh` |
| `tests/` | Acceptance tests (102): `test_acceptance.py` (five criteria + S0 degrade + scene filter + audit hash chain + determinism + cross-language golden + Hangzhou site + realtime + specialization + Songshu gate), `test_auth_gate.py`, `test_backup.py`, `test_webhook.py`, `test_gateway.py` |
| `tools/` | `qy_gateway.py` (execution-closure gateway P0 dry-run), `extract_warn_values.py`, `make_rice_profile.py`, `split_profiles.py`, `bench_summary.py` |
| `engine/specialize/` · `rust/src/specialize.rs` | Specialization derived layer (not in hashes): Huashu five-phase, Yaoliao six-pattern, Songshu five-dimension decline, Yangzhai static checkup; parameters in `profiles/specialize.json` |
| `engine/songshu_rev.py` · `rust/src/songshu_rev.rs` | Songshu reversibility pure function (A1): `evaluate_reversibility` (V/ΔV/W thresholds → RESCUE/CONTAIN/STOP), shared by `decide()` and `specialize/songshu` |
| `data/raw/` | Open-Meteo raw data cache (offline recomputation) |

> Note: development work logs, production backups, generated dashboard artifacts and site-specific deployment records are not published; they remain local only.

---

## 4. Core pipeline (implemented)

```
① Qiyang input     ② Preprocess          ③ Guangxiang calibration        ④ Decision output
four drivers        missing-rate check    four-dim perception (L/C/M/T)    Alert 0-3 → action library
wind/rain/thunder/ → → S0 degrade         + phenology weights → Alert      Y-S/F/W/O/E/R work orders
electricity
```

Source correspondence (Guangxiang §D.3): `E^env(t) --intake→ P(t) --K^GX→ (GXI, Alert) --attribution→ A={a1..am} --schedule/execute→ verify → close/escalate`

---

## 5. Source excerpts (quick view)

- **Four driver operators** (Qiyang §3.3):
  - wind `D_wind = c_trans·u·(e_s−e_a) + c_gas·u·(C_a−C_i) − c_mech·max(u−u_crit,0)²`
  - rain `D_rain = c_infil·P(t)·I_soil − c_waterlog·max(W_soil−W_fc,0) + c_nutri·P(t)·N_soil − c_disease·H(Φ_rain−θ_rain)·P_pathogen`
  - thunder `D_thunder = −c_heat·H(T_air−T_crit)·(T_air−T_crit) − c_cold·H(T_crit,low−T_air)·(T_crit,low−T_air) + c_Nfix·L_lightning·δ_NOx`
  - electricity `D_electric = c_photo·PAR(t)·f_LAI + c_GDD·max(T_mean−T_base,0) − c_UV·UV_excess + c_DIF·(T_day−T_night)`
- **Alert levels** (Guangxiang §D.3.4): `Alert = max(Alert_GXI, Alert_D, Alert_override)`; GXI bands ≥0.85 / 0.70–0.85 / 0.50–0.70 / <0.50 → 0/1/2/3; hysteresis: downgrade requires n=2 consecutive hits +0.02.
- **Quantile thresholds** (Qiyang §I.4.1): 0 normal below P75; 1 strong P75–P90; 2 abnormal P90–P97; 3 extreme >P97; compound trigger +1 (cap 3); sustained 2 cycles.
- **Work order types** (Qiyang §H.2): Y-S solar-term / Y-F forecast / Y-W warning / Y-O operation / Y-E emergency / Y-R review; priority P3→P0 mapped from Alert 0–3.
- **Four-dim perception** (Guangxiang §2.2): light L (PAR, R/FR, photoperiod), chemical C (VOCs, root signals, gases), mechanical M (acoustic, vibration, wind load), physical T (temperature, water, gravity, contact).

---

## 6. Relationship to QiyangAuto (no shared code)

- `QiyangAuto/auto_env_rs` is the **animal version** (livestock / barn Qiyang); this project is the **plant version**, **does not reuse its code**, only **borrows the architecture** (Reading contract, derive/decide pure functions, 0–3 levels, state machine, dashboard/SSE/webhook/flywheel patterns).
- It is a **standalone engine / standalone crate**, with no cross-contamination.

---

## 6b. Relationship to Yu Ma Fen (喻马分)

**Yu Ma Fen** (YMF) is an animal-version **formalized knowledge system** (now frozen), organized in four layers — **Body (mother framework) / Use (sixteen fascicles) / Governance (configuration governance) / File (case-file integration)**:

- **Body (mother framework)**: `00-总论` (元亨疗马集 modern veterinary philosophy) — the **four-dimension mother framework Φ₁–Φ₄**, mathematical tools and parameter clusters (Appendix J); gives the foundation only, produces no forms.
- **Use (sixteen fascicles)**: Songshu, Zhinan, Qiyang, Jiuqi, Yaoliao, Zhenjiu, Huashu, Nifu, Siliao, Yangzhai, Guangxiang, Xiangmu, Shihuo, Guanyang, Shoukou, Songming — each with one output-layer form.
- **Governance (configuration governance)**: `18-配治` (YMFCG v0.3) — L0–L4 provenance, G1–G8 eight-gate pipeline, institutional customization and the boundary for granting grade A.
- **File (integration spec)**: `17-卷宗` (v4.7.3) — assembles a case's forms into one file, enforcing V01–V30 checks, four-state disposition and cross-form edges.

**Dimensions**: **Φ₁ epistemology** (acute/change/treat) · **Φ₂ practice** (attack/supplement/regulate) · **Φ₃ ecology** (gentle/balanced/nurture) · **Φ₄ materialism** (balance/measure/optimize).

**Positioning** (per the source): YMF is a **called analysis tool** and the Skill entry point of the computational-veterinary workflow (preprocessing stage only) — **not an autonomous decision-maker**. The judgment stays with humans; it does not replace the attending veterinarian's decisions.

**Xu-nong-fen** (this project) is its **plant-version branch**:

| Aspect | Yu Ma Fen (animal, frozen) | Xu-nong-fen (plant, this project) |
|---|---|---|
| Domain | Animals / veterinary (livestock, diagnosis) | Crops / farmland (winter wheat, rice, ...) |
| Form | Knowledge system + analysis tool (human keeps the decision) | **Executable crop decision engine** (Python + Rust single binary) |
| Shared theory | Body/Use/Governance/File layers; Φ₁–Φ₄ framework; sixteen fascicles | **Same theory framework and fascicles**, parameterized for crops (phenology/thermal time, single-layer soil water balance, ...) |
| Delivery | Analysis output / forms (does not replace veterinary decisions) | **Directly executable decisions** (irrigation/ventilation), with audit closure (hash chain + signing + clock gate) |
| Code | — | **Does not reuse YMF code**; inherits only its theory framework and methodology, as an independent engine/crate |

Key points:
- **Same theory, divided domains**: Xu-nong-fen "cropifies" YMF's four-dimension framework and the **Qiyang** (Φ₁ microclimate physical driver), **Guangxiang** (Φ₃ perception-depth axis), Huashu / Yaoliao / Songshu / Yangzhai and other fascicles — this project's theoretical root. `engine/specialize/` (Huashu/Yaoliao/Songshu/Yangzhai) and `profiles/specialize.json` are the YMF-fascicle derivations.
- **Independent engineering**: YMF is a formalized knowledge system (frozen); Xu-nong-fen is a standalone runnable engine — code, data and deployment are fully independent.
- **No shared code, shared theory**: like `QiyangAuto/auto_env_rs` (the animal-version Qiyang runtime), this project **borrows architecture and theory only, not code**.

---

## 7. Status and next steps

- **Status**: v0 minimal closed loop + Rust runtime working — Python pure-function calibration layer + Open-Meteo real data + single-page dashboard + 102 acceptance tests; Rust single binary + chrony clock quality + SQLite hash chain + systemd timers + aarch64 cross-compilation. The 4-step pipeline, S0 degrade, scene filter, audit hash chain, determinism, cross-language golden, single-layer soil water balance (FAO-56 ET0), level composition/SLA, full state machine, demand declarations and warning values are all implemented.
- **Engineering closure**: action state machine + automatic command expiry (`--action-state` / `--expire-actions`, DRAFT→CONFIRMED→EXECUTED→CLOSED / →EXPIRED); HMAC-SHA256 signing/verification + idempotent execution events + clock-degradation gate + watermark incremental fetch + execution-closure gateway P0 dry-run scaffold.
- **Next steps**: (1) field action library pending agronomic review; (2) soil water is a water-balance model (FAO-56 ET0 + single-layer root-zone balance), field sensors pending; (3) GDD thresholds / stage coverage to be calibrated per cultivar; (4) real device execution receipts; (5) Y-R review-order write-back.
- **Clock semantics**: plant actions execute directly with no human confirmation, so faults must be localizable to the millisecond. Data time (hourly) / decision time (replayable) / execution-chain time (ms) are separated; the execution chain uses PTP or BeiDou timing + monotonic sequence + dual timestamps + hash-chain audit, and degrades execution commands to pending-confirmation when the clock is untrusted.

---

## 8. Specialization modules

| Module | Dimension | Status | Notes |
|---|---|---|---|
| Qiyang | Φ₁ external | Live | four drivers (core pipeline) |
| Guangxiang | Φ₃ internal | Live | four-dim GXI (core pipeline) |
| Huashu | Φ₂ external | Live | `specialize.huashu`: five-phase intervention + four-driver window gating |
| Yaoliao | Φ₂ internal | Live | `specialize.yaoliao`: six-pattern differentiation + monarch/minister demand declaration |
| Songshu | Φ₁ internal | Live | `specialize.songshu`: five-dimension decline + reversibility + evidence chain |
| Yangzhai | Φ₃ external | Live (static checkup) | `specialize.yangzhai`: 6 snapshot proxies + 7 work-order placeholders; AHI unrated below 75% coverage |
| Guanyu | Φ₄ internal | Not included | post-harvest chain, separate project (not a field engine) |
| Nongzheng | Φ₄ external | Not included | macro governance |

All four specialization modules are computed after `audit`, attached to `result["specialize"]`, and **do not enter snapshot/decision/audit hashes** (golden four hashes unchanged); a single module failure is isolated. All parameters are in `profiles/specialize.json` (S0 initial values with provenance).

---

## License

This project is licensed under the **GNU Affero General Public License v3.0 (AGPL-3.0)**.

- Copyright (C) 2026 Xu-qiyang-guangxiang contributors.
- Full terms in [`LICENSE`](LICENSE) (official AGPL-3.0 text).
- In short: **free to use, modify and distribute**; if you modify the software and provide it over a network, **you must make the corresponding source available to users**; derivative works must also be AGPL-3.0; the software is provided "as is", without warranty.
- Chinese version: [README.md](README.md).

### Why AGPL rather than MIT

Every formula, threshold and band in this project is mapped one-to-one from the upstream theory (the Qiyang / Guangxiang source texts): `Alert = max(Alert_GXI, Alert_D)`, hysteresis `n=2 + 0.02`, GXI bands 0.85/0.70/0.50, the Songshu V thresholds, and so on. Numbers and theory are tightly coupled.

- MIT would let anyone fork and change any threshold or weight yet still present the result under this project's name — at which point the modified version is no longer theoretically valid, **breaking the theory → code → decision chain**, with no visible trace of what was altered.
- AGPL's strong copyleft and network clause (§13) require **every change to be recorded, published and marked**, making "who touched a formula" auditable. The project also ships as a network service (`serve.py` serves HTTP/API/SSE), a scenario MIT / GPL do not cover.
- This is **professional software / a special-purpose tool**: only core people who grasp the upstream theory can change it correctly. The license does not technically forbid modification — **it forbids modifying without publishing**; what actually deters arbitrary changes is the combination of theoretical expertise and the audit pressure created by mandatory disclosure. MIT's permissiveness would dilute that barrier.
- The priority here is therefore **the integrity and traceability of the theory**, not breadth of adoption.
