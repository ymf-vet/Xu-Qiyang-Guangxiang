//! 宋术可逆性（V / ΔV / 损伤临界 → 全力抢救 / 局部止损 / 放弃改种）。
//!
//! 2026-12-21（A1 全量接入）：与 Python `engine/songshu_rev.py` 同式同序，供两处共用：
//!   - `decide.rs::decide()` 在 `build_actions()` 之前调用（宋术成为 decide 的输入，进 decision_hash）；
//!   - `specialize.rs::build_songshu()` 复用同一函数（派生视图与 decide 永远一致）。
//!
//! 口径（徐农分宋术 §6.2.2 / §6.4.2 / 附录D SS-C-001..005）：
//!   - V(t)：以 GXI 分段线性标定映射（锚点见 profiles/specialize.json songshu.gxi_to_v）；
//!   - ΔV：7 天窗口首尾 GXI 之差；
//!   - W 损伤微观：越界参数到临界值的归一化距离 ≥ 1 视为达临界；
//!   - STOP 放弃/改种：V < V_crit(0.20) 且 ΔV < 0（宋术 §2 定义 2.2 死亡判定条件）；
//!   - CONTAIN 局部止损：V < V_rescue(0.35) 或（W 达临界 且 Alert ≥ 3）；
//!   - 否则 RESCUE 全力抢救。

use serde_json::{json, Value};

use crate::util::jarr;

pub fn rev_cn(code: &str) -> &'static str {
    match code {
        "RESCUE" => "全力抢救",
        "CONTAIN" => "局部止损",
        "STOP" => "放弃/改种",
        _ => "",
    }
}

/// GXI → 生命力指数 V（分段线性；默认锚点 0.50→0.25, 0.70→0.50, 0.85→0.75, 1.00→1.00）。
pub fn gxi_to_v(gxi_v: f64, params: &Value) -> f64 {
    let mut anchors: Vec<(f64, f64)> = params
        .get("gxi_to_v")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let x = a.get(0).and_then(|z| z.as_f64())?;
                    let y = a.get(1).and_then(|z| z.as_f64())?;
                    Some((x, y))
                })
                .collect()
        })
        .unwrap_or_default();
    if anchors.is_empty() {
        anchors = vec![(0.50, 0.25), (0.70, 0.50), (0.85, 0.75), (1.00, 1.00)];
    }
    anchors.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let last = anchors.len() - 1;
    if gxi_v <= anchors[0].0 {
        return anchors[0].1;
    }
    if gxi_v >= anchors[last].0 {
        return anchors[last].1;
    }
    for i in 0..last {
        let (x0, y0) = anchors[i];
        let (x1, y1) = anchors[i + 1];
        if gxi_v >= x0 && gxi_v <= x1 {
            return if x1 > x0 { y0 + (y1 - y0) * (gxi_v - x0) / (x1 - x0) } else { y0 };
        }
    }
    anchors[0].1
}

/// W 损伤微观：任一越界/偏离参数到临界值的归一化距离 ≥ 1（达临界）。
pub fn w_any_critical(gxi: &Value) -> bool {
    for p in jarr(gxi, "params") {
        let status = p.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if status != "越界" && status != "偏离" {
            continue;
        }
        let vv = match p.get("value").and_then(|v| v.as_f64()) {
            Some(x) => x,
            None => continue,
        };
        let lo = p.get("lo").and_then(|v| v.as_f64());
        let hi = p.get("hi").and_then(|v| v.as_f64());
        let crit_lo = p.get("crit_lo").and_then(|v| v.as_f64());
        let crit_hi = p.get("crit_hi").and_then(|v| v.as_f64());
        let mut ratio = 0.0_f64;
        if let (Some(ch), Some(h)) = (crit_hi, hi) {
            if vv > h && ch > h {
                ratio = (vv - h) / (ch - h);
            }
        } else if let (Some(cl), Some(l)) = (crit_lo, lo) {
            if vv < l && l > cl {
                ratio = (l - vv) / (l - cl);
            }
        }
        if ratio.clamp(0.0, 1.0) >= 1.0 {
            return true;
        }
    }
    false
}

