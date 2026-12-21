//! qy-runtime：徐农分气阳 × 光相 · 植物版 Rust 运行时 CLI（最小版）。
//!
//! 用法示例：
//!   qy-runtime --date 2026-06-03 --hour 13 --days 7 --out out_rust
//!   qy-runtime --date 2026-06-03 --db data/qy_runtime.sqlite --clock system
//!   qy-runtime --verify-only --db data/qy_runtime.sqlite
//!
//! 默认读离线 bundle（rust/data/bundle_<date>.json，由 tools/make_bundle.py 生成）；
//! 纯函数内核无时钟无 IO，运行时层在落审计事件时取时钟（--clock replay|system）。

#![recursion_limit = "512"]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::Value;

use xu_qiyang_runtime::audit::sign_chain;
use xu_qiyang_runtime::clock::{make_clock, mono_ns, now_utc_iso, today_utc};
use xu_qiyang_runtime::exec_gate::{self, EXEC_MODES};
use xu_qiyang_runtime::fetch::fetch_bundle;
use xu_qiyang_runtime::pipeline::run_window;
use xu_qiyang_runtime::profile;
use xu_qiyang_runtime::render::render_dashboard;
use xu_qiyang_runtime::store;

struct Args {
    profile: String,
    bundle: String,
    date: String,
    hour: u32,
    days: usize,
    db: String,
    out: String,
    clock: String,
    offset_limit_ms: f64,
    no_dashboard: bool,
    verify: bool,
    verify_only: bool,
    run_id: Option<i64>,
    quiet: bool,
    fetch: bool,
    cache_dir: String,
    bundle_out: String,
    sign_key: Option<String>,
    // 执行链模式
    exec: bool,
    exec_order_id: String,
    exec_cmd: String,
    exec_event_type: String,
    exec_idem_key: String,
    exec_mode: String,
    // 水位线增量拉取
    watermark_file: String,
    // 动作状态机 / 指令有效期（2026-12-16）
    action_state: bool,
    action: String,
    action_code: String,
    action_order_id: String,
    action_event_id: String,
    action_idem_key: String,
    action_note: String,
    expire_actions: bool,
    expire_limit: usize,
    now: Option<String>,
    // 实时观测（2026-12-18）：用 Open-Meteo current 覆盖评估时刻小时槽
    realtime: bool,
    // 关闭水位线冻结（2026-12-18）：多城高频连测时每日值需按最新预报刷新，不能冻结为昨日预报
    no_watermark: bool,
    // SQLite 备份/导出（2026-12-19）：--backup-db [DIR|FILE] 在线 backup + 校验；--backup-note 备注
    backup_db: Option<String>,
    backup_note: String,
}

