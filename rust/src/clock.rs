//! 运行时时钟：UTC 墙钟 + 单调时钟 + chrony 时钟质量（对应 03 §5 时钟与追溯约定）。
//!
//! 纯函数内核不接触时钟；只有运行时层在落审计事件时取时钟：
//! - 真实时钟：t_utc 取系统 UTC，t_mono_ns 取开机单调时钟（Linux /proc/uptime，缺失时退化为进程内单调）
//! - 时钟质量：`chronyc -n tracking` 可读且 Leap status=Normal 且 |offset| ≤ 阈值 → OK；
//!   chrony 可读但偏离超限/闰秒异常 → DEGRADED；命令不可用（如 Windows 开发机）→ UNVERIFIED

use std::process::Command;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use crate::util::civil_from_days;

pub fn utc_iso(t: SystemTime) -> String {
    let dur = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}-{mo:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{millis:03}Z")
}

pub fn now_utc_iso() -> String {
    utc_iso(SystemTime::now())
}

pub fn today_utc() -> String {
    now_utc_iso()[..10].to_string()
}

/// 开机单调时钟（纳秒）：Linux 读 /proc/uptime；读不到则用进程内单调时钟。
pub fn mono_ns() -> u64 {
    if let Ok(text) = std::fs::read_to_string("/proc/uptime") {
        if let Some(tok) = text.split_whitespace().next() {
            if let Ok(secs) = tok.parse::<f64>() {
                if secs >= 0.0 {
                    return (secs * 1e9) as u64;
                }
            }
        }
    }
    static START: OnceLock<Instant> = OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_nanos() as u64
}

/// 读取 chrony tracking 状态；命令不可用时返回 None。
pub fn chrony_tracking() -> Option<Value> {
    let out = Command::new("chronyc").arg("-n").arg("tracking").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fields = Map::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            fields.insert(k.trim().to_string(), json!(v.trim()));
        }
    }
    if fields.is_empty() {
        return None;
    }
    let sys_line = fields
        .get("System time")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let offset_s: Option<f64> = sys_line
        .split_whitespace()
        .next()
        .and_then(|t| t.parse::<f64>().ok());
    let leap = fields
        .get("Leap status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Some(json!({
        "fields": Value::Object(fields),
        "offset_s": offset_s,
        "leap_status": leap,
    }))
}

/// 评估当前时钟质量：返回 (source, quality, offset_ms)。
pub fn evaluate_clock_quality(offset_limit_ms: f64) -> (String, String, Option<f64>) {
    match chrony_tracking() {
        Some(info) => {
            let offset = info.get("offset_s").and_then(|v| v.as_f64());
            let leap = info.get("leap_status").and_then(|v| v.as_str()).unwrap_or("");
            let ok = leap == "Normal"
                && offset.map(|o| o.abs() * 1000.0 <= offset_limit_ms).unwrap_or(false);
            (
                "chrony".to_string(),
                if ok { "OK".to_string() } else { "DEGRADED".to_string() },
                offset.map(|o| o * 1000.0),
            )
        }
        None => ("system".to_string(), "UNVERIFIED".to_string(), None),
    }
}

/// 生成运行时时钟闭包：每个事件取 (基准 UTC + 已过单调时间, 基准 mono_ns + 已过纳秒)。
/// use_system=false 时退回离线回放时钟（t_utc=评估时刻, t_mono_ns=null, UNVERIFIED）。
pub fn make_clock(use_system: bool, assess_time: &str, offset_limit_ms: f64) -> Box<dyn Fn(usize) -> Value> {
    if !use_system {
        let at = assess_time.to_string();
        return Box::new(move |_seq: usize| {
            json!({
                "t_utc": at,
                "t_mono_ns": Value::Null,
                "clock_source": "assess_time",
                "clock_quality": "UNVERIFIED",
            })
        });
    }
    let base_wall = SystemTime::now();
    let base_mono = mono_ns();
    let base_instant = Instant::now();
    let (source, quality, offset_ms) = evaluate_clock_quality(offset_limit_ms);
    Box::new(move |_seq: usize| {
        let elapsed = base_instant.elapsed();
        let wall = base_wall + elapsed;
        let mono = base_mono + elapsed.as_nanos() as u64;
        let mut ev = json!({
            "t_utc": utc_iso(wall),
            "t_mono_ns": mono,
            "clock_source": source,
            "clock_quality": quality,
        });
        if let Some(ms) = offset_ms {
            ev.as_object_mut().unwrap().insert("clock_offset_ms".into(), json!(ms));
        }
        ev
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_format() {
        let t = UNIX_EPOCH + std::time::Duration::from_millis(1_765_000_000_123);
        let s = utc_iso(t);
        assert!(s.ends_with('Z'));
        assert_eq!(s.len(), 24);
        assert!(mono_ns() > 0);
    }
}