/// 宋术可逆性判定（纯函数）。
///
/// 入参：
///   gxi    — 评估结果的 gxi 段（gxi / params）
///   alert  — 当前 Alert 等级（0–3）
///   window — 7 天窗口 [{gxi, alert, ...}]（decide 内传入已走完的日窗口；build_songshu 传 result["window"]）
///   params — profiles/specialize.json 的 songshu 段（v_rescue / v_crit / gxi_to_v）
/// 返回：{code, cn, V, delta, v_trend, w_any_crit, v_rescue, v_crit}
pub fn evaluate_reversibility(gxi: &Value, alert: i64, window: &[Value], params: &Value) -> Value {
    let v_rescue = params.get("v_rescue").and_then(|v| v.as_f64()).unwrap_or(0.35);
    let v_crit = params.get("v_crit").and_then(|v| v.as_f64()).unwrap_or(0.20);
    let gxi_v = gxi.get("gxi").and_then(|v| v.as_f64()).unwrap_or(1.0);
    let v = gxi_to_v(gxi_v, params);
    let vals: Vec<f64> = window
        .iter()
        .filter_map(|w| w.get("gxi").and_then(|g| g.as_f64()))
        .collect();
    let dv_raw = if vals.len() >= 2 { vals[vals.len() - 1] - vals[0] } else { 0.0 };
    let dv = (dv_raw * 1000.0).round() / 1000.0;
    let w_crit = w_any_critical(gxi);
    let code = if v < v_crit && dv < 0.0 {
        "STOP"
    } else if v < v_rescue || (w_crit && alert >= 3) {
        "CONTAIN"
    } else {
        "RESCUE"
    };
    let v_trend = if dv < -0.02 {
        "下降"
    } else if dv > 0.02 {
        "上升"
    } else {
        "持平"
    };
    let v_round = (v * 10000.0).round() / 10000.0;
    json!({
        "code": code,
        "cn": rev_cn(code),
        "V": v_round,
        "delta": dv,
        "v_trend": v_trend,
        "w_any_crit": w_crit,
        "v_rescue": v_rescue,
        "v_crit": v_crit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversibility_thresholds() {
        let empty = json!({});
        let g_ok = json!({"gxi": 0.99, "params": []});
        let r = evaluate_reversibility(&g_ok, 0, &[json!({"gxi": 0.99}), json!({"gxi": 0.99})], &empty);
        assert_eq!(r["code"], "RESCUE");
        // GXI 0.55 → V≈0.3125 < 0.35 → CONTAIN
        let g_low = json!({"gxi": 0.55, "params": []});
        let r = evaluate_reversibility(&g_low, 2, &[json!({"gxi": 0.55})], &empty);
        assert_eq!(r["code"], "CONTAIN");
        // V<V_crit 且 ΔV<0 → STOP（v_crit 调高到 0.26 触发）
        let p = json!({"v_crit": 0.26});
        let r = evaluate_reversibility(&json!({"gxi": 0.50, "params": []}), 3, &[json!({"gxi": 0.8}), json!({"gxi": 0.50})], &p);
        assert_eq!(r["code"], "STOP");
        // ΔV ≥ 0 时不判 STOP
        let r = evaluate_reversibility(&json!({"gxi": 0.50, "params": []}), 3, &[json!({"gxi": 0.40}), json!({"gxi": 0.50})], &p);
        assert_eq!(r["code"], "CONTAIN");
        // W 达临界 + Alert 3 → CONTAIN；Alert 2 → RESCUE
        let g_w = json!({"gxi": 0.99, "params": [{"status": "越界", "value": 40.0, "lo": 15, "hi": 28, "crit_lo": 5, "crit_hi": 35}]});
        assert_eq!(evaluate_reversibility(&g_w, 3, &[json!({"gxi": 0.99})], &empty)["code"], "CONTAIN");
        assert_eq!(evaluate_reversibility(&g_w, 2, &[json!({"gxi": 0.99})], &empty)["code"], "RESCUE");
    }
}
