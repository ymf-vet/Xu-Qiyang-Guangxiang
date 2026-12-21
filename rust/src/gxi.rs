//! ③ 光相校准：参数健康分 h_i → 四维通道分 S_k → 物候加权 GXI → 分档与越界覆盖（对应 Python `engine/gxi.py`）。

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::profile::{normalized_weights, raw_weight_total, resolve_param, CHANNELS};
use crate::util::{jarr, jf, jget, js, py_sum};

#[derive(Debug, Clone, Copy)]
pub struct Health {
    pub delta: f64,
    pub side: &'static str,
    pub d_side: Option<f64>,
    pub sigma: Option<f64>,
    pub h: f64,
    pub d: f64,
}

/// D.3.1：范围外按边界起算的高斯衰减；临界值处 h = h_c。
pub fn param_health(
    v: f64,
    lo: Option<f64>,
    hi: Option<f64>,
    crit_lo: Option<f64>,
    crit_hi: Option<f64>,
    h_c: f64,
) -> Health {
    let delta: f64;
    let side: &'static str;
    let mut d_side: f64;
    if let Some(lo) = lo {
        if v < lo {
            delta = lo - v;
            side = "low";
            let width = if let Some(hi) = hi {
                hi - lo
            } else if lo != 0.0 {
                lo.abs()
            } else {
                1.0
            };
            d_side = crit_lo.map(|c| lo - c).unwrap_or(width);
            if d_side <= 0.0 {
                d_side = width;
            }
            let sigma = d_side / (2.0 * (1.0 / h_c).ln()).sqrt();
            let h = (-(delta * delta) / (2.0 * sigma * sigma)).exp();
            let d = delta / d_side;
            return Health { delta, side, d_side: Some(d_side), sigma: Some(sigma), h, d };
        }
    }
    if let Some(hi) = hi {
        if v > hi {
            delta = v - hi;
            side = "high";
            let width = if let Some(lo) = lo {
                hi - lo
            } else if hi != 0.0 {
                hi.abs()
            } else {
                1.0
            };
            d_side = crit_hi.map(|c| c - hi).unwrap_or(width);
            if d_side <= 0.0 {
                d_side = width;
            }
            let sigma = d_side / (2.0 * (1.0 / h_c).ln()).sqrt();
            let h = (-(delta * delta) / (2.0 * sigma * sigma)).exp();
            let d = delta / d_side;
            return Health { delta, side, d_side: Some(d_side), sigma: Some(sigma), h, d };
        }
    }
    Health { delta: 0.0, side: "in", d_side: None, sigma: None, h: 1.0, d: 0.0 }
}

/// D.3.3：GXI ≥0.85→0；0.70–0.85→1；0.50–0.70→2；<0.50→3。
pub fn alert_from_gxi(g: f64, bands: &Value) -> i64 {
    let g0 = jf(bands, "gxi_0").unwrap_or(0.85);
    let g1 = jf(bands, "gxi_1").unwrap_or(0.70);
    let g2 = jf(bands, "gxi_2").unwrap_or(0.50);
    if g >= g0 {
        0
    } else if g >= g1 {
        1
    } else if g >= g2 {
        2
    } else {
        3
    }
}

/// D.3.3：D_dev <0.30→0；0.30–0.60→1；0.60–1.00→2；≥1.00→3。
pub fn alert_from_ddev(d: f64, dbands: &[f64]) -> i64 {
    if d < dbands[0] {
        0
    } else if d < dbands[1] {
        1
    } else if d < dbands[2] {
        2
    } else {
        3
    }
}

fn row_status(row: &Value) -> &str {
    row.get("status").and_then(|v| v.as_str()).unwrap_or("")
}

