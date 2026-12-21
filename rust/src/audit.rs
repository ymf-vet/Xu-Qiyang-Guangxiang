//! 运行时审计（数据层）：哈希链事件表 + 可重放哈希（对应 Python `engine/audit.py`）。
//!
//! 事件字段：event_id / seq / t_utc / t_mono_ns / clock_source / clock_quality / type /
//! parent_id / payload / payload_hash / refs / prev_hash / hash。

use serde_json::{json, Map, Value};

use crate::sha256::{hmac_sha256_hex, sha256_hex_str};

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const EVENT_TYPES: [&str; 17] = [
    "DECISION",
    "ORDER_ISSUED",
    "CMD_ISSUED",
    "CMD_ACK",
    "ACTUATOR_ON",
    "ACTUATOR_OFF",
    "RECEIPT",
    // 动作状态机事件（2026-12-16）：确认 / 执行 / 完成 / 过期，全部追加到同一条哈希链。
    "CMD_CONFIRMED",
    "ACTION_EXECUTED",
    "ACTION_CLOSED",
    "CMD_EXPIRED",
    // 2026-12-19 补全（B2 测试暴露）：光相 D.5 状态机其余 6 个事件类型此前漏登记，
    // 导致 verify_chain 对经过 SCHEDULED/RUNNING/VERIFYING/ESCALATED/ABORTED/ROLLED_BACK 的 run 判 HASH_CHAIN。
    "ACTION_SCHEDULED",
    "ACTION_RUNNING",
    "ACTION_VERIFYING",
    "ACTION_ESCALATED",
    "ACTION_ABORTED",
    "ACTION_ROLLED_BACK",
];
pub const CLOCK_QUALITY: [&str; 3] = ["OK", "DEGRADED", "UNVERIFIED"];

/// 键排序、无多余空白的规范 JSON（serde_json 默认 Map 为 BTreeMap，键天然有序）。
pub fn canonical_json(obj: &Value) -> String {
    serde_json::to_string(obj).unwrap_or_default()
}

pub fn sha256_hex(text: &str) -> String {
    sha256_hex_str(text)
}

pub fn payload_hash(payload: &Value) -> String {
    sha256_hex(&canonical_json(payload))
}

/// 作物包哈希：只覆盖包内容，排除 Python load_profile 注入的本地绝对路径 `_path`。
pub fn profile_hash(profile: &Value) -> String {
    if let Some(obj) = profile.as_object() {
        let mut m = Map::new();
        for (k, v) in obj {
            if k != "_path" {
                m.insert(k.clone(), v.clone());
            }
        }
        sha256_hex(&canonical_json(&Value::Object(m)))
    } else {
        sha256_hex(&canonical_json(profile))
    }
}

/// 快照哈希：排除取数时刻等易变字段（fetched_at 不属于快照内容）。
pub fn snapshot_hash(snapshot: &Value) -> String {
    if let Some(obj) = snapshot.as_object() {
        let mut m = Map::new();
        for (k, v) in obj {
            if k != "fetched_at" {
                m.insert(k.clone(), v.clone());
            }
        }
        sha256_hex(&canonical_json(&Value::Object(m)))
    } else {
        sha256_hex(&canonical_json(snapshot))
    }
}

pub fn decision_hash(decision: &Value) -> String {
    sha256_hex(&canonical_json(decision))
}

/// 事件原文：排除 `hash` 与 `signature`（签名字段不参与链哈希，保证签名前后 golden 不变）。
pub fn event_body(event: &Value) -> Value {
    if let Some(obj) = event.as_object() {
        let mut m = Map::new();
        for (k, v) in obj {
            if k != "hash" && k != "signature" {
                m.insert(k.clone(), v.clone());
            }
        }
        Value::Object(m)
    } else {
        event.clone()
    }
}

pub fn event_hash(event: &Value) -> String {
    sha256_hex(&canonical_json(&event_body(event)))
}

pub const SIGNATURE_ALGORITHM: &str = "HMAC-SHA256";

/// 为事件写签名。签名输入 = 规范化的事件原文（不含 hash/signature）。
pub fn sign_event(event: &mut Value, key: &str) {
    let sig = hmac_sha256_hex(key, &canonical_json(&event_body(event)));
    event.as_object_mut().unwrap().insert("signature".into(), json!(sig));
}

pub fn verify_event_signature(event: &Value, key: &str) -> bool {
    let sig = event.get("signature").and_then(|v| v.as_str()).unwrap_or("");
    !sig.is_empty() && sig == hmac_sha256_hex(key, &canonical_json(&event_body(event)))
}

/// 给整条链签名（不改动链哈希/链头；仅在事件上追加 signature 字段）。
pub fn sign_chain(audit: &mut Value, key: &str) {
    if let Some(events) = audit.get_mut("events").and_then(|v| v.as_array_mut()) {
        for ev in events.iter_mut() {
            sign_event(ev, key);
        }
    }
    if let Some(obj) = audit.as_object_mut() {
        obj.insert("signed".into(), json!(true));
        obj.insert("signature_algorithm".into(), json!(SIGNATURE_ALGORITHM));
    }
}