impl Default for Args {
    fn default() -> Self {
        Args {
            profile: String::new(),
            bundle: String::new(),
            date: String::new(),
            hour: 13,
            days: 7,
            db: String::new(),
            out: String::new(),
            clock: "replay".to_string(),
            offset_limit_ms: 50.0,
            no_dashboard: false,
            verify: false,
            verify_only: false,
            run_id: None,
            quiet: false,
            fetch: false,
            cache_dir: String::new(),
            bundle_out: String::new(),
            sign_key: None,
            exec: false,
            exec_order_id: String::new(),
            exec_cmd: String::new(),
            exec_event_type: String::new(),
            exec_idem_key: String::new(),
            exec_mode: "auto".to_string(),
            watermark_file: String::new(),
            action_state: false,
            action: String::new(),
            action_code: String::new(),
            action_order_id: String::new(),
            action_event_id: String::new(),
            action_idem_key: String::new(),
            action_note: String::new(),
            expire_actions: false,
            expire_limit: 100,
            now: None,
            realtime: false,
            no_watermark: false,
            backup_db: None,
            backup_note: String::new(),
        }
    }
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args::default();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        let k = argv[i].as_str();
        let next = |i: &mut usize, k: &str| -> Result<String, String> {
            *i += 1;
            argv.get(*i).cloned().ok_or_else(|| format!("参数 {k} 缺值"))
        };
        match k {
            "--profile" => a.profile = next(&mut i, k)?,
            "--bundle" => a.bundle = next(&mut i, k)?,
            "--date" => a.date = next(&mut i, k)?,
            "--hour" => a.hour = next(&mut i, k)?.parse().map_err(|_| "hour 非法".to_string())?,
            "--days" => a.days = next(&mut i, k)?.parse().map_err(|_| "days 非法".to_string())?,
            "--db" => a.db = next(&mut i, k)?,
            "--out" => a.out = next(&mut i, k)?,
            "--clock" => a.clock = next(&mut i, k)?,
            "--offset-limit-ms" => {
                a.offset_limit_ms = next(&mut i, k)?.parse().map_err(|_| "offset-limit-ms 非法".to_string())?
            }
            "--run-id" => a.run_id = Some(next(&mut i, k)?.parse().map_err(|_| "run-id 非法".to_string())?),
            "--no-dashboard" => a.no_dashboard = true,
            "--verify" => a.verify = true,
            "--verify-only" => a.verify_only = true,
            "--quiet" => a.quiet = true,
            "--fetch" => a.fetch = true,
            "--cache-dir" => a.cache_dir = next(&mut i, k)?,
            "--bundle-out" => a.bundle_out = next(&mut i, k)?,
            "--sign-key" => a.sign_key = Some(next(&mut i, k)?),
            "--watermark-file" => a.watermark_file = next(&mut i, k)?,
            "--exec" => a.exec = true,
            "--exec-order-id" => a.exec_order_id = next(&mut i, k)?,
            "--exec-cmd" => a.exec_cmd = next(&mut i, k)?,
            "--exec-type" => a.exec_event_type = next(&mut i, k)?,
            "--exec-idem-key" => a.exec_idem_key = next(&mut i, k)?,
            "--exec-mode" => a.exec_mode = next(&mut i, k)?,
            "--action-state" => a.action_state = true,
            "--action" => a.action = next(&mut i, k)?,
            "--action-code" => a.action_code = next(&mut i, k)?,
            "--action-order-id" => a.action_order_id = next(&mut i, k)?,
            "--action-event-id" => a.action_event_id = next(&mut i, k)?,
            "--action-idem-key" => a.action_idem_key = next(&mut i, k)?,
            "--action-note" => a.action_note = next(&mut i, k)?,
            "--expire-actions" => a.expire_actions = true,
            "--expire-limit" => a.expire_limit = next(&mut i, k)?.parse().map_err(|_| "expire-limit 非法".to_string())?,
            "--now" => a.now = Some(next(&mut i, k)?),
            "--realtime" => a.realtime = true,
            "--no-watermark" => a.no_watermark = true,
            "--backup-db" => a.backup_db = Some(next(&mut i, k)?),
            "--backup-note" => a.backup_note = next(&mut i, k)?,
            "-h" | "--help" => {
                println!("qy-runtime [--profile PATH] [--bundle PATH] [--date YYYY-MM-DD] [--hour N] [--days N]");
                println!("           [--db PATH] [--out DIR] [--clock replay|system] [--offset-limit-ms N]");
                println!("           [--no-dashboard] [--verify] [--verify-only] [--run-id N] [--quiet]");
                println!("           [--fetch --cache-dir DIR --bundle-out PATH] [--watermark-file PATH]");
                println!("           [--sign-key KEY]  事件签名 + 验签密钥（HMAC-SHA256）");
                println!("           [--exec --exec-order-id ID --exec-cmd CMD --exec-type TYPE --exec-idem-key KEY]");
                println!("           [--exec-mode auto|record-only]  执行链事件追加（含时钟降级门控 + 幂等）");
                println!("           [--action-state [--run-id N]]   动作状态机：DRAFT→CONFIRMED→EXECUTED→CLOSED / DRAFT|CONFIRMED→EXPIRED");
                println!("           [--action STATE] [--action-event-id EV] [--action-idem-key KEY] [--action-note TEXT]");
                println!("                            --action-code CODE 或 --action-order-id ID 定位动作（二选一）");
                println!("           [--expire-actions [--expire-limit N]] [--now ISO8601]");
                println!("           [--realtime]  实时观测：用 Open-Meteo current 覆盖评估时刻小时槽（须配 --fetch / 带 current 的 bundle）");
                println!("                            指令有效期自动过期：确认时登记时限（response_h 小时，单调时钟优先），到点自动转 EXPIRED");
                println!("           [--backup-db [DIR|FILE]]   SQLite 在线备份（rusqlite backup API）+ 逐 run 链校验 + sha256；目录→qy_backup_<UTC>.sqlite，文件→指定路径");
                println!("           [--backup-note TEXT]       备份备注（写进 .meta.json）");
                std::process::exit(0);
            }
            other => return Err(format!("未知参数: {other}")),
        }
        i += 1;
    }
    if a.clock != "replay" && a.clock != "system" {
        return Err(format!("--clock 只能是 replay 或 system，收到 {}", a.clock));
    }
    if !EXEC_MODES.contains(&a.exec_mode.to_uppercase().as_str())
        && !["auto", "record-only"].contains(&a.exec_mode.as_str())
    {
        return Err(format!("--exec-mode 只能是 auto 或 record-only，收到 {}", a.exec_mode));
    }
    Ok(a)
}

fn first_existing(cands: Vec<PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|p| p.exists())
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_profile(arg: &str) -> Result<PathBuf, String> {
    if !arg.is_empty() {
        let p = PathBuf::from(arg);
        if p.exists() {
            return Ok(p);
        }
        return Err(format!("找不到作物包: {}", p.display()));
    }
    let exe = exe_dir();
    let cands = vec![
        PathBuf::from("profiles/wheat_zhengzhou.json"),
        exe.join("../../../profiles/wheat_zhengzhou.json"),
        exe.join("../../../../profiles/wheat_zhengzhou.json"),
        exe.join("../../profiles/wheat_zhengzhou.json"),
    ];
    first_existing(cands).ok_or_else(|| "找不到默认作物包 profiles/wheat_zhengzhou.json，请用 --profile 指定".to_string())
}

