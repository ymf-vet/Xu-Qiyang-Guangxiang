//! 执行门控：时钟不可信时的执行降级开关（对应 03_v0实现说明.md §5.6 / §8）。
//!
//! 植物版直接执行、无人回路，出问题时必须能定位到 ms。因此执行模式严格由审计链
//! 的 clock_quality 决定：
//! - OK          → AUTO            允许 ACTUATOR_ON / ACTUATOR_OFF 自动执行
//! - DEGRADED    → HOLD_CONFIRM    指令可签发，但执行动作必须人工确认后放行
//! - UNVERIFIED  → RECORD_ONLY     只签发/记录事件，绝不驱动执行器
//!
//! 门控是纯函数：输入 clock_quality 与拟执行的事件类型，输出是否放行 + 降级原因。
//! 真正的事件落库由 store::append_exec_event 完成，二者在 CLI/执行 API 层组合。

use serde_json::{json, Value};

/// 执行模式。
pub const EXEC_MODES: [&str; 3] = ["AUTO", "HOLD_CONFIRM", "RECORD_ONLY"];

/// 会真正驱动硬件的事件类型（受降级门控约束）。
pub const ACTUATOR_EVENTS: [&str; 2] = ["ACTUATOR_ON", "ACTUATOR_OFF"];

/// 根据审计链的 clock_quality 决定执行模式。
pub fn exec_mode_for(clock_quality: &str) -> &'static str {
    match clock_quality {
        "OK" => "AUTO",
        "DEGRADED" => "HOLD_CONFIRM",
        _ => "RECORD_ONLY", // UNVERIFIED 及任何未知值一律最保守
    }
}

/// 降级原因文案（写入审计事件 payload 与 runs.exec_gate_reason）。
pub fn gate_reason(clock_quality: &str, mode: &str) -> String {
    match mode {
        "AUTO" => "时钟质量 OK：允许自动执行".to_string(),
        "HOLD_CONFIRM" => format!("时钟质量 {clock_quality}：执行动作需人工确认后放行，禁止自动执行"),
        _ => format!("时钟质量 {clock_quality}：仅记录，禁止驱动执行器"),
    }
}

/// 门控判定：给定 clock_quality 与拟写事件类型，返回 (是否放行, 执行模式, 降级原因)。
///
/// 规则：
/// - 非执行事件（DECISION / ORDER_ISSUED / CMD_ISSUED / CMD_ACK / RECEIPT）总是放行（只是记录）。
/// - 执行事件（ACTUATOR_ON / ACTUATOR_OFF）：
///   - AUTO → 放行
///   - HOLD_CONFIRM / RECORD_ONLY → 拒绝
pub fn gate(clock_quality: &str, etype: &str) -> (bool, &'static str, String) {
    gate_with_mode(clock_quality, etype, exec_mode_for(clock_quality))
}

/// 带显式执行模式上限的门控：mode_hint 为 "record-only" 时强制收紧到 RECORD_ONLY，
/// 即使时钟质量为 OK（用于人工收紧/演练/维护窗口）。其它值按 clock_quality 判定。
pub fn gate_with_mode(
    clock_quality: &str,
    etype: &str,
    mode: &str,
) -> (bool, &'static str, String) {
    // mode 是 CLI 给出的模式名（auto|record-only）或内部大写模式名；统一到内部模式。
    let effective: &'static str = match mode.to_ascii_lowercase().as_str() {
        "record-only" | "record_only" | "RECORD_ONLY" => "RECORD_ONLY",
        "hold_confirm" | "HOLD_CONFIRM" => "HOLD_CONFIRM",
        "auto" | "AUTO" => exec_mode_for(clock_quality),
        _ => exec_mode_for(clock_quality),
    };
    let is_actuator = ACTUATOR_EVENTS.contains(&etype);
    let allowed = !is_actuator || effective == "AUTO";
    let reason = if allowed {
        gate_reason(clock_quality, effective)
    } else {
        format!(
            "{}；已拒绝执行事件 {etype}（执行模式 {} 下禁止驱动执行器）",
            gate_reason(clock_quality, effective),
            effective
        )
    };
    (allowed, effective, reason)
}

/// 生成一条执行门控审计事件（当执行被拒绝时写链，说明原因）。
pub fn gate_block_event(clock_quality: &str, etype: &str, reason: &str) -> Value {
    json!({
        "requested_type": etype,
        "clock_quality": clock_quality,
        "exec_mode": exec_mode_for(clock_quality),
        "decision": "BLOCKED",
        "reason": reason,
    })
}

/// 判断某执行模式是否允许自动驱动执行器（供上层快速查询）。
pub fn allows_actuator(mode: &str) -> bool {
    mode == "AUTO"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_mapping() {
        assert_eq!(exec_mode_for("OK"), "AUTO");
        assert_eq!(exec_mode_for("DEGRADED"), "HOLD_CONFIRM");
        assert_eq!(exec_mode_for("UNVERIFIED"), "RECORD_ONLY");
        assert_eq!(exec_mode_for("GARBAGE"), "RECORD_ONLY");
    }

    #[test]
    fn gate_actuator_only_when_ok() {
        // 非执行事件总是放行
        for q in ["OK", "DEGRADED", "UNVERIFIED"] {
            let (ok, _, _) = gate(q, "CMD_ISSUED");
            assert!(ok, "CMD_ISSUED under {q}");
        }
        // 执行事件仅 OK 放行
        let (ok, mode, _) = gate("OK", "ACTUATOR_ON");
        assert!(ok);
        assert_eq!(mode, "AUTO");
        for q in ["DEGRADED", "UNVERIFIED"] {
            let (ok, mode, reason) = gate(q, "ACTUATOR_ON");
            assert!(!ok, "ACTUATOR_ON under {q}");
            assert_ne!(mode, "AUTO");
            assert!(reason.contains("已拒绝"));
        }
        let (ok, _, _) = gate("OK", "ACTUATOR_OFF");
        assert!(ok);
    }

    #[test]
    fn gate_with_mode_record_only_tightens() {
        // OK 时钟 + 默认 auto → 放行
        let (ok, mode, _) = gate_with_mode("OK", "ACTUATOR_ON", "auto");
        assert!(ok);
        assert_eq!(mode, "AUTO");
        // OK 时钟 + record-only 显式收紧 → 拒绝
        let (ok, mode, reason) = gate_with_mode("OK", "ACTUATOR_ON", "record-only");
        assert!(!ok, "record-only must block actuator even with OK clock");
        assert_eq!(mode, "RECORD_ONLY");
        assert!(reason.contains("已拒绝"));
        // 非执行事件不受收紧影响（仍可记录）
        let (ok, _, _) = gate_with_mode("OK", "CMD_ISSUED", "record-only");
        assert!(ok);
    }

    #[test]
    fn gate_block_event_fields() {
        let ev = gate_block_event("UNVERIFIED", "ACTUATOR_ON", "拒绝");
        assert_eq!(ev["requested_type"], "ACTUATOR_ON");
        assert_eq!(ev["decision"], "BLOCKED");
        assert_eq!(ev["clock_quality"], "UNVERIFIED");
    }
}