pub fn verify_signatures(audit: &Value, key: &str) -> bool {
    let events = match audit.get("events").and_then(|v| v.as_array()) {
        Some(v) if !v.is_empty() => v,
        _ => return false,
    };
    events.iter().all(|ev| verify_event_signature(ev, key))
}

/// 离线回放时钟：t_utc = 评估时刻，t_mono_ns = null，clock_quality = UNVERIFIED。
pub fn replay_clock(assess_time: &str) -> impl Fn(usize) -> Value + '_ {
    move |_seq: usize| {
        json!({
            "t_utc": assess_time,
            "t_mono_ns": Value::Null,
            "clock_source": "assess_time",
            "clock_quality": "UNVERIFIED",
        })
    }
}

/// 为一次评估生成审计段：三个哈希 + 事件链（DECISION → ORDER_ISSUED…）。
///
/// clock(seq) 返回 {"t_utc","t_mono_ns","clock_source","clock_quality"}；
/// 缺省为离线回放时钟。
pub fn record_audit(result: &Value, profile: &Value, clock: Option<&dyn Fn(usize) -> Value>) -> Value {
    let snap = result.get("snapshot").cloned().unwrap_or(Value::Null);
    let dec = result.get("decision").cloned().unwrap_or(Value::Null);
    let gxi = result.get("gxi").cloned().unwrap_or(Value::Null);
    let drv = result.get("drivers").cloned().unwrap_or(Value::Null);
    let assess_time = snap.get("assess_time").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let replay = replay_clock(&assess_time);

    let ph = profile_hash(profile);
    let sh = snapshot_hash(&snap);
    let dh = decision_hash(&dec);
    let date_compact = snap
        .get("date")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .replace('-', "");

    let mut events: Vec<Value> = Vec::new();

    let mut emit = |etype: &str, parent_id: Option<String>, payload: Value| -> String {
        let seq = events.len() + 1;
        let clk = match clock {
            Some(f) => f(seq),
            None => replay(seq),
        };
        let t_utc = clk.get("t_utc").cloned().unwrap_or(Value::Null);
        let t_mono_ns = clk.get("t_mono_ns").cloned().unwrap_or(Value::Null);
        let clock_source = clk
            .get("clock_source")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let clock_quality = clk
            .get("clock_quality")
            .and_then(|v| v.as_str())
            .unwrap_or("UNVERIFIED")
            .to_string();
        let event_id = format!("EV-{}-{:04}", date_compact, seq);
        let p_hash = payload_hash(&payload);
        let prev_hash = events
            .last()
            .and_then(|e| e.get("hash"))
            .and_then(|v| v.as_str())
            .unwrap_or(GENESIS)
            .to_string();
        let mut ev = Map::new();
        ev.insert("event_id".into(), json!(event_id));
        ev.insert("seq".into(), json!(seq));
        ev.insert("type".into(), json!(etype));
        ev.insert("t_utc".into(), t_utc);
        ev.insert("t_mono_ns".into(), t_mono_ns);
        ev.insert("clock_source".into(), json!(clock_source));
        ev.insert("clock_quality".into(), json!(clock_quality));
        ev.insert(
            "parent_id".into(),
            match parent_id {
                Some(p) => json!(p),
                None => Value::Null,
            },
        );
        ev.insert("payload".into(), payload);
        ev.insert("payload_hash".into(), json!(p_hash));
        ev.insert(
            "refs".into(),
            json!({"profile_hash": ph, "snapshot_hash": sh, "decision_hash": dh}),
        );
        ev.insert("prev_hash".into(), json!(prev_hash));
        let ev_val = Value::Object(ev);
        let h = event_hash(&ev_val);
        let mut ev_val = ev_val;
        ev_val.as_object_mut().unwrap().insert("hash".into(), json!(h));
        events.push(ev_val.clone());
        event_id
    };

    let action_codes: Vec<String> = dec
        .get("actions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().map(|x| x.get("code").and_then(|c| c.as_str()).unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    let order_ids: Vec<String> = dec
        .get("orders")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|x| x.get("order_id").and_then(|c| c.as_str()).unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();

    let d_id = emit(
        "DECISION",
        None,
        json!({
            "date": snap.get("date").cloned().unwrap_or(Value::Null),
            "hour": snap.get("hour").cloned().unwrap_or(Value::Null),
            "assess_time": assess_time,
            "stage_code": snap.get("stage_code").cloned().unwrap_or(Value::Null),
            "alert": dec.get("alert").cloned().unwrap_or(Value::Null),
            "raw_alert": dec.get("raw_alert").cloned().unwrap_or(Value::Null),
            "gxi": gxi.get("gxi").cloned().unwrap_or(Value::Null),
            "alert_gxi": gxi.get("alert_gxi").cloned().unwrap_or(Value::Null),
            "alert_d": drv.get("alert_d").cloned().unwrap_or(Value::Null),
            "s0_degraded": dec.get("s0_degraded").cloned().unwrap_or(Value::Null),
            "action_codes": action_codes,
            "order_ids": order_ids,
        }),
    );
    if let Some(orders) = dec.get("orders").and_then(|v| v.as_array()) {
        for o in orders {
            emit(
                "ORDER_ISSUED",
                Some(d_id.clone()),
                json!({
                    "order_id": o.get("order_id").cloned().unwrap_or(Value::Null),
                    "type": o.get("type").cloned().unwrap_or(Value::Null),
                    "priority": o.get("priority").cloned().unwrap_or(Value::Null),
                    "response_h": o.get("response_h").cloned().unwrap_or(Value::Null),
                    "confirm": o.get("confirm").cloned().unwrap_or(Value::Null),
                    "actions": o.get("actions").cloned().unwrap_or(json!([])),
                }),
            );
        }
    }

    let head_hash = events
        .last()
        .and_then(|e| e.get("hash"))
        .and_then(|v| v.as_str())
        .unwrap_or(GENESIS)
        .to_string();
    let clock_info = events.first().map(|e| {
        json!({
            "source": e.get("clock_source").cloned().unwrap_or(Value::Null),
            "quality": e.get("clock_quality").cloned().unwrap_or(Value::Null),
        })
    });
    json!({
        "profile_hash": ph,
        "snapshot_hash": sh,
        "decision_hash": dh,
        "event_count": events.len(),
        "head_hash": head_hash,
        "clock": clock_info.unwrap_or(Value::Null),
        "events": events,
    })
}

/// 校验哈希链：seq 连续递增、prev_hash 衔接、hash 可复算、type 合法。
pub fn verify_chain(events: &[Value]) -> bool {
    let mut prev = GENESIS.to_string();
    for (i, ev) in events.iter().enumerate() {
        let seq_ok = ev.get("seq").and_then(|v| v.as_i64()) == Some((i + 1) as i64);
        if !seq_ok {
            return false;
        }
        let ty = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if !EVENT_TYPES.contains(&ty) {
            return false;
        }
        let prev_ok = ev.get("prev_hash").and_then(|v| v.as_str()) == Some(prev.as_str());
        if !prev_ok {
            return false;
        }
        let h = ev.get("hash").and_then(|v| v.as_str()).unwrap_or("");
        if h != event_hash(ev) {
            return false;
        }
        prev = h.to_string();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_chain_roundtrip() {
        let result = json!({
            "snapshot": {"date": "2026-05-17", "hour": 13, "assess_time": "2026-05-17 13:00", "stage_code": "GF", "fetched_at": "x"},
            "decision": {
                "alert": 2, "raw_alert": 2, "s0_degraded": false,
                "actions": [{"code": "GX-ACT-T06"}],
                "orders": [
                    {"order_id": "QY-Y-F-410-20260517-001", "type": "Y-F", "priority": "P1", "response_h": 4, "confirm": "人工确认（可预授权）", "actions": []},
                    {"order_id": "QY-Y-W-410-20260517-001", "type": "Y-W", "priority": "P1", "response_h": 4, "confirm": "人工确认（可预授权）", "actions": []},
                ],
            },
            "gxi": {"gxi": 0.8, "alert_gxi": 1},
            "drivers": {"alert_d": 2},
        });
        let prof = json!({"pack_id": "X", "a": 1});
        let au = record_audit(&result, &prof, None);
        let events = au.get("events").and_then(|v| v.as_array()).unwrap();
        assert_eq!(events.len(), 3);
        assert!(verify_chain(events));
        assert_eq!(au["event_count"], 3);
        assert_eq!(events[0]["clock_quality"], "UNVERIFIED");
        // 签名：不改动链哈希，篡改签名可发现
        let mut signed = au.clone();
        sign_chain(&mut signed, "test-key");
        assert_eq!(signed["head_hash"], au["head_hash"]);
        assert_eq!(signed["events"][0]["hash"], au["events"][0]["hash"]);
        assert!(verify_signatures(&signed, "test-key"));
        assert!(!verify_signatures(&signed, "wrong-key"));
        let mut tampered = signed.clone();
        tampered["events"][0]["signature"] = json!("0".repeat(64));
        assert!(!verify_signatures(&tampered, "test-key"));
        // 篡改 payload 后链校验失败
        let mut bad = events.clone();
        bad[0]["payload"]["alert"] = json!(3);
        assert!(!verify_chain(&bad));
        // 快照哈希不受 fetched_at 影响
        let mut s2 = result["snapshot"].clone();
        s2["fetched_at"] = json!("y");
        assert_eq!(snapshot_hash(&result["snapshot"]), snapshot_hash(&s2));
    }
}