fn resolve_bundle(arg: &str, date: &str) -> Result<PathBuf, String> {
    if !arg.is_empty() {
        let p = PathBuf::from(arg);
        if p.exists() {
            return Ok(p);
        }
        return Err(format!("找不到数据 bundle: {}", p.display()));
    }
    let exe = exe_dir();
    let name = format!("bundle_{date}.json");
    let cands = vec![
        PathBuf::from("rust/data").join(&name),
        PathBuf::from("data").join(&name),
        exe.join("../../data").join(&name),
        exe.join("../../../rust/data").join(&name),
    ];
    first_existing(cands).ok_or_else(|| {
        format!("找不到 bundle_{date}.json；先用 python rust/tools/make_bundle.py --date {date} 生成，或用 --bundle 指定")
    })
}

fn verify_db(db: &str, run_id: Option<i64>, sign_key: Option<&str>) -> Result<bool, String> {
    let conn = store::open(db)?;
    let id = match run_id {
        Some(id) => id,
        None => store::latest_run_id(&conn)?.ok_or_else(|| "数据库里还没有运行记录".to_string())?,
    };
    let (ok, tag) = store::verify_run_full(&conn, id, sign_key)?;
    let meta = store::run_meta(&conn, id)?;
    let msg = match tag.as_str() {
        "OK" => "哈希链完整 + 事件签名有效（OK）",
        "OK_UNSIGNED" => "哈希链完整（未签名运行，OK）",
        "HASH_CHAIN" => "哈希链校验失败（TAMPERED）",
        "SIGNATURE_NO_KEY" => "运行已签名但未提供 --sign-key（拒绝放行）",
        "SIGNATURE" => "事件签名校验失败（签名不符或密钥错误）",
        _ => "未知校验结果",
    };
    println!(
        "校验 run #{id}: {msg} [{}事件 · 签名 {} · 执行模式 {}]",
        {
            let evs = store::load_events(&conn, id)?;
            evs.len()
        },
        if meta.get("signed").and_then(|v| v.as_bool()).unwrap_or(false) { "是" } else { "否" },
        meta.get("exec_mode").and_then(|v| v.as_str()).unwrap_or("—"),
    );
    Ok(ok)
}

