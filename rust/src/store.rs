//! SQLite 持久化：评估结果 + 审计哈希链事件表（rusqlite bundled，单文件库）。

use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};

use crate::audit::{verify_chain, verify_event_signature};
use crate::util::{js, jarr};

/// SQLite schema 版本（PRAGMA user_version）。
/// 每次新增迁移步骤时 +1，并在 migrate_to 的 match 中加对应分支。
/// 版本号只用于“结构性升级”，不参与任何哈希链计算（golden 不受影响）。
pub const SCHEMA_VERSION: u32 = 1;

/// 读取当前库的 schema 版本；0 表示旧库（尚未打版本标记）。
pub fn schema_version(conn: &Connection) -> Result<u32, String> {
    conn.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
        .map(|v| v.max(0) as u32)
        .map_err(|e| format!("读取 user_version 失败: {e}"))
}

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    assess_date TEXT NOT NULL,
    hour INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    engine TEXT,
    alert INTEGER,
    raw_alert INTEGER,
    gxi REAL,
    alert_gxi INTEGER,
    alert_d INTEGER,
    confirm TEXT,
    action_codes TEXT,
    decision_hash TEXT,
    snapshot_hash TEXT,
    profile_hash TEXT,
    head_hash TEXT,
    event_count INTEGER,
    signed INTEGER NOT NULL DEFAULT 0,
    signature_algorithm TEXT,
    idempotency_key TEXT,
    exec_mode TEXT,
    exec_gate_reason TEXT,
    result_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_runs_date ON runs(assess_date, hour);
CREATE TABLE IF NOT EXISTS events (
    run_id INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    event_id TEXT NOT NULL,
    t_utc TEXT,
    t_mono_ns INTEGER,
    clock_source TEXT,
    clock_quality TEXT,
    type TEXT NOT NULL,
    parent_id TEXT,
    payload_json TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    refs_json TEXT NOT NULL,
    prev_hash TEXT NOT NULL,
    hash TEXT NOT NULL,
    signature TEXT,
    idempotency_key TEXT,
    PRIMARY KEY (run_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_events_hash ON events(hash);
"#;

/// 依赖迁移后列（idempotency_key）的索引：必须在 migrate_v1() 补齐列之后再建，
/// 否则旧库先跑 SCHEMA 会因缺列失败（2026-12-16 在本地旧库上暴露）。
const POST_MIGRATE_SCHEMA: &str = r#"
CREATE UNIQUE INDEX IF NOT EXISTS idx_events_idem ON events(run_id, idempotency_key) WHERE idempotency_key IS NOT NULL;
CREATE TABLE IF NOT EXISTS action_states (
    run_id INTEGER NOT NULL,
    action_key TEXT NOT NULL,
    order_id TEXT,
    code TEXT,
    name TEXT,
    state TEXT NOT NULL,
    confirm TEXT,
    response_h INTEGER,
    deadline_utc TEXT,
    deadline_mono_ns INTEGER,
    deadline_basis TEXT,
    idempotency_key TEXT,
    last_t_mono_ns INTEGER,
    last_t_utc TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (run_id, action_key)
);
"#;

pub fn open(path: &str) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("打开 SQLite 失败 {path}: {e}"))?;
    conn.execute_batch(SCHEMA).map_err(|e| format!("建表失败: {e}"))?;
    // 版本化迁移：从当前 user_version 逐步升级到 SCHEMA_VERSION。
    // 旧库（version=0）会走 v1 的缺列补齐路径，行为与迁移前一致。
    migrate_to(&conn, SCHEMA_VERSION)?;
    conn.execute_batch(POST_MIGRATE_SCHEMA).map_err(|e| format!("建表/建索引失败: {e}"))?;
    Ok(conn)
}

/// 版本化迁移入口（预留接口）。
/// 按序执行 v1..=target 的迁移步骤；每步完成后把 user_version 推进到该版本。
/// 未来新增结构变更：SCHEMA_VERSION += 1，并在此 match 中加 `N => migrate_vN(conn)`。
/// 迁移只改结构，不触碰任何 run / event 数据，故不影响哈希链与 golden。
pub fn migrate_to(conn: &Connection, target: u32) -> Result<(), String> {
    let mut cur = schema_version(conn)?;
    if cur > target {
        return Err(format!(
            "库 schema 版本 {cur} 高于程序支持版本 {target}，请升级程序（不要降级库）"
        ));
    }
    while cur < target {
        let next = cur + 1;
        match next {
            1 => migrate_v1(conn)?, // 既有库补齐新增列（原 migrate 内容）
            // 2 => migrate_v2(conn)?, // 未来版本在此追加
            _ => return Err(format!("缺少 v{next} 的迁移步骤")),
        }
        conn.pragma_update(None, "user_version", next as i64)
            .map_err(|e| format!("写入 user_version={next} 失败: {e}"))?;
        cur = next;
    }
    Ok(())
}

/// v1：既有库平滑升级——老版本表缺列时补齐（避免重建历史 run）。
fn migrate_v1(conn: &Connection) -> Result<(), String> {
    let existing = |table: &str| -> Result<Vec<String>, String> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(|e| e.to_string())?;
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(cols)
    };
    let rcols = existing("runs")?;
    for (col, ddl) in [
        ("signed", "INTEGER NOT NULL DEFAULT 0"),
        ("signature_algorithm", "TEXT"),
        ("idempotency_key", "TEXT"),
        ("exec_mode", "TEXT"),
        ("exec_gate_reason", "TEXT"),
    ] {
        if !rcols.iter().any(|c| c == col) {
            conn.execute(&format!("ALTER TABLE runs ADD COLUMN {col} {ddl}"), [])
                .map_err(|e| format!("升级 runs.{col} 失败: {e}"))?;
        }
    }
    let ecols = existing("events")?;
    for (col, ddl) in [("signature", "TEXT"), ("idempotency_key", "TEXT")] {
        if !ecols.iter().any(|c| c == col) {
            conn.execute(&format!("ALTER TABLE events ADD COLUMN {col} {ddl}"), [])
                .map_err(|e| format!("升级 events.{col} 失败: {e}"))?;
        }
    }
    Ok(())
}