pub fn evaluate_gxi(snap: &Value, prof: &Value) -> Value {
    let stage_code = js(snap, "stage_code").to_string();
    let stage = jarr(prof, "stages")
        .iter()
        .find(|s| js(s, "code") == stage_code)
        .cloned()
        .unwrap_or(Value::Null);
    let gcfg = jget(prof, "gxi");
    let h_c = jf(gcfg, "h_c").unwrap_or(0.5);
    let lam = jf(prof, "lambda_phenology").unwrap_or(0.0);
    let gx_stage = js(&stage, "gx_stage");
    let sw_row = jget(jget(prof, "stage_weights"), gx_stage);
    let mut sw: BTreeMap<String, f64> = BTreeMap::new();
    for k in CHANNELS {
        sw.insert(k.to_string(), jf(sw_row, k).unwrap_or(0.0));
    }
    let pcfg = gcfg.get("proxy").cloned().unwrap_or(Value::Null);
    let proxy_d_cap = jf(&pcfg, "d_cap").unwrap_or(1.0);

    let mut explain: Vec<Value> = Vec::new();
    let mut excluded: Vec<Value> = Vec::new();
    let mut unobserved: Vec<Value> = Vec::new();
    let mut observed: Vec<Value> = Vec::new();
    let nw = normalized_weights(prof);

    for p in jarr(prof, "params") {
        let eff = resolve_param(p, &stage_code);
        let id = js(p, "id").to_string();
        let weight = nw.get(&id).copied().unwrap_or(0.0);
        let obs_field = p.get("obs").cloned().unwrap_or(Value::Null);
        let obs_name = obs_field.as_str().map(|s| s.to_string()).filter(|s| !s.is_empty());
        let obs_note = p.get("obs_note").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let proxy = p.get("proxy").and_then(|v| v.as_bool()).unwrap_or(false);

        let mut row = Map::new();
        row.insert("id".into(), json!(id));
        row.insert("channel".into(), json!(js(p, "channel")));
        row.insert("name".into(), json!(js(p, "name")));
        row.insert("unit".into(), json!(js(p, "unit")));
        row.insert("weight_raw".into(), json!(jf(p, "weight").unwrap_or(0.0)));
        row.insert("weight".into(), json!(weight));
        row.insert("lo".into(), eff.lo.clone());
        row.insert("hi".into(), eff.hi.clone());
        row.insert("crit_lo".into(), eff.crit_lo.clone());
        row.insert("crit_hi".into(), eff.crit_hi.clone());
        row.insert("obs".into(), obs_field.clone());
        row.insert("obs_note".into(), json!(obs_note));
        row.insert(
            "data_source".into(),
            json!(p.get("data_source").and_then(|v| v.as_str()).unwrap_or("open-meteo")),
        );
        row.insert("proxy".into(), json!(proxy));
        row.insert("provenance".into(), json!(p.get("provenance").and_then(|v| v.as_str()).unwrap_or("")));
        row.insert("override_stage".into(), json!(eff.override_stage));
        row.insert("value".into(), Value::Null);
        row.insert("h".into(), Value::Null);
        row.insert("d".into(), Value::Null);
        row.insert("delta".into(), Value::Null);
        row.insert("side".into(), Value::Null);
        row.insert("status".into(), json!(""));

        if let Some(reason) = eff.excluded.clone() {
            row.insert("status".into(), json!("不适用"));
            row.insert("status_note".into(), json!(reason));
            excluded.push(json!({"id": id, "name": js(p, "name"), "reason": reason}));
            explain.push(Value::Object(row));
            continue;
        }
        let obs_name = match obs_name {
            Some(s) => s,
            None => {
                row.insert("status".into(), json!("未观测"));
                row.insert(
                    "status_note".into(),
                    json!(if obs_note.is_empty() { "无观测来源，未参与加权".to_string() } else { obs_note.clone() }),
                );
                unobserved.push(json!({"id": id, "name": js(p, "name"), "weight": weight, "reason": obs_note}));
                explain.push(Value::Object(row));
                continue;
            }
        };
        let v = snap.get(&obs_name).and_then(|x| x.as_f64());
        let v = match v {
            Some(v) => v,
            None => {
                row.insert("status".into(), json!("缺测"));
                row.insert("status_note".into(), json!("评估快照中该观测为空"));
                explain.push(Value::Object(row));
                continue;
            }
        };
        let health = param_health(v, eff.lo_f(), eff.hi_f(), eff.crit_lo_f(), eff.crit_hi_f(), h_c);
        row.insert("value".into(), json!(v));
        row.insert("delta".into(), json!(health.delta));
        row.insert("side".into(), json!(health.side));
        row.insert("d_side".into(), json!(health.d_side));
        row.insert("sigma".into(), json!(health.sigma));
        row.insert("h".into(), json!(health.h));
        row.insert("d".into(), json!(health.d));

        // 代理数据（如 ERA5 表层含水）：越界偏差封顶 d_cap，原始值留 d_raw；
        // 只影响 D_dev / 越界覆盖的 d，不影响 h 与 GXI
        if proxy && health.d > proxy_d_cap {
            row.insert("d_raw".into(), json!(health.d));
            row.insert("d".into(), json!(proxy_d_cap));
            row.insert("proxy_capped".into(), json!(true));
        }
        // 越警戒（2026-12-17）：参数显式带 warn_lo/warn_hi（来自 G 节警戒值列）且观测值越过 → status=越警戒
        let warn_lo = p.get("warn_lo").and_then(|v| v.as_f64());
        let warn_hi = p.get("warn_hi").and_then(|v| v.as_f64());
        let beyond_warn = warn_lo.map(|w| v < w).unwrap_or(false) || warn_hi.map(|w| v > w).unwrap_or(false);
        let status = if health.delta == 0.0 {
            "正常"
        } else if beyond_warn {
            "越警戒"
        } else if health.d > 1.0 {
            "越界"
        } else {
            "偏离"
        };
        row.insert("status".into(), json!(status));
        let row_val = Value::Object(row);
        observed.push(row_val.clone());
        explain.push(row_val);
    }

    // ---- 权重：在“本阶段适用”的参数上归一 ----
    let active_w: f64 = py_sum(
        explain
            .iter()
            .filter(|r| row_status(r) != "不适用")
            .map(|r| jf(r, "weight").unwrap_or(0.0)),
    );
    let mut w_act: BTreeMap<String, f64> = BTreeMap::new();
    for k in CHANNELS {
        let s: f64 = py_sum(
            explain
                .iter()
                .filter(|r| js(r, "channel") == k && row_status(r) != "不适用")
                .map(|r| jf(r, "weight").unwrap_or(0.0)),
        );
        w_act.insert(k.to_string(), s);
    }
    let mut w_k_share: BTreeMap<String, f64> = BTreeMap::new();
    for k in CHANNELS {
        let v = w_act[k];
        w_k_share.insert(k.to_string(), if active_w > 0.0 { v / active_w } else { 0.0 });
    }

    // 物候混合：α_k = (1−λ)·W'_k + λ·α_k^(s)
    let mut alpha: BTreeMap<String, f64> = BTreeMap::new();
    for k in CHANNELS {
        alpha.insert(k.to_string(), (1.0 - lam) * w_k_share[k] + lam * sw[k]);
    }
    let a_sum: f64 = py_sum(alpha.values().copied());
    for k in CHANNELS {
        let v = alpha[k];
        alpha.insert(k.to_string(), if a_sum != 0.0 { v / a_sum } else { v });
    }

    // 通道分 S_k 与覆盖度
    let mut channels = Map::new();
    for k in CHANNELS {
        let obs_k: Vec<&Value> = observed.iter().filter(|r| js(r, "channel") == k).collect();
        let cov_w: f64 = py_sum(obs_k.iter().map(|r| jf(r, "weight").unwrap_or(0.0)));
        let n_active = explain
            .iter()
            .filter(|r| js(r, "channel") == k && row_status(r) != "不适用")
            .count();
        if w_act[k] <= 0.0 || cov_w <= 0.0 {
            channels.insert(
                k.to_string(),
                json!({
                    "S": Value::Null,
                    "alpha": alpha[k],
                    "W_stage": w_k_share[k],
                    "alpha_stage": sw[k],
                    "coverage": 0.0,
                    "n_obs": obs_k.len(),
                    "n_active": n_active,
                }),
            );
            continue;
        }
        let s: f64 = py_sum(
            obs_k
                .iter()
                .map(|r| jf(r, "weight").unwrap_or(0.0) * jf(r, "h").unwrap_or(0.0)),
        ) / cov_w;
        channels.insert(
            k.to_string(),
            json!({
                "S": s,
                "alpha": alpha[k],
                "W_stage": w_k_share[k],
                "alpha_stage": sw[k],
                "coverage": cov_w / w_act[k],
                "n_obs": obs_k.len(),
                "n_active": n_active,
            }),
        );
    }

    // 有效权重 w_eff,i = α_k · w̃_i / W_k^act ；在可观测参数上归一 → GXI
    let mut num = 0.0;
    let mut den = 0.0;
    let mut weff_map: BTreeMap<String, f64> = BTreeMap::new();
    for r in observed.iter_mut() {
        let k = js(r, "channel").to_string();
        let w = jf(r, "weight").unwrap_or(0.0);
        let wa = w_act.get(&k).copied().unwrap_or(0.0);
        let weff = if wa > 0.0 { alpha[&k] * w / wa } else { 0.0 };
        r.as_object_mut().unwrap().insert("w_eff".into(), json!(weff));
        weff_map.insert(js(r, "id").to_string(), weff);
        num += weff * jf(r, "h").unwrap_or(0.0);
        den += weff;
    }
    // Python 里 observed 与 explain 是同一 dict 对象：可观测参数的 w_eff 同步回 explain
    for r in explain.iter_mut() {
        let id = js(r, "id").to_string();
        let weff = weff_map.get(&id).copied().unwrap_or(0.0);
        r.as_object_mut().unwrap().insert("w_eff".into(), json!(weff));
    }
    let gxi = if den > 0.0 { num / den } else { 0.0 };
    let coverage = den;

    // D_dev（加权偏离度，在可观测参数上归一）
    let obs_w_sum: f64 = py_sum(observed.iter().map(|r| jf(r, "weight").unwrap_or(0.0)));
    let ddev = if obs_w_sum > 0.0 {
        (py_sum(observed.iter().map(|r| {
            let w = jf(r, "weight").unwrap_or(0.0);
            let d = jf(r, "d").unwrap_or(0.0);
            w * d * d
        })) / obs_w_sum)
            .sqrt()
    } else {
        0.0
    };

    // PWI（通道分加权几何平均）
    let avail: Vec<&str> = CHANNELS
        .iter()
        .copied()
        .filter(|k| channels.get(*k).and_then(|c| c.get("S")).map(|s| !s.is_null()).unwrap_or(false))
        .collect();
    let a_avail: f64 = py_sum(avail.iter().map(|k| alpha[*k]));
    let all_pos = avail
        .iter()
        .all(|k| channels.get(*k).and_then(|c| jf(c, "S")).unwrap_or(0.0) > 0.0);
    let pwi = if !avail.is_empty() && all_pos && a_avail > 0.0 {
        let s: f64 = py_sum(avail.iter().map(|k| {
            let sk = channels.get(*k).and_then(|c| jf(c, "S")).unwrap_or(0.0);
            (alpha[*k] / a_avail) * sk.ln()
        }));
        s.exp()
    } else {
        0.0
    };

    // 主导通道：k* = argmax α_k·coverage_k·(1−S_k)
    let mut losses: Vec<(&str, f64)> = Vec::new();
    for k in &avail {
        let c = channels.get(*k).cloned().unwrap_or(Value::Null);
        let cov = jf(&c, "coverage").unwrap_or(0.0);
        let sk = jf(&c, "S").unwrap_or(0.0);
        losses.push((k, alpha[*k] * cov * (1.0 - sk)));
    }
    let max_loss = losses
        .iter()
        .map(|(_, v)| *v)
        .fold(f64::NEG_INFINITY, f64::max);
    let k_star: Option<&str> = if !avail.is_empty() && max_loss > 1e-9 {
        losses
            .iter()
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(k, _)| *k)
    } else {
        None
    };

    let bands = jget(gcfg, "bands");
    let a_band = alert_from_gxi(gxi, bands);
    let dbands: Vec<f64> = jarr(gcfg, "ddev_bands").iter().filter_map(|x| x.as_f64()).collect();
    let dbands = if dbands.len() >= 3 { dbands } else { vec![0.30, 0.60, 1.00] };
    let a_ddev = alert_from_ddev(ddev, &dbands);
    let over_params: Vec<String> = observed
        .iter()
        .filter(|r| r.get("d").and_then(|v| v.as_f64()).map(|d| d > 1.0).unwrap_or(false))
        .map(|r| js(r, "id").to_string())
        .collect();
    let has_warn = observed.iter().any(|r| js(r, "status") == "越警戒");
    let a_override = if has_warn { 3 } else if over_params.is_empty() { 0 } else { 2 };
    let alert_gxi = a_band.max(a_ddev).max(a_override);
    let proxy_params: Vec<String> = observed
        .iter()
        .filter(|r| r.get("proxy").and_then(|v| v.as_bool()).unwrap_or(false))
        .map(|r| js(r, "id").to_string())
        .collect();
    let proxy_capped: Vec<String> = observed
        .iter()
        .filter(|r| r.get("proxy_capped").and_then(|v| v.as_bool()).unwrap_or(false))
        .map(|r| js(r, "id").to_string())
        .collect();
    let n_active = explain.iter().filter(|r| row_status(r) != "不适用").count();

    json!({
        "gxi": gxi,
        "coverage": coverage,
        "raw_weight_total": raw_weight_total(prof),
        "ddev": ddev,
        "pwi": pwi,
        "k_star": k_star,
        "channels": Value::Object(channels),
        "alpha_sum_check": a_sum,
        "lambda": lam,
        "stage_code": stage_code,
        "stage_name": js(&stage, "name"),
        "gx_stage": gx_stage,
        "gx_stage_name": js(&stage, "gx_stage_name"),
        "alert_gxi_band": a_band,
        "alert_ddev": a_ddev,
        "alert_override": a_override,
        "alert_gxi": alert_gxi,
        "override_params": over_params,
        "proxy_params": proxy_params,
        "proxy_capped": proxy_capped,
        "proxy_d_cap": proxy_d_cap,
        "params": explain,
        "excluded": excluded,
        "unobserved": unobserved,
        "n_observed": observed.len(),
        "n_active": n_active,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_basics() {
        let h = param_health(10.0, Some(15.0), Some(25.0), Some(5.0), Some(35.0), 0.5);
        assert_eq!(h.side, "low");
        assert!((h.delta - 5.0).abs() < 1e-12);
        assert!((h.d - 0.5).abs() < 1e-12);
        let h0 = param_health(20.0, Some(15.0), Some(25.0), None, None, 0.5);
        assert_eq!(h0.side, "in");
        assert!((h0.h - 1.0).abs() < 1e-12);
    }
}