/// 执行链模式：向指定 run 的哈希链尾部追加执行事件，带时钟降级门控 + 幂等。
fn run_exec(a: &Args) -> Result<i32, String> {
    if a.db.is_empty() {
        return Err("--exec 需要 --db 指定目标运行库".to_string());
    }
    let mut conn = store::open(&a.db)?;
    let run_id = match a.run_id {
        Some(id) => id,
        None => store::latest_run_id(&conn)?.ok_or_else(|| "数据库里还没有运行记录".to_string())?,
    };
    let clock_quality = {
        let evs = store::load_events(&conn, run_id)?;
        evs.first()
            .and_then(|e| e.get("clock_quality"))
            .and_then(|v| v.as_str())
            .unwrap_or("UNVERIFIED")
            .to_string()
    };

    let etype = if a.exec_event_type.is_empty() {
        "CMD_ISSUED".to_string()
    } else {
        a.exec_event_type.clone()
    };
    if !xu_qiyang_runtime::audit::EVENT_TYPES.contains(&etype.as_str()) {
        return Err(format!("--exec-type 非法事件类型: {etype}"));
    }

    // 时钟降级门控：非 OK 时钟拒绝 ACTUATOR_* 执行事件；--exec-mode record-only 可显式收紧。
    let (allowed, eff_mode, reason) =
        exec_gate::gate_with_mode(&clock_quality, &etype, &a.exec_mode);
    let mut payload = serde_json::json!({
        "order_id": a.exec_order_id,
        "cmd": a.exec_cmd,
        "requested_mode": a.exec_mode,
        "effective_mode": eff_mode,
        "clock_quality": clock_quality,
    });
    let final_type;
    if !allowed {
        final_type = "RECEIPT".to_string();
        payload["gate"] = exec_gate::gate_block_event(&clock_quality, &etype, &reason);
    } else {
        final_type = etype.clone();
        payload["gate"] = serde_json::json!({"decision": "ALLOWED", "reason": reason});
    }

    // 事件时钟：system 模式取真实墙钟 + 单调 ns + 时钟质量；否则回放时钟。
    let use_system = a.clock == "system";
    let assess_time = {
        let evs = store::load_events(&conn, run_id)?;
        evs.first()
            .and_then(|e| e.get("t_utc"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let clock = if use_system {
        let clk = make_clock(true, &assess_time, a.offset_limit_ms)(0);
        clk
    } else {
        serde_json::json!({
            "t_utc": now_utc_iso(),
            "t_mono_ns": mono_ns(),
            "clock_source": "exec_runtime",
            "clock_quality": clock_quality,
        })
    };

    let idem = if a.exec_idem_key.is_empty() {
        None
    } else {
        Some(a.exec_idem_key.as_str())
    };
    let (ev, created) = store::append_exec_event(
        &mut conn,
        run_id,
        &final_type,
        payload,
        clock,
        idem,
        a.sign_key.as_deref(),
    )?;

    if !a.quiet {
        println!(
            "执行链 run #{run_id}: {} {} · {}",
            ev.get("event_id").and_then(|v| v.as_str()).unwrap_or(""),
            ev.get("type").and_then(|v| v.as_str()).unwrap_or(""),
            if created { "新建" } else { "幂等命中（已存在）" },
        );
        println!("   时钟质量 {} → 执行模式 {} · {}", clock_quality, eff_mode, reason);
    }
    Ok(0)
}

/// 解析 --now 覆盖时间（仅 --clock replay 时允许；system 时钟下用 --now 会掩盖真实时间）。
fn parse_now_override(a: &Args) -> Result<Option<String>, String> {
    match &a.now {
        None => Ok(None),
        Some(s) => {
            if a.clock != "replay" {
                return Err("--now 只能配合 --clock replay 使用（真实时钟下不允许覆盖时间）".to_string());
            }
            let norm = if s.contains('T') || s.contains(':') {
                let with_t = s.replace(' ', "T");
                if with_t.ends_with('Z') { with_t } else { format!("{with_t}Z") }
            } else {
                return Err(format!("--now 需要 ISO8601 时间戳（如 2026-06-03T15:00:00Z），收到 {s}"));
            };
            if xu_qiyang_runtime::util::parse_utc_secs(&norm).is_none() {
                return Err(format!("--now 时间戳无法解析: {s}"));
            }
            Ok(Some(norm))
        }
    }
}

/// 当前时刻的时钟 JSON（与 make_clock 的 system 口径一致；--now 用回放时钟覆盖）。
fn now_clock(a: &Args, now: &Option<String>) -> Value {
    if let Some(t) = now {
        return serde_json::json!({
            "t_utc": t,
            "t_mono_ns": Value::Null,
            "clock_source": "replay_override",
            "clock_quality": "UNVERIFIED",
        });
    }
    if a.clock == "system" {
        let clk = make_clock(true, "", a.offset_limit_ms)(0);
        return clk;
    }
    serde_json::json!({
        "t_utc": now_utc_iso(),
        "t_mono_ns": mono_ns(),
        "clock_source": "exec_runtime",
        "clock_quality": "UNVERIFIED",
    })
}

/// 写出结果 JSON 与看板（结果不带 chain 时原样输出；带 chain 时渲染状态机视图）。
fn write_outputs(a: &Args, result: &Value, date: &str) -> Result<(), String> {
    if a.out.is_empty() {
        return Ok(());
    }
    let out_dir = PathBuf::from(&a.out);
    fs::create_dir_all(&out_dir).map_err(|e| format!("创建输出目录失败: {e}"))?;
    let snap = result.get("snapshot").cloned().unwrap_or(Value::Null);
    let site_id = snap.get("site_id").and_then(|v| v.as_str()).unwrap_or("site");
    let stem = format!("{site_id}_{date}");
    let text = serde_json::to_string_pretty(result).map_err(|e| e.to_string())?;
    fs::write(out_dir.join(format!("result_{stem}.json")), &text).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("result.json"), &text).map_err(|e| e.to_string())?;
    // 情景回放（2026-12-17）：按评估日存 runs/<date>/（index.html + result.json），供 /runs/<date>/ 回放
    let runs_dir = out_dir.join("runs").join(date);
    let _ = fs::create_dir_all(&runs_dir);
    let _ = fs::write(runs_dir.join("result.json"), &text);
    if !a.no_dashboard {
        let html = render_dashboard(result);
        fs::write(out_dir.join(format!("dashboard_{stem}.html")), &html).map_err(|e| e.to_string())?;
        fs::write(out_dir.join("dashboard.html"), &html).map_err(|e| e.to_string())?;
        // 静态 HTTP 服务的默认首页
        fs::write(out_dir.join("index.html"), &html).map_err(|e| e.to_string())?;
        let _ = fs::write(runs_dir.join("index.html"), &html);
    }
    Ok(())
}

/// 动作状态机：查看（无 --action）或推进某个动作的状态（DRAFT→CONFIRMED→EXECUTED→CLOSED / →EXPIRED）。
fn run_action_state(a: &Args) -> Result<i32, String> {
    if a.db.is_empty() {
        return Err("--action-state 需要 --db 指定运行库".to_string());
    }
    let now = parse_now_override(a)?;
    let mut conn = store::open(&a.db)?;
    let run_id = match a.run_id {
        Some(id) => id,
        None => store::latest_run_id(&conn)?.ok_or_else(|| "数据库里还没有运行记录".to_string())?,
    };

    let has_code = !a.action_code.is_empty();
    let has_order = !a.action_order_id.is_empty();
    if has_code && has_order {
        return Err("--action-code 与 --action-order-id 只能给一个".to_string());
    }
    if has_code || has_order {
        // 定位动作：order_id 内部保留，但本位置传完整 key 时优先按 key 匹配
        let order_id = if has_order { a.action_order_id.clone() } else { String::new() };
        let code = a.action_code.clone();
        let rows = store::action_states(&conn, run_id)?;
        let target = if has_order && has_code {
            rows.iter().find(|r| {
                r.get("order_id").and_then(|v| v.as_str()).unwrap_or("") == order_id && r.get("code").and_then(|v| v.as_str()) == Some(code.as_str())
            })
        } else if has_order {
            rows.iter().find(|r| r.get("order_id").and_then(|v| v.as_str()) == Some(order_id.as_str()))
        } else {
            rows.iter().find(|r| r.get("code").and_then(|v| v.as_str()) == Some(code.as_str()))
        };
        let target = match target {
            Some(t) => t.clone(),
            None => {
                // 可能是 --action-code 传了完整 key（order_id/code）
                let k = if has_code { a.action_code.clone() } else { a.action_order_id.clone() };
                return Err(format!("动作 {k} 不在 run #{run_id} 的决策动作清单内（用 --action-state 查看可用动作）"));
            }
        };
        let key = target.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let clock = now_clock(a, &now);
        let quality = clock.get("clock_quality").and_then(|v| v.as_str()).unwrap_or("UNVERIFIED").to_string();
        let mut extra = serde_json::json!({});
        if !a.action_note.is_empty() {
            extra["note"] = serde_json::json!(a.action_note);
        }
        if !a.action_event_id.is_empty() {
            extra["action_event_id"] = serde_json::json!(a.action_event_id);
        }
        let idem = if a.action_idem_key.is_empty() { None } else { Some(a.action_idem_key.as_str()) };
        let (ev, created) = store::advance_action_state(
            &mut conn,
            run_id,
            &key,
            &a.action.to_uppercase(),
            extra,
            clock,
            idem,
            a.sign_key.as_deref(),
            now.as_deref(),
        )
        .map_err(|e| format!("动作状态推进失败（动作 {key} → {}）: {e}", a.action.to_uppercase()))?;
        if a.verify && a.sign_key.is_some() {
            let (ok, tag) = store::verify_run_full(&conn, run_id, a.sign_key.as_deref())?;
            if !ok {
                return Err(format!("状态推进后哈希链/签名校验失败: {tag}"));
            }
        }
        if !a.quiet {
            println!(
                "动作状态 run #{}: {} → {} · 事件 {} {} {} · 幂等键 {} · 时钟质量 {}",
                run_id,
                ev.get("payload").and_then(|p| p.get("from_state")).and_then(|v| v.as_str()).unwrap_or(""),
                ev.get("payload").and_then(|p| p.get("to_state")).and_then(|v| v.as_str()).unwrap_or(""),
                ev.get("event_id").and_then(|v| v.as_str()).unwrap_or(""),
                ev.get("type").and_then(|v| v.as_str()).unwrap_or(""),
                if created { "新建" } else { "幂等命中（已存在）" },
                idem.unwrap_or("—"),
                quality,
            );
            if let Some(dl) = ev.get("payload").and_then(|p| p.get("deadline_utc")).and_then(|v| v.as_str()) {
                println!("   确认时限至 {dl}（响应时限 {}h，单调时钟优先）", ev.get("payload").and_then(|p| p.get("response_h")).map(|v| v.to_string()).unwrap_or_default());
            }
        }
        // 同步看板/结果里的状态机视图（--out 时刷新 dashboard.html 与 result.json）
        if created {
            let states = store::action_states(&conn, run_id)?;
            let mut result = store::get_run_result(&conn, run_id)?;
            result["chain"] = serde_json::json!({"action_states": states});
            if !a.out.is_empty() {
                let d = result
                    .get("snapshot")
                    .and_then(|s| s.get("date"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                write_outputs(&a, &result, &d)?;
            }
        }
    } else if a.action.is_empty() {
        let rows = store::action_states(&conn, run_id)?;
        if !a.quiet {
            println!("动作状态 run #{run_id}: {} 个动作", rows.len());
            for r in &rows {
                let dl = r.get("deadline_utc").and_then(|v| v.as_str()).unwrap_or("—");
                let exp = if r.get("expires").and_then(|v| v.as_bool()).unwrap_or(false) { " [已过期]" } else { "" };
                println!(
                    "   {:12} {} {}（{} · {}h）时限 {} {}",
                    r.get("state").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("key").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("confirm").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("response_h").and_then(|v| v.as_i64()).unwrap_or(0),
                    dl,
                    exp
                );
            }
        }
    } else {
        return Err("推进动作状态需要 --action-code 或 --action-order-id 定位动作".to_string());
    }
    Ok(0)
}

/// 指令有效期自动过期：扫描未终结动作，超过确认时限的自动转 EXPIRED 并写链。
fn run_expire_actions(a: &Args) -> Result<i32, String> {
    if a.db.is_empty() {
        return Err("--expire-actions 需要 --db 指定运行库".to_string());
    }
    let now = parse_now_override(a)?;
    let mut conn = store::open(&a.db)?;
    let run_id = match a.run_id {
        Some(id) => id,
        None => store::latest_run_id(&conn)?.ok_or_else(|| "数据库里还没有运行记录".to_string())?,
    };
    let clock = now_clock(a, &now);
    let expired = store::expire_actions(&mut conn, run_id, &clock, a.sign_key.as_deref(), a.expire_limit)?;
    if !expired.is_empty() && !a.out.is_empty() {
        let states = store::action_states(&conn, run_id)?;
        let mut result = store::get_run_result(&conn, run_id)?;
        result["chain"] = serde_json::json!({"action_states": states});
        let d = result.get("snapshot").and_then(|s| s.get("date")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        write_outputs(&a, &result, &d)?;
    }
    if a.verify && a.sign_key.is_some() {
        let (ok, tag) = store::verify_run_full(&conn, run_id, a.sign_key.as_deref())?;
        if !ok {
            return Err(format!("过期处理后哈希链/签名校验失败: {tag}"));
        }
    }
    if !a.quiet {
        if expired.is_empty() {
            println!("动作过期扫描 run #{run_id}: 无到期动作（时钟 {}）", clock.get("t_utc").and_then(|v| v.as_str()).unwrap_or(""));
        } else {
            println!("动作过期扫描 run #{run_id}: {} 个动作到期转 EXPIRED（时钟 {}）", expired.len(), clock.get("t_utc").and_then(|v| v.as_str()).unwrap_or(""));
            for ev in &expired {
                println!(
                    "   {} {} 事件 {}",
                    ev.get("payload").and_then(|p| p.get("action_key")).and_then(|v| v.as_str()).unwrap_or(""),
                    ev.get("payload").and_then(|p| p.get("deadline_utc")).and_then(|v| v.as_str()).unwrap_or("—"),
                    ev.get("event_id").and_then(|v| v.as_str()).unwrap_or(""),
                );
            }
        }
    }
    Ok(0)
}

fn run(a: Args) -> Result<i32, String> {
    if let Some(target) = a.backup_db.as_deref() {
        return xu_qiyang_runtime::backup::run_backup(&a.db, target, &a.backup_note);
    }
    if a.verify_only {
        if a.db.is_empty() {
            return Err("--verify-only 需要 --db".to_string());
        }
        let ok = verify_db(&a.db, a.run_id, a.sign_key.as_deref())?;
        return Ok(if ok { 0 } else { 1 });
    }

    if a.exec {
        return run_exec(&a);
    }
    if a.action_state {
        return run_action_state(&a);
    }
    if a.expire_actions {
        return run_expire_actions(&a);
    }

    let prof_path = resolve_profile(&a.profile)?;
    let profile = profile::load(&prof_path)?;

    let mut date = if a.date.is_empty() || a.date == "today" {
        today_utc()
    } else {
        a.date.clone()
    };
    let mut hour = a.hour;
    let data: Value = if a.fetch {
        let cache_dir = if a.cache_dir.is_empty() {
            PathBuf::from("data/raw")
        } else {
            PathBuf::from(&a.cache_dir)
        };
        let wm_path = if a.watermark_file.is_empty() {
            cache_dir.join("watermark.json")
        } else {
            PathBuf::from(&a.watermark_file)
        };
        let wm_opt = if a.no_watermark { None } else { Some(wm_path.as_path()) };
        let mut sources_extra: Vec<String> = Vec::new();
        // 实时观测（2026-12-18）：先拉 current 定评估日/时刻，再按该日拉日值/小时值/气候窗口
        // —— 跨时区城市（如西雅图 UTC-8）的"今天"是当地日期，不能用 UTC 日期。
        let mut realtime_cur: Option<Value> = None;
        if a.realtime {
            let site = xu_qiyang_runtime::util::jget(&profile, "site");
            match xu_qiyang_runtime::fetch::fetch_current(site, &cache_dir, false, false, &mut sources_extra) {
                Some(cur) => {
                    if let Some((ds, hh)) = xu_qiyang_runtime::realtime::obs_slot(&cur) {
                        date = ds;
                        hour = hh;
                    }
                    realtime_cur = Some(cur);
                }
                None => {
                    if !a.quiet {
                        eprintln!("[实时模式] 未取到 current 观测块，退化为非实时小时值");
                    }
                }
            }
        }
        let mut bundle = fetch_bundle(&profile, &date, a.days, &cache_dir, false, wm_opt)?;
        if let Some(cur) = realtime_cur {
            if let Some(obj) = bundle.as_object_mut() {
                obj.insert("current".into(), cur);
                obj.insert("realtime".into(), Value::Bool(true));
                if let Some(src) = obj.get_mut("sources").and_then(|v| v.as_array_mut()) {
                    for x in sources_extra {
                        src.push(Value::String(x));
                    }
                }
            }
        }
        if !a.bundle_out.is_empty() {
            let p = PathBuf::from(&a.bundle_out);
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent).ok();
                }
            }
            fs::write(&p, serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())?)
                .map_err(|e| format!("写 bundle 失败 {}: {e}", p.display()))?;
        }
        if !a.quiet {
            println!("拉数完成: {} · {} 个数据源 · {} 条气候样本{}", date,
                bundle.get("sources").and_then(|v| v.as_array()).map(|x| x.len()).unwrap_or(0),
                bundle.get("clim_raw").and_then(|v| v.as_array()).map(|x| x.len()).unwrap_or(0),
                if a.realtime { format!(" · 实时观测 {}", bundle.get("current").and_then(|c| c.get("time")).and_then(|v| v.as_str()).unwrap_or("-")) } else { String::new() });
        }
        bundle
    } else {
        let bundle_path = resolve_bundle(&a.bundle, &date)?;
        let text = fs::read_to_string(&bundle_path).map_err(|e| format!("读取 bundle 失败 {}: {e}", bundle_path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("bundle JSON 解析失败: {e}"))?
    };

    let use_system = a.clock == "system";
    let mut result = run_window(&profile, &data, &date, hour, a.days, use_system, a.offset_limit_ms)?;

    // 事件签名：对审计链全部事件追加 HMAC-SHA256 签名（不改链哈希，golden 四哈希不受影响）。
    if let Some(key) = a.sign_key.as_deref() {
        if let Some(audit) = result.get_mut("audit") {
            sign_chain(audit, key);
        }
    }

    write_outputs(&a, &result, &date)?;

    let mut saved_id: Option<i64> = None;
    if !a.db.is_empty() {
        if let Some(parent) = Path::new(&a.db).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).ok();
            }
        }
        let mut conn = store::open(&a.db)?;
        let id = store::save_run(&mut conn, &result)?;
        saved_id = Some(id);
        // 真实时钟下顺手扫描一次到期未确认动作（指令有效期自动过期）；回放时钟不做隐式时间推进。
        if use_system {
            let clock = now_clock(&a, &None);
            let expired = store::expire_actions(&mut conn, id, &clock, a.sign_key.as_deref(), 100)?;
            if !a.quiet && !expired.is_empty() {
                println!("   指令过期: {} 个动作超过确认时限已自动转 EXPIRED", expired.len());
            }
        } else if a.sign_key.is_some() {
            // 回放时钟但显式签名：save_run 按 (date,hour) 覆盖旧 run，新增事件不签名会破坏「已签名 run 全事件验签」；
            // 签链后再落库保持 verify_run_full 一致（未签名回放 run 不落库，常规路径不受影响）。
            if let Some(audit) = result.get_mut("audit") {
                sign_chain(audit, a.sign_key.as_deref().unwrap_or(""));
            }
            let _ = &result;
        }
        // 把重放后的动作状态并进结果/看板（只是展示派生视图，不进决策哈希，不影响 golden 四哈希）
        let states = store::action_states(&conn, id)?;
        result["chain"] = serde_json::json!({"action_states": states});
        // 内嵌 audit 同步为事件表最新链头（与落库前 result_json 一致）
        let events = store::load_events(&conn, id)?;
        if let Some(au) = result.get_mut("audit") {
            if let Some(obj) = au.as_object_mut() {
                obj.insert("events".into(), Value::Array(events.clone()));
                obj.insert("event_count".into(), serde_json::json!(events.len()));
                if let Some(h) = events.last().and_then(|e| e.get("hash")) {
                    obj.insert("head_hash".into(), h.clone());
                }
            }
        }
        write_outputs(&a, &result, &date)?;
        if a.verify {
            let (ok, tag) = store::verify_run_full(&conn, id, a.sign_key.as_deref())?;
            if !a.quiet {
                println!(
                    "SQLite: run #{id} 已落库 · {}",
                    match tag.as_str() {
                        "OK" => "哈希链 + 签名校验通过",
                        "OK_UNSIGNED" => "哈希链校验通过（未签名）",
                        "HASH_CHAIN" => "哈希链校验失败",
                        "SIGNATURE" => "签名校验失败",
                        _ => "未提供签名密钥（拒绝放行）",
                    }
                );
            }
            if !ok {
                return Ok(1);
            }
        }
    }

    if !a.quiet {
        let s = result.get("snapshot").cloned().unwrap_or(Value::Null);
        let dr = result.get("drivers").cloned().unwrap_or(Value::Null);
        let g = result.get("gxi").cloned().unwrap_or(Value::Null);
        let d = result.get("decision").cloned().unwrap_or(Value::Null);
        let au = result.get("audit").cloned().unwrap_or(Value::Null);
        let prof_v = result.get("profile").cloned().unwrap_or(Value::Null);
        let stage = s.get("stage_name").and_then(|v| v.as_str()).unwrap_or("");
        let gdd = s.get("gdd_cum").and_then(|v| v.as_f64()).unwrap_or(0.0);
        println!(
            "== {} @ {} | 评估日 {} {:02}:00 | {}（GDD {:.0} ℃·d）",
            prof_v.get("crop_name").and_then(|v| v.as_str()).unwrap_or(""),
            s.get("site_name").and_then(|v| v.as_str()).unwrap_or(""),
            s.get("date").and_then(|v| v.as_str()).unwrap_or(""),
            s.get("hour").and_then(|v| v.as_i64()).unwrap_or(0),
            stage,
            gdd
        );
        let xv = |x: &str| dr.get("xiang").and_then(|m| m.get(x)).and_then(|i| i.get("value")).and_then(|v| v.as_f64()).unwrap_or(0.0);
        println!(
            "   四象驱动: 风 {:.2} / 雨 {:.2} / 雷 {:.2} / 电 {:.2}  → 主导 {}",
            xv("wind"), xv("rain"), xv("thunder"), xv("electric"),
            dr.get("dominant_cn").and_then(|v| v.as_str()).unwrap_or("")
        );
        println!(
            "   光相 GXI: {:.3}（主导通道 {}，覆盖 {:.0}%） Alert_GXI={} Alert_D={}",
            g.get("gxi").and_then(|v| v.as_f64()).unwrap_or(0.0),
            g.get("k_star").and_then(|v| v.as_str()).unwrap_or("—"),
            g.get("coverage").and_then(|v| v.as_f64()).unwrap_or(0.0) * 100.0,
            g.get("alert_gxi").and_then(|v| v.as_i64()).unwrap_or(0),
            dr.get("alert_d").and_then(|v| v.as_i64()).unwrap_or(0)
        );
        let resp = match d.get("response_h").and_then(|v| v.as_i64()) {
            Some(h) => format!("{h}h"),
            None => "周期性".to_string(),
        };
        println!(
            "   >>> Alert = {}（{}） 优先级 {} 响应时限 {} 确认方式 {}",
            d.get("alert").and_then(|v| v.as_i64()).unwrap_or(0),
            d.get("state_cn").and_then(|v| v.as_str()).unwrap_or(""),
            d.get("priority").and_then(|v| v.as_str()).unwrap_or(""),
            resp,
            d.get("confirm").and_then(|v| v.as_str()).unwrap_or("")
        );
        if let Some(actions) = d.get("actions").and_then(|v| v.as_array()) {
            for act in actions {
                let reason = act.get("reasons").and_then(|v| v.as_array()).and_then(|a| a.first()).and_then(|v| v.as_str()).unwrap_or("");
                println!(
                    "   - [{}] {} {}（{}）← {}",
                    act.get("priority").and_then(|v| v.as_str()).unwrap_or(""),
                    act.get("code").and_then(|v| v.as_str()).unwrap_or(""),
                    act.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    act.get("kind").and_then(|v| v.as_str()).unwrap_or(""),
                    reason
                );
            }
        }
        if let Some(routine) = d.get("routine").and_then(|v| v.as_array()) {
            for r in routine {
                println!("   · {}", r.get("name").and_then(|v| v.as_str()).unwrap_or(""));
            }
        }
        if let Some(sup) = d.get("suppressed_actions").and_then(|v| v.as_array()) {
            for sp in sup {
                let tail = match sp.get("substitute").and_then(|v| v.as_str()) {
                    Some(x) => format!("→ 替代 {x}"),
                    None => "→ 已过滤".to_string(),
                };
                println!(
                    "   × [场景过滤] {} {}（{}）{}",
                    sp.get("code").and_then(|v| v.as_str()).unwrap_or(""),
                    sp.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    sp.get("scene").and_then(|v| v.as_str()).unwrap_or(""),
                    tail
                );
            }
        }
        if let Some(cav) = d.get("data_caveats").and_then(|v| v.as_array()) {
            for c in cav {
                let cap = if c.get("proxy_capped").and_then(|v| v.as_bool()).unwrap_or(false) {
                    format!(
                        "原始 {:.2} → 封顶 {:.1}",
                        c.get("d_raw").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        c.get("d_used").and_then(|v| v.as_f64()).unwrap_or(0.0)
                    )
                } else {
                    format!("d={:.2}", c.get("d_used").and_then(|v| v.as_f64()).unwrap_or(0.0))
                };
                println!(
                    "   ! [代理数据] {} {}（{}，{}）→ 确认前现场实测复核",
                    c.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    c.get("status").and_then(|v| v.as_str()).unwrap_or(""),
                    c.get("data_source").and_then(|v| v.as_str()).unwrap_or(""),
                    cap
                );
            }
        }
        let orders: Vec<String> = d
            .get("orders")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .map(|o| {
                        format!(
                            "{}({})",
                            o.get("order_id").and_then(|v| v.as_str()).unwrap_or(""),
                            o.get("type_name").and_then(|v| v.as_str()).unwrap_or("")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        println!("   单据: {}", orders.join(" / "));
        let head = au.get("head_hash").and_then(|v| v.as_str()).unwrap_or("");
        let dh = au.get("decision_hash").and_then(|v| v.as_str()).unwrap_or("");
        println!(
            "   审计: {} 事件 · 链头 {}… · 决策哈希 {}… · 时钟 {}",
            au.get("event_count").and_then(|v| v.as_i64()).unwrap_or(0),
            &head[..head.len().min(12)],
            &dh[..dh.len().min(12)],
            au.get("clock").and_then(|c| c.get("quality")).and_then(|v| v.as_str()).unwrap_or("")
        );
        if let Some(id) = saved_id {
            println!("   SQLite run #{id} 已保存");
        }
    }
    Ok(0)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[参数错误] {e}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("[运行失败] {e}");
            ExitCode::from(2)
        }
    }
}