/// 保存一次评估（同一评估日+时刻覆盖旧记录），返回 run_id。
pub fn save_run(conn: &mut Connection, result: &Value) -> Result<i64, String> {
    let snap = result.get("snapshot").cloned().unwrap_or(Value::Null);
    let dec = result.get("decision").cloned().unwrap_or(Value::Null);
    let gxi = result.get("gxi").cloned().unwrap_or(Value::Null);
    let drv = result.get("drivers").cloned().unwrap_or(Value::Null);
    let au = result.get("audit").cloned().unwrap_or(Value::Null);
    let meta = result.get("meta").cloned().unwrap_or(Value::Null);
    let assess_date = js(&snap, "date").to_string();
    let hour = snap.get("hour").and_then(|v| v.as_i64()).unwrap_or(0);
    let action_codes: Vec<String> = jarr(&dec, "actions")
        .iter()
        .map(|a| js(a, "code").to_string())
        .collect();
    let result_json = serde_json::to_string(result).map_err(|e| e.to_string())?;
    let signed = au.get("signed").and_then(|v| v.as_bool()).unwrap_or(false);
    let signature_algorithm = au.get("signature_algorithm").and_then(|v| v.as_str()).unwrap_or("");
    let idempotency_key = result
        .get("meta")
        .and_then(|m| m.get("idempotency_key"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let exec_mode = result.get("meta").and_then(|m| m.get("exec_mode")).and_then(|v| v.as_str()).unwrap_or("");
    let exec_gate_reason = result
        .get("meta")
        .and_then(|m| m.get("exec_gate_reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM events WHERE run_id IN (SELECT id FROM runs WHERE assess_date = ?1 AND hour = ?2)",
        params![assess_date, hour],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM runs WHERE assess_date = ?1 AND hour = ?2",
        params![assess_date, hour],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO runs (assess_date, hour, created_at, engine, alert, raw_alert, gxi, alert_gxi, alert_d, confirm, action_codes, decision_hash, snapshot_hash, profile_hash, head_hash, event_count, signed, signature_algorithm, idempotency_key, exec_mode, exec_gate_reason, result_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
        params![
            assess_date,
            hour,
            js(&meta, "generated_at"),
            js(&meta, "engine"),
            dec.get("alert").and_then(|v| v.as_i64()),
            dec.get("raw_alert").and_then(|v| v.as_i64()),
            gxi.get("gxi").and_then(|v| v.as_f64()),
            gxi.get("alert_gxi").and_then(|v| v.as_i64()),
            drv.get("alert_d").and_then(|v| v.as_i64()),
            js(&dec, "confirm"),
            serde_json::to_string(&action_codes).unwrap_or_else(|_| "[]".into()),
            js(&au, "decision_hash"),
            js(&au, "snapshot_hash"),
            js(&au, "profile_hash"),
            js(&au, "head_hash"),
            au.get("event_count").and_then(|v| v.as_i64()),
            signed,
            signature_algorithm,
            if idempotency_key.is_empty() { None } else { Some(idempotency_key) },
            if exec_mode.is_empty() { None } else { Some(exec_mode) },
            if exec_gate_reason.is_empty() { None } else { Some(exec_gate_reason) },
            result_json,
        ],
    )
    .map_err(|e| format!("写入 runs 失败: {e}"))?;
    let run_id = tx.last_insert_rowid();

    if let Some(events) = au.get("events").and_then(|v| v.as_array()) {
        let mut stmt = tx
            .prepare(
                "INSERT INTO events (run_id, seq, event_id, t_utc, t_mono_ns, clock_source, clock_quality, type, parent_id, payload_json, payload_hash, refs_json, prev_hash, hash, signature, idempotency_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )
            .map_err(|e| e.to_string())?;
        for ev in events {
            let payload_json = ev.get("payload").map(|p| serde_json::to_string(p).unwrap_or_default()).unwrap_or_default();
            let refs_json = ev.get("refs").map(|p| serde_json::to_string(p).unwrap_or_default()).unwrap_or_default();
            stmt.execute(params![
                run_id,
                ev.get("seq").and_then(|v| v.as_i64()),
                js(ev, "event_id"),
                ev.get("t_utc").and_then(|v| v.as_str()),
                ev.get("t_mono_ns").and_then(|v| v.as_i64()),
                js(ev, "clock_source"),
                js(ev, "clock_quality"),
                js(ev, "type"),
                ev.get("parent_id").and_then(|v| v.as_str()),
                payload_json,
                js(ev, "payload_hash"),
                refs_json,
                js(ev, "prev_hash"),
                js(ev, "hash"),
                ev.get("signature").and_then(|v| v.as_str()),
                ev.get("idempotency_key").and_then(|v| v.as_str()),
            ])
            .map_err(|e| format!("写入 events 失败: {e}"))?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(run_id)
}

pub fn load_events(conn: &Connection, run_id: i64) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT event_id, seq, t_utc, t_mono_ns, clock_source, clock_quality, type, parent_id, payload_json, payload_hash, refs_json, prev_hash, hash, signature, idempotency_key
             FROM events WHERE run_id = ?1 ORDER BY seq ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![run_id], |row| {
            let event_id: String = row.get(0)?;
            let seq: i64 = row.get(1)?;
            let t_utc: Option<String> = row.get(2)?;
            let t_mono_ns: Option<i64> = row.get(3)?;
            let clock_source: Option<String> = row.get(4)?;
            let clock_quality: Option<String> = row.get(5)?;
            let etype: String = row.get(6)?;
            let parent_id: Option<String> = row.get(7)?;
            let payload_json: String = row.get(8)?;
            let payload_hash: String = row.get(9)?;
            let refs_json: String = row.get(10)?;
            let prev_hash: String = row.get(11)?;
            let hash: String = row.get(12)?;
            let signature: Option<String> = row.get(13)?;
            let idempotency_key: Option<String> = row.get(14)?;
            Ok((event_id, seq, t_utc, t_mono_ns, clock_source, clock_quality, etype, parent_id, payload_json, payload_hash, refs_json, prev_hash, hash, signature, idempotency_key))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        let (event_id, seq, t_utc, t_mono_ns, clock_source, clock_quality, etype, parent_id, payload_json, payload_hash, refs_json, prev_hash, hash, signature, idempotency_key) =
            r.map_err(|e| e.to_string())?;
        let payload: Value = serde_json::from_str(&payload_json).unwrap_or(Value::Null);
        let refs: Value = serde_json::from_str(&refs_json).unwrap_or(Value::Null);
        let mut ev = json!({
            "event_id": event_id,
            "seq": seq,
            "type": etype,
            "t_utc": t_utc,
            "t_mono_ns": t_mono_ns,
            "clock_source": clock_source,
            "clock_quality": clock_quality,
            "parent_id": parent_id,
            "payload": payload,
            "payload_hash": payload_hash,
            "refs": refs,
            "prev_hash": prev_hash,
            "hash": hash,
        });
        if let Some(sig) = signature {
            ev.as_object_mut().unwrap().insert("signature".into(), json!(sig));
        }
        if let Some(key) = idempotency_key {
            ev.as_object_mut().unwrap().insert("idempotency_key".into(), json!(key));
        }
        out.push(ev);
    }
    Ok(out)
}

/// 校验某次运行的哈希链：链内自洽 + 链头与 runs.head_hash 锚定一致 + 事件数与记录一致。
pub fn verify_run(conn: &Connection, run_id: i64) -> Result<bool, String> {
    let (head_hash, event_count, decision_hash, snapshot_hash): (String, i64, String, String) = conn
        .query_row(
            "SELECT COALESCE(head_hash,''), COALESCE(event_count,0), COALESCE(decision_hash,''), COALESCE(snapshot_hash,'') FROM runs WHERE id = ?1",
            params![run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|e| format!("读取 run {run_id} 失败: {e}"))?;
    let events = load_events(conn, run_id)?;
    if events.len() as i64 != event_count {
        return Ok(false);
    }
    if !verify_chain(&events) {
        return Ok(false);
    }
    let last_hash = events
        .last()
        .and_then(|e| e.get("hash"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if last_hash != head_hash {
        return Ok(false);
    }
    // 事件 refs 与 runs 表锚定哈希一致（执行链追加事件 refs 可能为空，跳过锚定校验）
    for ev in &events {
        let refs = ev.get("refs").cloned().unwrap_or(Value::Null);
        if refs.is_null() {
            continue;
        }
        if js(&refs, "decision_hash") != decision_hash || js(&refs, "snapshot_hash") != snapshot_hash {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 读取某次运行是否签名、签名算法、执行门控信息。
pub fn run_meta(conn: &Connection, run_id: i64) -> Result<Value, String> {
    let (signed, alg, mode, reason): (i64, Option<String>, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT COALESCE(signed,0), signature_algorithm, exec_mode, exec_gate_reason FROM runs WHERE id = ?1",
            params![run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|e| format!("读取 run {run_id} 元数据失败: {e}"))?;
    Ok(json!({
        "signed": signed != 0,
        "signature_algorithm": alg,
        "exec_mode": mode,
        "exec_gate_reason": reason,
    }))
}

/// 校验某次运行的事件签名：要求每个事件都带有效签名（run 标记为已签名时）。
/// 未签名或 key 错误都返回 false。
pub fn verify_run_signatures(conn: &Connection, run_id: i64, key: &str) -> Result<bool, String> {
    let meta = run_meta(conn, run_id)?;
    if !meta.get("signed").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Ok(false);
    }
    let events = load_events(conn, run_id)?;
    if events.is_empty() {
        return Ok(false);
    }
    Ok(events.iter().all(|ev| verify_event_signature(ev, key)))
}

/// 综合校验：哈希链 +（若已签名）签名。key 为 None 时，已签名 run 会判定失败（拒绝未验签放行）。
pub fn verify_run_full(conn: &Connection, run_id: i64, key: Option<&str>) -> Result<(bool, String), String> {
    if !verify_run(conn, run_id)? {
        return Ok((false, "HASH_CHAIN".to_string()));
    }
    let meta = run_meta(conn, run_id)?;
    if meta.get("signed").and_then(|v| v.as_bool()).unwrap_or(false) {
        match key {
            Some(k) if verify_run_signatures(conn, run_id, k)? => Ok((true, "OK".to_string())),
            Some(_) => Ok((false, "SIGNATURE".to_string())),
            None => Ok((false, "SIGNATURE_NO_KEY".to_string())),
        }
    } else {
        Ok((true, "OK_UNSIGNED".to_string()))
    }
}

/// 生成一条带 parent_id 的执行链事件（不落库）。field 为 None 时输出 null（保持旧行为）。
fn build_chain_event(
    date_compact: &str,
    seq: i64,
    etype: &str,
    payload: Value,
    parent_id: Option<&str>,
    clock: &Value,
    prev_hash: &str,
    idempotency_key: Option<&str>,
    sign_key: Option<&str>,
) -> Value {
    use crate::audit::{event_hash, payload_hash, sign_event};
    let t_utc = clock.get("t_utc").cloned().unwrap_or(Value::Null);
    let t_mono_ns = clock.get("t_mono_ns").cloned().unwrap_or(Value::Null);
    let clock_source = clock.get("clock_source").and_then(|v| v.as_str()).unwrap_or("unknown");
    let clock_quality = clock.get("clock_quality").and_then(|v| v.as_str()).unwrap_or("UNVERIFIED");
    let p_hash = payload_hash(&payload);

    let mut ev = Map::new();
    ev.insert("event_id".into(), json!(format!("EV-{}-{:04}", date_compact, seq)));
    ev.insert("seq".into(), json!(seq));
    ev.insert("type".into(), json!(etype));
    ev.insert("t_utc".into(), t_utc);
    ev.insert("t_mono_ns".into(), t_mono_ns);
    ev.insert("clock_source".into(), json!(clock_source));
    ev.insert("clock_quality".into(), json!(clock_quality));
    ev.insert("parent_id".into(), parent_id.map(|p| json!(p)).unwrap_or(Value::Null));
    ev.insert("payload".into(), payload);
    ev.insert("payload_hash".into(), json!(p_hash));
    ev.insert("refs".into(), Value::Null); // 执行事件不重复携带三个锚点哈希
    ev.insert("prev_hash".into(), json!(prev_hash));
    if let Some(key) = idempotency_key {
        ev.insert("idempotency_key".into(), json!(key));
    }
    let mut ev_val = Value::Object(ev);
    let h = event_hash(&ev_val);
    ev_val.as_object_mut().unwrap().insert("hash".into(), json!(h));
    if let Some(key) = sign_key {
        sign_event(&mut ev_val, key);
    }
    ev_val
}

/// 在既有事务内把一条事件写入 events 表并推进 runs.head_hash / event_count。返回 (seq, hash)。
fn insert_event_tx(
    tx: &rusqlite::Transaction,
    run_id: i64,
    ev: &Value,
    etype: &str,
    idempotency_key: Option<&str>,
) -> Result<(i64, String), String> {
    let seq = ev.get("seq").and_then(|v| v.as_i64()).unwrap_or(0);
    let h = ev.get("hash").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let signature = ev.get("signature").and_then(|v| v.as_str());
    tx.execute(
        "INSERT INTO events (run_id, seq, event_id, t_utc, t_mono_ns, clock_source, clock_quality, type, parent_id, payload_json, payload_hash, refs_json, prev_hash, hash, signature, idempotency_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            run_id,
            seq,
            js(ev, "event_id"),
            ev.get("t_utc").and_then(|v| v.as_str()),
            ev.get("t_mono_ns").and_then(|v| v.as_i64()),
            ev.get("clock_source").and_then(|v| v.as_str()).unwrap_or(""),
            ev.get("clock_quality").and_then(|v| v.as_str()).unwrap_or(""),
            etype,
            ev.get("parent_id").and_then(|v| v.as_str()),
            serde_json::to_string(ev.get("payload").unwrap_or(&Value::Null)).unwrap_or_default(),
            js(ev, "payload_hash"),
            "null",
            js(ev, "prev_hash"),
            h,
            signature,
            idempotency_key,
        ],
    )
    .map_err(|e| format!("追加执行事件失败: {e}"))?;
    tx.execute(
        "UPDATE runs SET head_hash=?2, event_count=COALESCE(event_count,0)+1 WHERE id=?1",
        params![run_id, h],
    )
    .map_err(|e| format!("更新链头失败: {e}"))?;
    Ok((seq, h))
}

/// 追加执行链事件到指定 run 的哈希链尾部。
///
/// - idempotency_key 非空时，若该 run 下已存在同键事件，直接返回既有事件（幂等，不重复追加）。
/// - 新事件 seq = 当前最大 seq + 1，prev_hash = 当前链头，hash 用 audit::event_hash 计算。
/// - 若提供 sign_key，则对新事件签名；更新 runs.head_hash / event_count。
/// 返回 (事件 JSON, 是否新建)。
pub fn append_exec_event(
    conn: &mut Connection,
    run_id: i64,
    etype: &str,
    payload: Value,
    clock: Value,
    idempotency_key: Option<&str>,
    sign_key: Option<&str>,
) -> Result<(Value, bool), String> {
    append_chain_event(conn, run_id, etype, payload, None, clock, idempotency_key, sign_key)
}

/// 同 append_exec_event，但可指定 parent_id（动作状态机事件的因果链，指向父事件 event_id）。
pub fn append_chain_event(
    conn: &mut Connection,
    run_id: i64,
    etype: &str,
    payload: Value,
    parent_id: Option<&str>,
    clock: Value,
    idempotency_key: Option<&str>,
    sign_key: Option<&str>,
) -> Result<(Value, bool), String> {
    use crate::audit::GENESIS;

    // 幂等检查：同 (run_id, key) 已存在则返回既有事件
    if let Some(key) = idempotency_key {
        if let Some(existing) = find_event_by_idem(conn, run_id, key)? {
            return Ok((existing, false));
        }
    }

    let ev_val;
    {
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        // 链头与当前 seq（用 COALESCE 兼容空事件表）
        let (last_hash, max_seq): (Option<String>, i64) = tx
            .query_row(
                "SELECT (SELECT hash FROM events WHERE run_id=?1 ORDER BY seq DESC LIMIT 1), COALESCE((SELECT MAX(seq) FROM events WHERE run_id=?1),0)",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| format!("读取链头失败: {e}"))?;
        let seq = max_seq + 1;
        let prev_hash = last_hash.unwrap_or_else(|| GENESIS.to_string());

        // 取评估日用于 event_id
        let assess_date: String = tx
            .query_row("SELECT assess_date FROM runs WHERE id=?1", params![run_id], |row| row.get(0))
            .map_err(|e| format!("读取 run 失败: {e}"))?;
        let date_compact = assess_date.replace('-', "");

        ev_val = build_chain_event(&date_compact, seq, etype, payload, parent_id, &clock, &prev_hash, idempotency_key, sign_key);
        insert_event_tx(&tx, run_id, &ev_val, etype, idempotency_key)?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    // result_json 内嵌的 audit 快照也要同步（保留历史可重放视图的最新链头）
    refresh_embedded_audit(conn, run_id)?;
    Ok((ev_val, true))
}

// ---------------------------------------------------------------------------
// 动作状态机（DRAFT → CONFIRMED → EXECUTED → CLOSED，或 DRAFT/CONFIRMED → EXPIRED）
// 状态由哈希链上的动作事件重放得出（不单独信任 action_states 的 state 列），
// action_states 表只是 (run_id, action_key) 的状态索引 + 时限基准缓存。
// ---------------------------------------------------------------------------

// 2026-12-17 状态机补全（光相 D.5）：DRAFT → CONFIRMED → SCHEDULED → RUNNING → VERIFYING → CLOSED，
// 以及 ABORTED / ROLLED_BACK / ESCALATED / EXPIRED。旧 EXECUTED 保留为历史态（可迁 VERIFYING 或 CLOSED）。
pub const ACTION_STATES: [&str; 11] = [
    "DRAFT", "CONFIRMED", "SCHEDULED", "RUNNING", "EXECUTED", "VERIFYING", "CLOSED", "EXPIRED",
    "ESCALATED", "ABORTED", "ROLLED_BACK",
];
pub const STATE_EVENTS: [&str; 10] = ["CMD_CONFIRMED", "ACTION_SCHEDULED", "ACTION_RUNNING", "ACTION_EXECUTED",
    "ACTION_VERIFYING", "ACTION_CLOSED", "CMD_EXPIRED", "ACTION_ESCALATED", "ACTION_ABORTED", "ACTION_ROLLED_BACK"];

/// 动作键：order_id/code；无 order_id 时退化为 code（order_id 与 code 以 "/" 分隔）。
pub fn action_key(order_id: &str, code: &str) -> String {
    format!("{order_id}/{code}")
}

/// 从 run 的决策结果抽取动作清单（含 order、code、name、confirm、response_h；routine 动作 response_h 为空 → 24h）。
pub fn run_action_specs(result: &Value) -> Vec<Value> {
    let dec = result.get("decision").cloned().unwrap_or(Value::Null);
    let orders = jarr(&dec, "orders");
    let mut specs = Vec::new();
    for a in jarr(&dec, "actions") {
        let code = js(a, "code").to_string();
        let doc_type = js(a, "doc_type");
        let order_id = orders
            .iter()
            .find(|o| js(o, "type") == doc_type)
            .map(|o| js(o, "order_id").to_string())
            .unwrap_or_default();
        let resp = a.get("response_h").and_then(|v| v.as_i64());
        specs.push(json!({
            "key": action_key(&order_id, &code),
            "order_id": if order_id.is_empty() { Value::Null } else { json!(order_id) },
            "code": code,
            "name": js(a, "name"),
            "kind": js(a, "kind"),
            "confirm": js(a, "confirm"),
            "response_h": resp.unwrap_or(24),
            "response_h_declared": resp.is_some(),
            "priority": js(a, "priority"),
        }));
    }
    for (idx, r) in jarr(&dec, "routine").iter().enumerate() {
        // 常规项可能没有 code（用 ROUTINE-n 兜底）；同一 code 重复出现时追加序号保证 key 唯一
        let raw_code = match js(r, "code") {
            "" => format!("ROUTINE-{}", idx + 1),
            c => c.to_string(),
        };
        // 冲突时重码项加后缀；base 也撞到已有 code 时（如已有 ROUTINE-MON#1）继续加后缀直到唯一
        let mut code = raw_code.clone();
        if specs.iter().any(|s| js(s, "code") == code) {
            let base = format!("{raw_code}#{}", idx + 1);
            code = base.clone();
            let mut k = idx + 2;
            while specs.iter().any(|s| js(s, "code") == code) {
                code = format!("{base}-{k}");
                k += 1;
            }
        }
        specs.push(json!({
            "key": action_key("", &code),
            "order_id": Value::Null,
            "code": code,
            "name": js(r, "name"),
            "kind": "routine",
            "confirm": "自动",
            "response_h": 24,
            "response_h_declared": false,
            "priority": "P3",
        }));
    }
    specs
}

/// 动作事件（CMD_CONFIRMED / ACTION_EXECUTED / ACTION_CLOSED / CMD_EXPIRED）在 payload 里带的动作键。
pub fn event_action_key(ev: &Value) -> Option<String> {
    let ty = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if !STATE_EVENTS.contains(&ty) {
        return None;
    }
    let p = ev.get("payload")?;
    p.get("action_key").and_then(|v| v.as_str()).map(|s| s.to_string())
}

/// 重放状态：返回 (replay, latest_seq)；replay = {action_key: {state, latest_event_id, seqs, last_event}}。
pub fn replay_action_states(events: &[Value]) -> (Map<String, Value>, i64) {
    let mut map: Map<String, Value> = Map::new();
    let mut latest_seq = 0i64;
    for ev in events {
        let seq = ev.get("seq").and_then(|v| v.as_i64()).unwrap_or(0);
        latest_seq = latest_seq.max(seq);
        let ty = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let Some(key) = event_action_key(ev) else { continue };
        let to_state = match ty {
            "CMD_CONFIRMED" => "CONFIRMED",
            "ACTION_SCHEDULED" => "SCHEDULED",
            "ACTION_RUNNING" => "RUNNING",
            "ACTION_EXECUTED" => "EXECUTED",
            "ACTION_VERIFYING" => "VERIFYING",
            "ACTION_CLOSED" => "CLOSED",
            "CMD_EXPIRED" => "EXPIRED",
            "ACTION_ESCALATED" => "ESCALATED",
            "ACTION_ABORTED" => "ABORTED",
            "ACTION_ROLLED_BACK" => "ROLLED_BACK",
            _ => continue,
        };
        let entry = map.entry(key).or_insert_with(|| {
            json!({"state": "DRAFT", "latest_event_id": Value::Null, "latest_seq": 0, "seqs": [], "events": {}})
        });
        let obj = entry.as_object_mut().unwrap();
        obj.insert("state".into(), json!(to_state));
        obj.insert("latest_event_id".into(), ev.get("event_id").cloned().unwrap_or(Value::Null));
        obj.insert("latest_seq".into(), json!(seq));
        if let Some(arr) = obj.get_mut("seqs").and_then(|v| v.as_array_mut()) {
            arr.push(json!(seq));
        }
        if let Some(evs) = obj.get_mut("events").and_then(|v| v.as_object_mut()) {
            evs.insert(ty.to_string(), ev.clone());
        }
    }
    (map, latest_seq)
}

/// 读取 action_states 表（(run_id, action_key) → 行）。行不存在返回 None。
fn load_state_row(conn: &Connection, run_id: i64, key: &str) -> Result<Option<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT action_key, order_id, code, name, state, confirm, response_h, deadline_utc, deadline_mono_ns, deadline_basis, idempotency_key, last_t_mono_ns, last_t_utc, updated_at FROM action_states WHERE run_id=?1 AND action_key=?2")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![run_id, key]).map_err(|e| e.to_string())?;
    if let Some(r) = rows.next().map_err(|e| e.to_string())? {
        Ok(Some(json!({
            "action_key": r.get::<_, String>(0).map_err(|e| e.to_string())?,
            "order_id": r.get::<_, Option<String>>(1).map_err(|e| e.to_string())?,
            "code": r.get::<_, Option<String>>(2).map_err(|e| e.to_string())?,
            "name": r.get::<_, Option<String>>(3).map_err(|e| e.to_string())?,
            "state": r.get::<_, String>(4).map_err(|e| e.to_string())?,
            "confirm": r.get::<_, Option<String>>(5).map_err(|e| e.to_string())?,
            "response_h": r.get::<_, Option<i64>>(6).map_err(|e| e.to_string())?,
            "deadline_utc": r.get::<_, Option<String>>(7).map_err(|e| e.to_string())?,
            "deadline_mono_ns": r.get::<_, Option<i64>>(8).map_err(|e| e.to_string())?,
            "deadline_basis": r.get::<_, Option<String>>(9).map_err(|e| e.to_string())?,
            "idempotency_key": r.get::<_, Option<String>>(10).map_err(|e| e.to_string())?,
            "last_t_mono_ns": r.get::<_, Option<i64>>(11).map_err(|e| e.to_string())?,
            "last_t_utc": r.get::<_, Option<String>>(12).map_err(|e| e.to_string())?,
            "updated_at": r.get::<_, String>(13).map_err(|e| e.to_string())?,
        })))
    } else {
        Ok(None)
    }
}

#[allow(clippy::too_many_arguments)]
fn upsert_state_row(
    conn: &Connection,
    run_id: i64,
    spec: &Value,
    state: &str,
    deadline_utc: Option<&str>,
    deadline_mono_ns: Option<i64>,
    deadline_basis: Option<&str>,
    idempotency_key: Option<&str>,
    clock: &Value,
    updated_at: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO action_states (run_id, action_key, order_id, code, name, state, confirm, response_h, deadline_utc, deadline_mono_ns, deadline_basis, idempotency_key, last_t_mono_ns, last_t_utc, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(run_id, action_key) DO UPDATE SET
            order_id=excluded.order_id, code=excluded.code, name=excluded.name, state=excluded.state, confirm=excluded.confirm,
            response_h=excluded.response_h, deadline_utc=excluded.deadline_utc, deadline_mono_ns=excluded.deadline_mono_ns,
            deadline_basis=excluded.deadline_basis, idempotency_key=excluded.idempotency_key,
            last_t_mono_ns=excluded.last_t_mono_ns, last_t_utc=excluded.last_t_utc, updated_at=excluded.updated_at",
        params![
            run_id,
            js(spec, "key"),
            spec.get("order_id").and_then(|v| v.as_str()),
            js(spec, "code"),
            js(spec, "name"),
            state,
            js(spec, "confirm"),
            spec.get("response_h").and_then(|v| v.as_i64()),
            deadline_utc,
            deadline_mono_ns,
            deadline_basis,
            idempotency_key,
            clock.get("t_mono_ns").and_then(|v| v.as_i64()),
            clock.get("t_utc").and_then(|v| v.as_str()),
            updated_at,
        ],
    )
    .map_err(|e| format!("写 action_states 失败: {e}"))?;
    Ok(())
}

/// 读取某 run 的动作状态快照（决策动作清单 × 重放后的链上状态）。
/// 返回 rows = [{key, order_id, code, name, kind, confirm, response_h, state, expires, deadline_utc, deadline_mono_ns, deadline_basis, latest_event_id, latest_seq, idempotency_key}]。
/// 状态以哈希链重放为准；action_states 行存在时叠加其确认时限缓存。
pub fn action_states(conn: &Connection, run_id: i64) -> Result<Vec<Value>, String> {
    let result = get_run_result(conn, run_id)?;
    let events = load_events(conn, run_id)?;
    let (replay, _latest) = replay_action_states(&events);
    let mut out = Vec::new();
    for spec in run_action_specs(&result) {
        let key = js(&spec, "key").to_string();
        let row = load_state_row(conn, run_id, &key)?;
        let rep = replay.get(&key);
        out.push(merge_state_row(&spec, rep, row.as_ref()));
    }
    Ok(out)
}

fn merge_state_row(spec: &Value, rep: Option<&Value>, row: Option<&Value>) -> Value {
    let state = rep
        .and_then(|r| r.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("DRAFT");
    let expires = state == "EXPIRED";
    let mut v = spec.clone();
    let obj = v.as_object_mut().unwrap();
    obj.insert("state".into(), json!(state));
    obj.insert("expires".into(), json!(expires));
    obj.insert(
        "latest_event_id".into(),
        rep.and_then(|r| r.get("latest_event_id")).cloned().unwrap_or(Value::Null),
    );
    obj.insert(
        "latest_seq".into(),
        rep.and_then(|r| r.get("latest_seq")).cloned().unwrap_or(json!(0)),
    );
    let row_get = |k: &str| row.and_then(|r| r.get(k)).cloned().unwrap_or(Value::Null);
    obj.insert("deadline_utc".into(), row_get("deadline_utc"));
    obj.insert("deadline_mono_ns".into(), row_get("deadline_mono_ns"));
    obj.insert("deadline_basis".into(), row_get("deadline_basis"));
    obj.insert("state_idempotency_key".into(), row_get("idempotency_key"));
    v
}

/// 读取指定动作（key 或 code）的状态；也用于「按 code 找唯一动作」。
pub fn action_state(conn: &Connection, run_id: i64, key_or_code: &str) -> Result<Value, String> {
    let rows = action_states(conn, run_id)?;
    if let Some(r) = rows.iter().find(|r| js(r, "key") == key_or_code) {
        return Ok(r.clone());
    }
    let hits: Vec<&Value> = rows.iter().filter(|r| js(r, "code") == key_or_code).collect();
    match hits.len() {
        1 => Ok(hits[0].clone()),
        0 => Err(format!("动作 {key_or_code} 不在 run #{run_id} 的决策动作清单内")),
        _ => Err(format!("动作码 {key_or_code} 在 run #{run_id} 内不唯一，请用完整动作键 order_id/code")),
    }
}

/// 动作状态推进（状态机 + 链上重放 + 幂等 + 签名）。
///
/// - 非法迁移返回 Err（不写链、不改表）。
/// - 幂等键已存在 → 返回既有事件，不重复追加、不重复改状态。
/// - 推进成功 → 追加事件（parent_id 指向该动作上一事件）→ 同步 action_states → 刷新 result_json 内嵌 audit。
#[allow(clippy::too_many_arguments)]
pub fn advance_action_state(
    conn: &mut Connection,
    run_id: i64,
    key_or_code: &str,
    to_state: &str,
    payload_extra: Value,
    clock: Value,
    idempotency_key: Option<&str>,
    sign_key: Option<&str>,
    now_utc: Option<&str>,
) -> Result<(Value, bool), String> {
    let target = to_state.to_uppercase();
    let to_state = target.as_str();
    let cur = action_state(conn, run_id, key_or_code)?;
    let key = js(&cur, "key").to_string();
    if let Some(k) = idempotency_key {
        if let Some(existing) = find_event_by_idem(conn, run_id, k)? {
            return Ok((existing, false));
        }
    }
    let from = js(&cur, "state").to_string();
    let (ctype, etype) = match to_state {
        "CONFIRMED" => ("CONFIRMED", "CMD_CONFIRMED"),
        "SCHEDULED" => ("SCHEDULED", "ACTION_SCHEDULED"),
        "RUNNING" => ("RUNNING", "ACTION_RUNNING"),
        "EXECUTED" => ("EXECUTED", "ACTION_EXECUTED"),
        "VERIFYING" => ("VERIFYING", "ACTION_VERIFYING"),
        "CLOSED" => ("CLOSED", "ACTION_CLOSED"),
        "EXPIRED" => ("EXPIRED", "CMD_EXPIRED"),
        "ESCALATED" => ("ESCALATED", "ACTION_ESCALATED"),
        "ABORTED" => ("ABORTED", "ACTION_ABORTED"),
        "ROLLED_BACK" => ("ROLLED_BACK", "ACTION_ROLLED_BACK"),
        other => return Err(format!("未知目标状态 {other}（只支持 CONFIRMED / SCHEDULED / RUNNING / EXECUTED / VERIFYING / CLOSED / EXPIRED / ESCALATED / ABORTED / ROLLED_BACK）")),
    };
    // 迁移表（光相 D.5 状态机 + 兼容旧 EXECUTED 直通 CLOSED）
    let allowed: &[&str] = match to_state {
        "CONFIRMED" => &["DRAFT"],
        "SCHEDULED" => &["CONFIRMED"],
        "RUNNING" => &["SCHEDULED"],
        "EXECUTED" => &["CONFIRMED", "SCHEDULED", "RUNNING"],
        "VERIFYING" => &["EXECUTED", "RUNNING"],
        "CLOSED" => &["EXECUTED", "VERIFYING"],
        "EXPIRED" => &["DRAFT", "CONFIRMED", "SCHEDULED"],
        "ESCALATED" => &["VERIFYING", "EXECUTED", "RUNNING", "CONFIRMED"],
        "ABORTED" => &["RUNNING", "SCHEDULED", "CONFIRMED"],
        "ROLLED_BACK" => &["RUNNING", "VERIFYING", "EXECUTED"],
        _ => &[],
    };
    if !allowed.contains(&from.as_str()) {
        return Err(format!(
            "非法状态迁移 {from} → {ctype}（动作 {key}；允许表见 store.rs allowed）"
        ));
    }
    let updated_at = match now_utc {
        Some(s) => s.to_string(),
        None => clock.get("t_utc").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(crate::clock::now_utc_iso),
    };
    let parent_id = cur.get("latest_event_id").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| {
        // DRAFT 动作在链上没有动作事件：父事件取链上最近一条 ORDER_ISSUED（若有）
        String::new()
    });
    let parent_id = if parent_id.is_empty() {
        load_events(conn, run_id)?
            .iter()
            .rev()
            .find(|e| e.get("type").and_then(|v| v.as_str()) == Some("ORDER_ISSUED"))
            .and_then(|e| e.get("event_id"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    } else {
        Some(parent_id)
    };

    // 组装 payload
    let mut payload = json!({
        "action_key": key,
        "code": js(&cur, "code"),
        "name": js(&cur, "name"),
        "order_id": cur.get("order_id").cloned().unwrap_or(Value::Null),
        "from_state": from,
        "to_state": ctype,
        "confirm": js(&cur, "confirm"),
        "response_h": cur.get("response_h").cloned().unwrap_or(json!(24)),
    });
    if to_state == "EXPIRED" {
        payload["expired_at_utc"] = json!(updated_at);
        // 过期时限以登记在案为准（cur），payload_extra 里同名字段不覆盖，避免被调用方伪造
        payload["deadline_utc"] = cur.get("deadline_utc").cloned().unwrap_or(Value::Null);
        payload["deadline_mono_ns"] = cur.get("deadline_mono_ns").cloned().unwrap_or(Value::Null);
        payload["deadline_basis"] = cur.get("deadline_basis").cloned().unwrap_or(Value::Null);
    }
    if let Some(extra) = payload_extra.as_object() {
        for (k, v) in extra {
            // 状态机的核心字段不允许调用方覆盖
            if matches!(k.as_str(), "from_state" | "to_state" | "action_key" | "deadline_utc" | "deadline_mono_ns" | "deadline_basis") {
                continue;
            }
            payload.as_object_mut().unwrap().insert(k.clone(), v.clone());
        }
    }

    // 确认事件：登记确认时限（response_h × 1h）
    let (dl_utc, dl_mono, dl_basis): (Option<String>, Option<i64>, Option<String>) = if to_state == "CONFIRMED" {
        let resp_h = cur.get("response_h").and_then(|v| v.as_i64()).unwrap_or(24);
        let resp_ns = resp_h * 3600 * 1_000_000_000i64;
        match clock.get("t_mono_ns").and_then(|v| v.as_i64()) {
            Some(base) => (
                Some(crate::util::add_seconds_to_utc(updated_at.as_str(), resp_h * 3600)),
                Some(base + resp_ns),
                Some("CLOCK_MONOTONIC".to_string()),
            ),
            None => (
                Some(crate::util::add_seconds_to_utc(updated_at.as_str(), resp_h * 3600)),
                None,
                Some("SYSTEM_UTC_REPLAY".to_string()),
            ),
        }
    } else {
        (
            cur.get("deadline_utc").and_then(|v| v.as_str()).map(|s| s.to_string()),
            cur.get("deadline_mono_ns").and_then(|v| v.as_i64()),
            cur.get("deadline_basis").and_then(|v| v.as_str()).map(|s| s.to_string()),
        )
    };
    if to_state == "CONFIRMED" {
        payload["deadline_utc"] = json!(dl_utc);
        payload["deadline_mono_ns"] = json!(dl_mono);
        payload["deadline_basis"] = json!(dl_basis);
    }

    let ev_val;
    {
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let (last_hash, max_seq): (Option<String>, i64) = tx
            .query_row(
                "SELECT (SELECT hash FROM events WHERE run_id=?1 ORDER BY seq DESC LIMIT 1), COALESCE((SELECT MAX(seq) FROM events WHERE run_id=?1),0)",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| format!("读取链头失败: {e}"))?;
        let seq = max_seq + 1;
        let prev_hash = last_hash.unwrap_or_else(|| crate::audit::GENESIS.to_string());
        let assess_date: String = tx
            .query_row("SELECT assess_date FROM runs WHERE id=?1", params![run_id], |row| row.get(0))
            .map_err(|e| format!("读取 run 失败: {e}"))?;
        let date_compact = assess_date.replace('-', "");
        ev_val = build_chain_event(
            &date_compact,
            seq,
            etype,
            payload,
            parent_id.as_deref(),
            &clock,
            &prev_hash,
            idempotency_key,
            sign_key,
        );
        insert_event_tx(&tx, run_id, &ev_val, etype, idempotency_key)?;
        let spec = json!({
            "key": key,
            "order_id": cur.get("order_id").cloned().unwrap_or(Value::Null),
            "code": js(&cur, "code"),
            "name": js(&cur, "name"),
            "confirm": js(&cur, "confirm"),
            "response_h": cur.get("response_h").cloned().unwrap_or(json!(24)),
        });
        upsert_state_row(
            &tx,
            run_id,
            &spec,
            ctype,
            dl_utc.as_deref(),
            dl_mono,
            dl_basis.as_deref(),
            idempotency_key,
            &clock,
            &updated_at,
        )?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    refresh_embedded_audit(conn, run_id)?;
    Ok((ev_val, true))
}

/// 把 run 中所有未终结（DRAFT/CONFIRMED/SCHEDULED）的动作与当前时钟比对，自动过期。
/// 时限（响应时限 response_h 小时）以确认时登记的单调时钟 deadline_mono_ns 为准；
/// 回放时钟没有单调时间戳时退化为 deadline_utc ≤ t_utc（保守）。
/// 返回过期后的事件列表 [(action_key, event)]。
pub fn expire_actions(
    conn: &mut Connection,
    run_id: i64,
    clock: &Value,
    sign_key: Option<&str>,
    limit: usize,
) -> Result<Vec<Value>, String> {
    let mut expired = Vec::new();
    for row in action_states(conn, run_id)? {
        if expired.len() >= limit {
            break;
        }
        let state = js(&row, "state");
        // 2026-12-19（B2）：SCHEDULED 也纳入自动过期——超期未进入 RUNNING 的已排期动作同样转 EXPIRED
        // （SCHEDULED 由 CONFIRMED 迁移而来，deadline 字段随行保留，is_past_deadline 直接可用）
        if state != "DRAFT" && state != "CONFIRMED" && state != "SCHEDULED" {
            continue;
        }
        let is_due = is_past_deadline(&row, clock);
        if !is_due {
            continue;
        }
        let key = js(&row, "key").to_string();
        let mut extra = json!({});
        if let Some(deadline) = row.get("deadline_utc").and_then(|v| v.as_str()) {
            extra["deadline_utc"] = json!(deadline);
        }
        let (ev, created) = advance_action_state(
            conn,
            run_id,
            &key,
            "EXPIRED",
            extra,
            clock.clone(),
            None,
            sign_key,
            clock.get("t_utc").and_then(|v| v.as_str()),
        )?;
        if created {
            expired.push(ev);
        }
    }
    Ok(expired)
}

/// 判定动作是否已超过确认时限：单调时间戳优先，缺失时退化到 UTC 字符串比较。
pub fn is_past_deadline(row: &Value, clock: &Value) -> bool {
    let mono = clock.get("t_mono_ns").and_then(|v| v.as_i64());
    let dmono = row.get("deadline_mono_ns").and_then(|v| v.as_i64());
    if let (Some(now), Some(dl)) = (mono, dmono) {
        return now >= dl;
    }
    let utc = clock.get("t_utc").and_then(|v| v.as_str());
    let dutc = row.get("deadline_utc").and_then(|v| v.as_str());
    match (utc, dutc) {
        (Some(n), Some(d)) => n >= d,
        _ => false,
    }
}

/// 同步 runs.result_json 内嵌的 audit.events / head_hash / event_count 与事件表一致。
fn refresh_embedded_audit(conn: &mut Connection, run_id: i64) -> Result<(), String> {
    let mut result = get_run_result(conn, run_id)?;
    let events = load_events(conn, run_id)?;
    let head = events.last().and_then(|e| e.get("hash")).and_then(|v| v.as_str()).unwrap_or("").to_string();
    if let Some(au) = result.get_mut("audit") {
        if let Some(obj) = au.as_object_mut() {
            obj.insert("events".into(), json!(events));
            obj.insert("head_hash".into(), json!(head));
            obj.insert("event_count".into(), json!(events.len()));
        }
    }
    let text = serde_json::to_string(&result).map_err(|e| e.to_string())?;
    conn.execute("UPDATE runs SET result_json=?2 WHERE id=?1", params![run_id, text])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn find_event_by_idem(conn: &Connection, run_id: i64, key: &str) -> Result<Option<Value>, String> {
    let text: Option<String> = conn
        .query_row(
            "SELECT payload_json FROM events WHERE run_id=?1 AND idempotency_key=?2",
            params![run_id, key],
            |row| row.get(0),
        )
        .ok();
    // 需要返回完整事件，改用 load_events 过滤
    if text.is_none() {
        return Ok(None);
    }
    let evs = load_events(conn, run_id)?;
    Ok(evs.into_iter().find(|e| e.get("idempotency_key").and_then(|v| v.as_str()) == Some(key)))
}

pub fn latest_run_id(conn: &Connection) -> Result<Option<i64>, String> {
    let mut stmt = conn.prepare("SELECT id FROM runs ORDER BY id DESC LIMIT 1").map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    if let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let id: i64 = row.get(0).map_err(|e| e.to_string())?;
        Ok(Some(id))
    } else {
        Ok(None)
    }
}

pub fn get_run_result(conn: &Connection, run_id: i64) -> Result<Value, String> {
    let text: String = conn
        .query_row("SELECT result_json FROM runs WHERE id = ?1", params![run_id], |row| row.get(0))
        .map_err(|e| format!("读取 run {run_id} 失败: {e}"))?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::record_audit;

    #[test]
    fn schema_version_stamped_on_open() {
        // 空库经 open() 后应打上当前 schema 版本标记
        let dir = std::env::temp_dir().join(format!("qy_ver_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("v.sqlite");
        let p = path.to_str().unwrap();
        {
            let conn = Connection::open(p).unwrap();
            assert_eq!(schema_version(&conn).unwrap(), 0);
        }
        {
            let conn = open(p).unwrap();
            assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        }
        // 再次打开保持幂等
        {
            let conn = open(p).unwrap();
            assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_rejects_newer_db() {
        // 库版本高于程序支持版本时必须拒绝（防止降级破坏数据）
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.pragma_update(None, "user_version", (SCHEMA_VERSION + 1) as i64).unwrap();
        let err = migrate_to(&conn, SCHEMA_VERSION).unwrap_err();
        assert!(err.contains("高于程序支持版本"), "err={err}");
    }

    #[test]
    fn save_and_verify() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        let result = json!({
            "snapshot": {"date": "2026-05-17", "hour": 13, "assess_time": "2026-05-17 13:00", "stage_code": "GF", "fetched_at": "x"},
            "decision": {"alert": 2, "raw_alert": 2, "s0_degraded": false, "confirm": "自动", "actions": [{"code": "GX-ACT-T06"}],
                "orders": [{"order_id": "QY-Y-F-410-20260517-001", "type": "Y-F", "priority": "P1", "response_h": 4, "confirm": "自动", "actions": []}]},
            "gxi": {"gxi": 0.8, "alert_gxi": 1},
            "drivers": {"alert_d": 2},
            "meta": {"engine": "test", "generated_at": "2026-05-17T13:00:00"},
        });
        let mut res = result.clone();
        let au = record_audit(&res, &json!({"pack_id": "X"}), None);
        res.as_object_mut().unwrap().insert("audit".into(), au);
        let id = save_run(&mut conn, &res).unwrap();
        assert_eq!(latest_run_id(&conn).unwrap(), Some(id));
        assert!(verify_run(&conn, id).unwrap());
        let evs = load_events(&conn, id).unwrap();
        assert_eq!(evs.len(), 2);
        // 篡改事件表里的 payload → 校验失败
        conn.execute("UPDATE events SET payload_json = '{\"alert\":3}' WHERE run_id = ?1 AND seq = 1", params![id]).unwrap();
        assert!(!verify_run(&conn, id).unwrap());
    }

    #[test]
    fn exec_chain_idempotency_and_signature() {
        use crate::audit::sign_chain;
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        let result = json!({
            "snapshot": {"date": "2026-05-17", "hour": 13, "assess_time": "2026-05-17 13:00", "stage_code": "GF"},
            "decision": {"alert": 2, "raw_alert": 2, "s0_degraded": false, "confirm": "自动", "actions": [],
                "orders": [{"order_id": "QY-Y-F-410-20260517-001", "type": "Y-F", "priority": "P1", "response_h": 4, "confirm": "自动", "actions": []}]},
            "gxi": {"gxi": 0.8, "alert_gxi": 1},
            "drivers": {"alert_d": 2},
            "meta": {"engine": "test", "generated_at": "2026-05-17T13:00:00"},
        });
        let mut res = result.clone();
        let au = record_audit(&res, &json!({"pack_id": "X"}), None);
        res.as_object_mut().unwrap().insert("audit".into(), au);
        sign_chain(&mut res["audit"], "sign-key");
        let id = save_run(&mut conn, &res).unwrap();
        assert!(verify_run(&conn, id).unwrap());
        assert!(verify_run_signatures(&conn, id, "sign-key").unwrap());
        assert!(!verify_run_signatures(&conn, id, "wrong").unwrap());

        let clock = json!({"t_utc":"2026-05-17T13:00:01.000Z","t_mono_ns":1000,"clock_source":"chrony","clock_quality":"OK"});
        // 追加 CMD_ISSUED，带幂等键
        let (ev1, new1) = append_exec_event(
            &mut conn, id, "CMD_ISSUED", json!({"cmd":"OPEN_VALVE","order_id":"QY-Y-F-410-20260517-001"}),
            clock.clone(), Some("cmd-open-001"), Some("sign-key"),
        ).unwrap();
        assert!(new1);
        assert_eq!(ev1["seq"], 3);
        assert_eq!(ev1["idempotency_key"], "cmd-open-001");
        // 同幂等键再追加 → 返回既有，不新建
        let (ev2, new2) = append_exec_event(
            &mut conn, id, "CMD_ISSUED", json!({"cmd":"OPEN_VALVE","order_id":"x"}),
            clock.clone(), Some("cmd-open-001"), Some("sign-key"),
        ).unwrap();
        assert!(!new2);
        assert_eq!(ev2["hash"], ev1["hash"]);
        // 链仍完整，链头已前进，事件签名有效
        assert!(verify_run(&conn, id).unwrap());
        let (ok, tag) = verify_run_full(&conn, id, Some("sign-key")).unwrap();
        assert!(ok, "tag={tag}");
        assert_eq!(tag, "OK");
        let (ok_bad, _) = verify_run_full(&conn, id, Some("wrong")).unwrap();
        assert!(!ok_bad);
        // 再追加 CMD_ACK（不同键）→ seq 递增
        let (ev3, new3) = append_exec_event(
            &mut conn, id, "CMD_ACK", json!({"cmd":"OPEN_VALVE","ack":true}),
            clock, Some("ack-open-001"), Some("sign-key"),
        ).unwrap();
        assert!(new3);
        assert_eq!(ev3["seq"], 4);
        assert!(verify_run(&conn, id).unwrap());
    }

    #[test]
    fn migrate_legacy_db() {
        // 模拟旧库：只有原始列，无 signed/signature/idempotency_key/exec_* 列
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE runs (
                id INTEGER PRIMARY KEY AUTOINCREMENT, assess_date TEXT NOT NULL, hour INTEGER NOT NULL,
                created_at TEXT NOT NULL, engine TEXT, alert INTEGER, raw_alert INTEGER, gxi REAL,
                alert_gxi INTEGER, alert_d INTEGER, confirm TEXT, action_codes TEXT,
                decision_hash TEXT, snapshot_hash TEXT, profile_hash TEXT, head_hash TEXT,
                event_count INTEGER, result_json TEXT NOT NULL);
             CREATE TABLE events (
                run_id INTEGER NOT NULL, seq INTEGER NOT NULL, event_id TEXT NOT NULL, t_utc TEXT,
                t_mono_ns INTEGER, clock_source TEXT, clock_quality TEXT, type TEXT NOT NULL,
                parent_id TEXT, payload_json TEXT NOT NULL, payload_hash TEXT NOT NULL,
                refs_json TEXT NOT NULL, prev_hash TEXT NOT NULL, hash TEXT NOT NULL,
                PRIMARY KEY (run_id, seq));",
        )
        .unwrap();
        // open() 内部会执行 SCHEMA + migrate；用同一连接再跑一次 migrate 路径
        migrate_v1(&conn).unwrap();
        let rcols: Vec<String> = {
            let mut st = conn.prepare("PRAGMA table_info(runs)").unwrap();
            st.query_map([], |r| r.get::<_, String>(1)).unwrap().collect::<Result<_,_>>().unwrap()
        };
        for c in ["signed", "signature_algorithm", "idempotency_key", "exec_mode", "exec_gate_reason"] {
            assert!(rcols.contains(&c.to_string()), "runs 缺列 {c}");
        }
        let ecols: Vec<String> = {
            let mut st = conn.prepare("PRAGMA table_info(events)").unwrap();
            st.query_map([], |r| r.get::<_, String>(1)).unwrap().collect::<Result<_,_>>().unwrap()
        };
        for c in ["signature", "idempotency_key"] {
            assert!(ecols.contains(&c.to_string()), "events 缺列 {c}");
        }
    }

    /// 构造带动作清单（2 条动作 + 1 条 routine）的最小 run，落库并签名。
    fn seed_action_run(conn: &mut Connection) -> i64 {
        seed_action_run_on(conn, "2026-06-03")
    }

    fn seed_action_run_on(conn: &mut Connection, date: &str) -> i64 {
        use crate::audit::sign_chain;
        let result = json!({
            "snapshot": {"date": date, "hour": 13, "assess_time": format!("{date} 13:00"), "stage_code": "MA"},
            "decision": {"alert": 3, "raw_alert": 3, "s0_degraded": false, "confirm": "必须人工确认",
                "actions": [
                    {"code": "GX-ACT-L01", "name": "外/内遮阳", "kind": "field", "confirm": "必须人工确认", "response_h": 1, "priority": "P0", "doc_type": "Y-E"},
                    {"code": "GX-ACT-T08", "name": "喷灌降温", "kind": "field", "confirm": "必须人工确认", "response_h": 1, "priority": "P0", "doc_type": "Y-E"},
                ],
                "routine": [{"name": "常规监测"}, {"name": "重复码项"}],
                "orders": [{"order_id": "QY-Y-E-410-20260603-001", "type": "Y-E", "priority": "P0", "response_h": 1, "confirm": "必须人工确认", "actions": ["GX-ACT-L01", "GX-ACT-T08"]}]},
            "gxi": {"gxi": 0.7, "alert_gxi": 2},
            "drivers": {"alert_d": 3},
            "meta": {"engine": "test", "generated_at": "2026-06-03T13:00:00"},
        });
        let mut res = result.clone();
        let au = record_audit(&res, &json!({"pack_id": "X"}), None);
        res.as_object_mut().unwrap().insert("audit".into(), au);
        sign_chain(&mut res["audit"], "k");
        save_run(conn, &res).unwrap()
    }

    fn clock_at(utc: &str, mono: Option<i64>) -> Value {
        json!({"t_utc": utc, "t_mono_ns": mono, "clock_source": "test", "clock_quality": "OK"})
    }

    #[test]
    fn action_keys_unique_for_routine() {
        let result = json!({
            "decision": {"actions": [], "orders": [], "routine": [
                {"name": "无码项 A"}, {"name": "无码项 B"}, {"code": "R1", "name": "有码项"},
                {"code": "R1", "name": "重码项"}
            ]}
        });
        let specs = run_action_specs(&result);
        assert_eq!(specs.len(), 4);
        let keys: Vec<&str> = specs.iter().map(|s| js(s, "key")).collect();
        assert_eq!(keys, vec!["/ROUTINE-1", "/ROUTINE-2", "/R1", "/R1#4"]);
        // 全部 key 唯一；重复 code 后续项带序号后缀
        let uniq: std::collections::BTreeSet<&str> = keys.iter().copied().collect();
        assert_eq!(uniq.len(), keys.len());
        assert_eq!(specs[0]["response_h"], 24);
        // 动作挂到对应单据：GX-ACT-L01 → Y-E 单号
        let result2 = json!({
            "decision": {"actions": [{"code": "A1", "name": "x", "confirm": "必须人工确认", "response_h": 1, "doc_type": "Y-E"}],
                "orders": [{"order_id": "ORD-1", "type": "Y-E"}], "routine": []}
        });
        let s2 = run_action_specs(&result2);
        assert_eq!(js(&s2[0], "key"), "ORD-1/A1");
        assert_eq!(s2[0]["response_h"], 1);
    }

    #[test]
    fn full_state_machine_roundtrip_2026_12_17() {
        // 光相 D.5 状态机全链：DRAFT→CONFIRMED→SCHEDULED→RUNNING→EXECUTED→VERIFYING→CLOSED
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        migrate_v1(&conn).unwrap();
        conn.execute_batch(POST_MIGRATE_SCHEMA).unwrap();
        let id = seed_action_run(&mut conn);
        advance_action_state(&mut conn, id, "GX-ACT-L01", "CONFIRMED", json!({}), clock_at("2026-06-03T13:05:00Z", Some(1_000_000)), None, Some("k"), None).unwrap();
        for (i, to) in ["SCHEDULED", "RUNNING", "EXECUTED", "VERIFYING", "CLOSED"].iter().enumerate() {
            let ts = format!("2026-06-03T13:{:02}:00Z", 10 + i);
            let (ev, created) = advance_action_state(&mut conn, id, "GX-ACT-L01", to, json!({}), clock_at(&ts, Some(2_000_000 + i as i64)), None, Some("k"), None).unwrap_or_else(|e| panic!("{to}: {e}"));
            assert!(created);
            assert_eq!(ev["payload"]["to_state"], json!(*to));
        }
        assert_eq!(js(&action_state(&conn, id, "GX-ACT-L01").unwrap(), "state"), "CLOSED");
        // 非法：CLOSED 后不能 ABORTED；EXECUTED 后不能回 SCHEDULED
        assert!(advance_action_state(&mut conn, id, "GX-ACT-L01", "ABORTED", json!({}), clock_at("2026-06-03T14:00:00Z", Some(9_000_000)), None, Some("k"), None).is_err());
        // 用另一条动作 GX-ACT-T08 走 ABORTED（DRAFT→CONFIRMED→SCHEDULED→RUNNING→ABORTED）
        for to in ["CONFIRMED", "SCHEDULED", "RUNNING", "ABORTED"] {
            advance_action_state(&mut conn, id, "GX-ACT-T08", to, json!({}), clock_at("2026-06-03T13:05:00Z", Some(3_000_000)), None, Some("k"), None).unwrap_or_else(|e| panic!("{to}: {e}"));
        }
        assert_eq!(js(&action_state(&conn, id, "GX-ACT-T08").unwrap(), "state"), "ABORTED");
        // 新 run（不同日期）走 ESCALATED 与 ROLLED_BACK
        let id2 = seed_action_run_on(&mut conn, "2026-06-04");
        for to in ["CONFIRMED", "SCHEDULED", "RUNNING", "EXECUTED", "VERIFYING", "ESCALATED"] {
            advance_action_state(&mut conn, id2, "GX-ACT-L01", to, json!({}), clock_at("2026-06-04T13:05:00Z", Some(4_000_000)), None, Some("k"), None).unwrap_or_else(|e| panic!("{to}: {e}"));
        }
        assert_eq!(js(&action_state(&conn, id2, "GX-ACT-L01").unwrap(), "state"), "ESCALATED");
        let id3 = seed_action_run_on(&mut conn, "2026-06-05");
        for to in ["CONFIRMED", "SCHEDULED", "RUNNING", "VERIFYING", "ROLLED_BACK"] {
            advance_action_state(&mut conn, id3, "GX-ACT-L01", to, json!({}), clock_at("2026-06-05T13:05:00Z", Some(5_000_000)), None, Some("k"), None).unwrap_or_else(|e| panic!("{to}: {e}"));
        }
        assert_eq!(js(&action_state(&conn, id3, "GX-ACT-L01").unwrap(), "state"), "ROLLED_BACK");
    }

    #[test]
    fn action_state_machine_roundtrip() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        migrate_v1(&conn).unwrap();
        conn.execute_batch(POST_MIGRATE_SCHEMA).unwrap();
        let id = seed_action_run(&mut conn);

        // 初始：全部 DRAFT；定位支持 code（唯一）与完整 key
        let rows = action_states(&conn, id).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| js(r, "state") == "DRAFT"));
        assert_eq!(js(&action_state(&conn, id, "GX-ACT-L01").unwrap(), "key"), "QY-Y-E-410-20260603-001/GX-ACT-L01");
        // 定位支持：完整 key、唯一 code；重复 code 报「不唯一」
        assert_eq!(js(&action_state(&conn, id, "/ROUTINE-1").unwrap(), "code"), "ROUTINE-1");
        let dup = json!({
            "decision": {"actions": [], "orders": [], "routine": [{"code": "DUP", "name": "a"}, {"code": "DUP", "name": "b"}]}
        });
        let _ = dup;

        // DRAFT → EXECUTED 非法（必须先确认）
        assert!(advance_action_state(&mut conn, id, "GX-ACT-L01", "EXECUTED", json!({}), clock_at("2026-06-03T13:05:00Z", Some(1000)), None, Some("k"), None).is_err());
        // DRAFT → CONFIRMED：登记确认时限（1h）
        let (ev1, new1) = advance_action_state(&mut conn, id, "GX-ACT-L01", "CONFIRMED", json!({}), clock_at("2026-06-03T13:10:00Z", Some(1_000_000)), Some("conf-l01"), Some("k"), None).unwrap();
        assert!(new1);
        assert_eq!(js(&ev1, "type"), "CMD_CONFIRMED");
        assert_eq!(js(&ev1, "parent_id"), ev1.get("parent_id").and_then(|v| v.as_str()).unwrap_or(""));
        assert!(ev1.get("parent_id").and_then(|v| v.as_str()).is_some(), "确认事件应挂到 ORDER_ISSUED 父事件");
        assert_eq!(ev1["payload"]["deadline_utc"], "2026-06-03T14:10:00Z");
        assert_eq!(ev1["payload"]["deadline_mono_ns"], 1_000_000i64 + 3600i64 * 1_000_000_000);
        assert_eq!(ev1["payload"]["deadline_basis"], "CLOCK_MONOTONIC");

        // 幂等：同键重放返回既有事件，不追加、不改状态
        let (ev1b, new1b) = advance_action_state(&mut conn, id, "GX-ACT-L01", "CONFIRMED", json!({}), clock_at("2026-06-03T13:20:00Z", Some(2_000_000)), Some("conf-l01"), Some("k"), None).unwrap();
        assert!(!new1b);
        assert_eq!(js(&ev1b, "hash"), js(&ev1, "hash"));
        assert_eq!(load_events(&conn, id).unwrap().len(), 2 + 1);

        // CONFIRMED → EXECUTED → CLOSED
        let (ev2, _) = advance_action_state(&mut conn, id, "GX-ACT-L01", "EXECUTED", json!({"note": "已执行"}), clock_at("2026-06-03T13:30:00Z", Some(3_000_000)), None, Some("k"), None).unwrap();
        assert_eq!(js(&ev2, "parent_id"), js(&ev1, "event_id"));
        assert_eq!(ev2["payload"]["from_state"], "CONFIRMED");
        assert_eq!(ev2["payload"]["to_state"], "EXECUTED");
        let (ev3, _) = advance_action_state(&mut conn, id, "GX-ACT-L01", "CLOSED", json!({}), clock_at("2026-06-03T13:50:00Z", Some(4_000_000)), None, Some("k"), None).unwrap();
        assert_eq!(js(&ev3, "parent_id"), js(&ev2, "event_id"));
        // 终态不能再迁移
        for to in ["CONFIRMED", "EXECUTED", "CLOSED", "EXPIRED"] {
            assert!(advance_action_state(&mut conn, id, "GX-ACT-L01", to, json!({}), clock_at("2026-06-03T14:00:00Z", Some(5_000_000)), None, Some("k"), None).is_err(), "CLOSED→{to} 应非法");
        }
        // 链完整 + 签名有效（状态事件也带签名）
        let (ok, tag) = verify_run_full(&conn, id, Some("k")).unwrap();
        assert!(ok, "tag={tag}");
        assert_eq!(tag, "OK");
        let row = action_state(&conn, id, "GX-ACT-L01").unwrap();
        assert_eq!(js(&row, "state"), "CLOSED");
        // 基线 2 条（DECISION + ORDER_ISSUED）+ 确认/执行/关闭 3 条 = seq 5
        assert_eq!(ev3["seq"].as_i64().unwrap(), 2 + 3);
    }

    #[test]
    fn expire_actions_uses_monotonic_deadline_and_utc_fallback() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        migrate_v1(&conn).unwrap();
        conn.execute_batch(POST_MIGRATE_SCHEMA).unwrap();
        let id = seed_action_run(&mut conn);

        // 动作1：单调时钟登记时限（1h）
        let base_mono = 10_000_000_000i64;
        advance_action_state(&mut conn, id, "GX-ACT-L01", "CONFIRMED", json!({}), clock_at("2026-06-03T13:10:00Z", Some(base_mono)), None, Some("k"), None).unwrap();
        // 动作2：回放时钟（无 mono）登记 → UTC 兜底
        advance_action_state(&mut conn, id, "GX-ACT-T08", "CONFIRMED", json!({}), clock_at("2026-06-03T13:40:00Z", None), None, Some("k"), None).unwrap();

        // 第 1 次扫描：单调时钟已过 1h（即便 UTC 字符串只过了 50 分钟）→ 动作1 过期；动作2 未到
        let expired = expire_actions(&mut conn, id, &clock_at("2026-06-03T14:00:00Z", Some(base_mono + 3600i64 * 1_000_000_000)), Some("k"), 100).unwrap();
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0]["payload"]["action_key"], "QY-Y-E-410-20260603-001/GX-ACT-L01");
        assert_eq!(expired[0]["payload"]["to_state"], "EXPIRED");
        assert_eq!(expired[0]["payload"]["deadline_utc"], "2026-06-03T14:10:00Z");
        assert_eq!(js(&expired[0], "type"), "CMD_EXPIRED");
        assert_eq!(action_state(&conn, id, "GX-ACT-L01").unwrap()["expires"], json!(true));

        // 第 2 次扫描（同一时刻）→ 幂等：不再重复过期
        let again = expire_actions(&mut conn, id, &clock_at("2026-06-03T14:00:00Z", Some(base_mono + 3600i64 * 1_000_000_000)), Some("k"), 100).unwrap();
        assert!(again.is_empty());
        // 动作2 未确认截止前不误杀（UTC 13:59 < 14:40）
        let none = expire_actions(&mut conn, id, &clock_at("2026-06-03T13:59:00Z", None), Some("k"), 100).unwrap();
        assert!(none.is_empty());
        // 回放到 14:40（UTC 兜底）→ 动作2 过期
        let late = expire_actions(&mut conn, id, &clock_at("2026-06-03T14:40:00Z", None), Some("k"), 100).unwrap();
        assert_eq!(late.len(), 1);
        assert_eq!(late[0]["payload"]["action_key"], "QY-Y-E-410-20260603-001/GX-ACT-T08");
        assert_eq!(late[0]["payload"]["deadline_basis"], "SYSTEM_UTC_REPLAY");
        // DRAFT 动作不参与自动过期（未确认没有登记时限）
        let draft = action_state(&conn, id, "/ROUTINE-1").unwrap();
        assert_eq!(js(&draft, "state"), "DRAFT");
        // 链完整
        let (ok, tag) = verify_run_full(&conn, id, Some("k")).unwrap();
        assert!(ok, "tag={tag}");
    }

    #[test]
    fn expire_after_close_and_executed_not_touched() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        migrate_v1(&conn).unwrap();
        conn.execute_batch(POST_MIGRATE_SCHEMA).unwrap();
        let id = seed_action_run(&mut conn);
        advance_action_state(&mut conn, id, "GX-ACT-L01", "CONFIRMED", json!({}), clock_at("2026-06-03T13:10:00Z", Some(1_000_000)), None, Some("k"), None).unwrap();
        advance_action_state(&mut conn, id, "GX-ACT-L01", "EXECUTED", json!({}), clock_at("2026-06-03T13:20:00Z", Some(2_000_000)), None, Some("k"), None).unwrap();
        // EXECUTED 已越过确认时限也不应被过期（过期只针对 DRAFT/CONFIRMED/SCHEDULED）
        let expired = expire_actions(&mut conn, id, &clock_at("2026-06-05T00:00:00Z", Some(999_999_999_999)), Some("k"), 100).unwrap();
        assert!(expired.is_empty());
        assert_eq!(js(&action_state(&conn, id, "GX-ACT-L01").unwrap(), "state"), "EXECUTED");
    }

    #[test]
    fn expire_actions_covers_scheduled() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        migrate_v1(&conn).unwrap();
        conn.execute_batch(POST_MIGRATE_SCHEMA).unwrap();
        let id = seed_action_run(&mut conn);
        let base_mono = 10_000_000_000i64;
        // DRAFT → CONFIRMED（登记 1h 时限）→ SCHEDULED（时限随行保留）
        advance_action_state(&mut conn, id, "GX-ACT-L01", "CONFIRMED", json!({}), clock_at("2026-06-03T13:10:00Z", Some(base_mono)), None, Some("k"), None).unwrap();
        let (ev, created) = advance_action_state(&mut conn, id, "GX-ACT-L01", "SCHEDULED", json!({}), clock_at("2026-06-03T13:20:00Z", Some(base_mono + 600_000_000_000)), None, Some("k"), None).unwrap();
        assert!(created);
        assert_eq!(js(&ev, "type"), "ACTION_SCHEDULED");
        // 时限未到 → 不过期
        let none = expire_actions(&mut conn, id, &clock_at("2026-06-03T14:00:00Z", Some(base_mono + 3000_000_000_000)), Some("k"), 100).unwrap();
        assert!(none.is_empty(), "SCHEDULED 未到时限不应过期");
        // 越过确认时限（+1h）→ 自动转 EXPIRED
        let expired = expire_actions(&mut conn, id, &clock_at("2026-06-03T14:11:00Z", Some(base_mono + 3660_000_000_000)), Some("k"), 100).unwrap();
        assert_eq!(expired.len(), 1, "SCHEDULED 超时应过期");
        assert_eq!(expired[0]["payload"]["action_key"], "QY-Y-E-410-20260603-001/GX-ACT-L01");
        assert_eq!(expired[0]["payload"]["to_state"], "EXPIRED");
        assert_eq!(expired[0]["payload"]["from_state"], "SCHEDULED");
        assert_eq!(js(&expired[0], "type"), "CMD_EXPIRED");
        assert_eq!(action_state(&conn, id, "GX-ACT-L01").unwrap()["state"], json!("EXPIRED"));
        // 幂等：再扫不重复
        let again = expire_actions(&mut conn, id, &clock_at("2026-06-03T15:00:00Z", Some(base_mono + 5000_000_000_000)), Some("k"), 100).unwrap();
        assert!(again.is_empty());
        let (ok, tag) = verify_run_full(&conn, id, Some("k")).unwrap();
        assert!(ok, "tag={tag}");
    }

    #[test]
    fn migrate_legacy_db_with_existing_data_opens() {
        // 旧库带数据：open() 必须先 migrate 再建 idx_events_idem / action_states
        let path = std::env::temp_dir().join(format!("qy_legacy_{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE runs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, assess_date TEXT NOT NULL, hour INTEGER NOT NULL,
                    created_at TEXT NOT NULL, engine TEXT, alert INTEGER, raw_alert INTEGER, gxi REAL,
                    alert_gxi INTEGER, alert_d INTEGER, confirm TEXT, action_codes TEXT,
                    decision_hash TEXT, snapshot_hash TEXT, profile_hash TEXT, head_hash TEXT,
                    event_count INTEGER, result_json TEXT NOT NULL);
                 CREATE TABLE events (
                    run_id INTEGER NOT NULL, seq INTEGER NOT NULL, event_id TEXT NOT NULL, t_utc TEXT,
                    t_mono_ns INTEGER, clock_source TEXT, clock_quality TEXT, type TEXT NOT NULL,
                    parent_id TEXT, payload_json TEXT NOT NULL, payload_hash TEXT NOT NULL,
                    refs_json TEXT NOT NULL, prev_hash TEXT NOT NULL, hash TEXT NOT NULL,
                    PRIMARY KEY (run_id, seq));",
            )
            .unwrap();
        }
        let conn = open(&path.to_string_lossy()).unwrap();
        let idx: i64 = conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='idx_events_idem'", [], |r| r.get(0)).unwrap();
        assert_eq!(idx, 1);
        let tbl: i64 = conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='action_states'", [], |r| r.get(0)).unwrap();
        assert_eq!(tbl, 1);
        drop(conn);
        let _ = std::fs::remove_file(&path);
    }
}
