//! ④ 决策输出：Alert 合成与滞回 → 优先级/时限/确认方式 → 动作清单 → 单据（Y-*）（对应 Python `engine/decide.py`）。

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::drivers::{xiang_cn, XIANG};
use crate::util::{jarr, jf, jget, js};

pub fn priority(alert: i64) -> &'static str {
    match alert {
        0 => "P3",
        1 => "P2",
        2 => "P1",
        _ => "P0",
    }
}

pub fn response_h(alert: i64) -> Value {
    match alert {
        0 => Value::Null,
        1 => json!(24),
        2 => json!(4),
        _ => json!(1),
    }
}

pub fn exec_h(alert: i64) -> Value {
    match alert {
        0 => Value::Null,
        1 => json!(48),
        2 => json!(24),
        _ => json!(6),
    }
}

pub fn receipt_h(alert: i64) -> i64 {
    match alert {
        0 => 24,
        1 => 24,
        2 => 12,
        _ => 3,
    }
}

/// 确认方式表（0–3）：对齐实现既有语义（也是光相 D.3.4 + 气阳 H.2 的并集口径）：
///   Alert 0 → 自动；Alert 1 → 自动（低风险动作可自动执行）；
///   Alert 2 → 人工确认（可预授权）；Alert 3 → 必须人工确认。
/// 说明（2026-12-17 SLA 定稿）：Alert 2 响应时限两册不一致（气阳 ≤6h / 光相 4h）→ 取更严 4h；
/// 气阳 H.5.1 "P0/P1 自动签发"仅指气阳单自己的签发环节，光相总单 Alert 3 必须人工确认。
pub fn confirm_of(alert: i64) -> &'static str {
    match alert {
        0 | 1 => "自动",
        2 => "人工确认（可预授权）",
        _ => "必须人工确认",
    }
}

pub fn confirm_strict(c: &str) -> &'static str {
    match c {
        "自动" => "人工确认（可预授权）",
        "人工确认（可预授权）" => "必须人工确认",
        _ => "必须人工确认",
    }
}

pub fn state_cn(alert: i64) -> &'static str {
    match alert {
        0 => "感知舒适",
        1 => "轻度偏差",
        2 => "中度胁迫",
        _ => "严重胁迫",
    }
}

pub fn order_type_name(t: &str) -> &'static str {
    match t {
        "Y-S" => "节气单",
        "Y-F" => "预报单",
        "Y-W" => "预警单",
        "Y-O" => "作业单",
        "Y-E" => "应急单",
        "Y-R" => "复盘单",
        _ => "",
    }
}

pub fn scene_cn(s: &str) -> &'static str {
    match s {
        "field" => "露地",
        "facility" => "设施",
        "both" => "通用",
        _ => "",
    }
}

fn compound_actions(id: &str) -> &'static [&'static str] {
    match id {
        "dry_hot_wind" => &["GX-ACT-T01", "GX-ACT-T08", "GX-ACT-C05"],
        "storm_convection" => &["GX-ACT-T06", "GX-ACT-C03"],
        "cold_wave_wind" => &["GX-ACT-T02", "GX-ACT-M01"],
        "severe_convection_heat" => &["GX-ACT-T03", "GX-ACT-T01"],
        _ => &[],
    }
}

/// 该等级对应的 GXI 下界（用于滞回裕度判断）。
pub fn gxi_band_threshold(alert: i64, bands: &Value) -> f64 {
    if alert <= 0 {
        jf(bands, "gxi_0").unwrap_or(0.85)
    } else if alert == 1 {
        jf(bands, "gxi_1").unwrap_or(0.70)
    } else if alert == 2 {
        jf(bands, "gxi_2").unwrap_or(0.50)
    } else {
        0.0
    }
}

/// 光相 §D.3.3 滞回：升级即时；降级需连续 n 次 GXI ≥ 目标档阈值 + margin 且无越界。
pub fn hysteresis_step(
    raw_alert: i64,
    cur_alert: i64,
    gxi: f64,
    bands: &Value,
    override_alert: i64,
    alert_d: i64,
    n: i64,
    margin: f64,
    mut pending: i64,
) -> (i64, i64) {
    if raw_alert >= cur_alert {
        return (raw_alert, 0);
    }
    let thr = gxi_band_threshold(raw_alert, bands);
    let margin_ok = gxi >= thr + margin;
    let no_override = override_alert == 0;
    let d_ok = alert_d <= raw_alert;
    if margin_ok && no_override && d_ok {
        pending += 1;
        if pending >= n {
            return (raw_alert, 0);
        }
        return (cur_alert, pending);
    }
    (cur_alert, 0)
}

/// D.4.1：向区间中心收缩 ρ 后的最近点；单侧范围只对有限一侧收缩。
pub fn target_value(
    v: f64,
    lo: Option<f64>,
    hi: Option<f64>,
    crit_lo: Option<f64>,
    crit_hi: Option<f64>,
    rho: f64,
) -> Option<f64> {
    match (lo, hi) {
        (Some(lo), Some(hi)) => {
            let r = 0.5 * (hi - lo);
            let a = lo + rho * r;
            let b = hi - rho * r;
            Some(v.max(a).min(b))
        }
        (Some(lo), None) => {
            let r = crit_lo.map(|c| lo - c).unwrap_or(lo.abs());
            let a = lo + rho * r;
            Some(v.max(a))
        }
        (None, Some(hi)) => {
            let r = crit_hi.map(|c| c - hi).unwrap_or(hi.abs());
            let b = hi - rho * r;
            Some(v.min(b))
        }
        _ => None,
    }
}

/// 类型感知的数值文案：Python `_fmt`（float 用 nd 位小数，int 原样，None 用 —）。
pub fn fmt_json(v: &Value, nd: usize) -> String {
    if v.is_null() {
        return "—".to_string();
    }
    if v.is_f64() {
        return format!("{:.*}", nd, v.as_f64().unwrap());
    }
    if let Some(i) = v.as_i64() {
        return i.to_string();
    }
    if let Some(u) = v.as_u64() {
        return u.to_string();
    }
    v.to_string()
}

pub fn fmt_f(v: f64, nd: usize) -> String {
    format!("{:.*}", nd, v)
}

pub fn fmt_opt(v: Option<f64>, nd: usize) -> String {
    match v {
        Some(x) => fmt_f(x, nd),
        None => "—".to_string(),
    }
}

/// 动作场景是否适用于地块场景（both 恒适用；site_scene 为 both 时不限）。
pub fn scene_allows(meta: &Value, site_scene: &str) -> bool {
    if site_scene.is_empty() || site_scene == "both" {
        return true;
    }
    let sc = meta.get("scene").and_then(|v| v.as_str()).unwrap_or("both");
    sc == "both" || sc == site_scene
}

const REV_CONTAIN_REASON: &str =
    "宋术可逆性=局部止损：停止增量投入（宋术 §6.2.2 / 药疗 §7.3）";
const REV_STOP_REASON: &str =
    "宋术可逆性=放弃/改种：无介入，仅记录归档（华术 §7.3 / E.2 A 单）";

struct ActionsBuilder<'a> {
    lib: &'a Value,
    site_scene: String,
    candidates: BTreeMap<String, Value>,
    order: Vec<String>,
    suppressed: Vec<Value>,
    reversibility: String,
}

impl<'a> ActionsBuilder<'a> {
    fn suppress(&mut self, code: &str, meta: &Value, reason: &str, sub: Option<&str>) {
        if self
            .suppressed
            .iter()
            .any(|s| s.get("code").and_then(|v| v.as_str()) == Some(code))
        {
            return;
        }
        let sub_val = match sub {
            Some(s) => json!(s),
            None => Value::Null,
        };
        self.suppressed.push(json!({
            "code": code,
            "name": js(meta, "name"),
            "scene": meta.get("scene").and_then(|v| v.as_str()).unwrap_or("both"),
            "substitute": sub_val,
            "reason": reason,
        }));
    }

    fn add(&mut self, code_in: &str, reason: &str, target: Option<Value>, severity: f64) {
        if self.lib.get(code_in).map(|m| m.is_object()).unwrap_or(false) == false {
            return;
        }
        // 宋术可逆性闸门（A1，2026-12-21）：STOP=放弃/改种 → 无介入（华术 §7.3 / E.2 A 单「无介入，仅记录」）；
        // CONTAIN=局部止损 → 停止增量投入：投入品需求声明（药疗 Φ₂）全部抑制（药疗 §7.3「局部止损+改种」/「放弃药疗」）。
        if self.reversibility == "STOP" {
            let m0 = self.lib.get(code_in).cloned().unwrap();
            self.suppress(code_in, &m0, REV_STOP_REASON, None);
            return;
        }
        if self.reversibility == "CONTAIN" && js(&self.lib.get(code_in).cloned().unwrap(), "kind") == "input_declaration" {
            let m0 = self.lib.get(code_in).cloned().unwrap();
            self.suppress(code_in, &m0, REV_CONTAIN_REASON, None);
            return;
        }
        let mut code = code_in.to_string();
        let mut meta = self.lib.get(&code).cloned().unwrap();
        let mut orig: Option<String> = None;
        let mut note = String::new();
        if !scene_allows(&meta, &self.site_scene) {
            let sub = meta
                .get("substitute")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let sub_ok = !sub.is_empty()
                && self
                    .lib
                    .get(&sub)
                    .map(|m| m.is_object() && scene_allows(m, &self.site_scene))
                    .unwrap_or(false);
            if sub_ok {
                orig = Some(code.clone());
                let orig_scene = meta
                    .get("scene")
                    .and_then(|v| v.as_str())
                    .unwrap_or("both")
                    .to_string();
                self.suppress(&code, &meta, reason, Some(&sub));
                code = sub.clone();
                meta = self.lib.get(&code).cloned().unwrap();
                let orig_name = self
                    .lib
                    .get(orig.as_ref().unwrap())
                    .and_then(|m| m.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                note = format!(
                    "（{}替代{}动作 {}「{}」）",
                    scene_cn(&self.site_scene),
                    scene_cn(&orig_scene),
                    orig.as_ref().unwrap(),
                    orig_name
                );
            } else {
                self.suppress(&code, &meta, reason, None);
                return;
            }
        }
        if !self.candidates.contains_key(&code) {
            let c = json!({
                "code": code,
                "name": js(&meta, "name"),
                "channel": js(&meta, "channel"),
                "target": js(&meta, "target"),
                "side_effect": js(&meta, "side_effect"),
                "kind": js(&meta, "kind"),
                "scene": meta.get("scene").and_then(|v| v.as_str()).unwrap_or("both"),
                "executor": js(&meta, "executor"),
                "guard": js(&meta, "guard"),
                "reasons": [],
                "targets": [],
                "severity": 0.0,
            });
            self.candidates.insert(code.clone(), c);
            self.order.push(code.clone());
        }
        // 同一触发只保留一条原因；带“替代”说明的版本优先
        let c = self.candidates.get_mut(&code).unwrap();
        let reasons = c.get_mut("reasons").unwrap().as_array_mut().unwrap();
        let prefix = format!("{reason}（");
        if !note.is_empty() {
            let full = format!("{reason}{note}");
            let mut replaced = false;
            for r in reasons.iter_mut() {
                let rs = r.as_str().unwrap_or("");
                if rs == reason {
                    *r = json!(full);
                    replaced = true;
                    break;
                }
                if rs.starts_with(&prefix) {
                    replaced = true;
                    break;
                }
            }
            if !replaced {
                reasons.push(json!(full));
            }
        } else if !reasons.iter().any(|r| {
            let rs = r.as_str().unwrap_or("");
            rs == reason || rs.starts_with(&prefix)
        }) {
            reasons.push(json!(reason));
        }
        if let Some(orig) = &orig {
            let obj = c.as_object_mut().unwrap();
            let arr_val = obj.entry("substituted_from").or_insert_with(|| json!([]));
            let arr = arr_val.as_array_mut().unwrap();
            if !arr.iter().any(|x| x.as_str() == Some(orig.as_str())) {
                arr.push(json!(orig));
            }
        }
        if let Some(t) = target {
            let targets = c.get_mut("targets").unwrap().as_array_mut().unwrap();
            if !targets.iter().any(|x| x == &t) {
                targets.push(t);
            }
        }
        let cur = c.get("severity").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if severity > cur {
            c.as_object_mut().unwrap().insert("severity".into(), json!(severity));
        }
    }
}

fn action_codes(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default()
}

pub fn build_actions(
    snap: &Value,
    prof: &Value,
    gxi_res: &Value,
    drv_res: &Value,
    final_alert: i64,
    s0_degraded: bool,
    reversibility: &str,
) -> Value {
    let lib = jget(prof, "action_library");
    let param_actions = jget(prof, "param_actions");
    let rho = jf(jget(prof, "gxi"), "rho").unwrap_or(0.25);
    let site_scene = jget(prof, "site")
        .get("scene")
        .and_then(|v| v.as_str())
        .unwrap_or("both")
        .to_string();
    let mut b = ActionsBuilder {
        lib,
        site_scene,
        candidates: BTreeMap::new(),
        order: Vec::new(),
        suppressed: Vec::new(),
        reversibility: reversibility.to_string(),
    };

    // 1) 参数偏离/越界驱动
    //    偏离动作门限（2026-12-17 约定，S0）：只有 d ≥ d_min（或已越界 d>1）才生成农事动作；
    //    0 < d < d_min 的轻微偏离只进监测提示（gentle_devs），不触发动作为的是避免"偏离 2% 就排水晒田"。
    let d_min = jf(jget(jget(prof, "gxi"), "action_gate"), "d_min").unwrap_or(0.30);
    let mut gentle_devs: Vec<Value> = Vec::new();
    for r in jarr(gxi_res, "params") {
        let status = r.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if status != "偏离" && status != "越界" {
            continue;
        }
        let side = r.get("side").and_then(|v| v.as_str()).unwrap_or("");
        let value = r.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let lo_v = r.get("lo").cloned().unwrap_or(Value::Null);
        let hi_v = r.get("hi").cloned().unwrap_or(Value::Null);
        let lo_f = lo_v.as_f64();
        let hi_f = hi_v.as_f64();
        let crit_lo = r.get("crit_lo").and_then(|v| v.as_f64());
        let crit_hi = r.get("crit_hi").and_then(|v| v.as_f64());
        let h = r.get("h").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let d = r.get("d").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let d_raw = r.get("d_raw").and_then(|v| v.as_f64()).unwrap_or(d);
        let rel = if side == "low" { "低于" } else { "高于" };
        let hi_txt = if hi_v.is_null() { "∞".to_string() } else { fmt_json(&hi_v, 1) };
        let rng = format!("[{}, {}]", fmt_json(&lo_v, 1), hi_txt);
        let reason = format!(
            "{} {} {} {}适宜范围 {}（h={:.2}，d={:.2}）",
            js(r, "name"),
            fmt_f(value, 1),
            js(r, "unit"),
            rel,
            rng,
            h,
            d
        );
        // 轻微偏离：既不越界（d_raw≤1）也未到门限 → 只记提示，不生成动作
        let beyond = status == "越界" || d_raw > 1.0;
        if !beyond && d < d_min {
            gentle_devs.push(json!({
                "param": js(r, "id"),
                "name": js(r, "name"),
                "value": value,
                "unit": js(r, "unit"),
                "side": side,
                "d": d,
                "h": h,
                "reason": reason,
            }));
            continue;
        }
        let codes = param_actions
            .get(js(r, "id"))
            .and_then(|m| m.get(side))
            .map(action_codes)
            .unwrap_or_default();
        let tgt = target_value(value, lo_f, hi_f, crit_lo, crit_hi, rho);
        let tinfo = json!({
            "param": js(r, "id"),
            "name": js(r, "name"),
            "value": value,
            "unit": js(r, "unit"),
            "lo": lo_v,
            "hi": hi_v,
            "target": tgt,
        });
        for code in codes {
            b.add(&code, &reason, Some(tinfo.clone()), d);
        }
    }

    // 2) 四象预警驱动
    let da = jget(prof, "driver_actions");
    let xiang_map = jget(drv_res, "xiang");
    for x in XIANG {
        let info = jget(xiang_map, x);
        let a = info.get("alert").and_then(|v| v.as_i64()).unwrap_or(0);
        if a < 1 {
            continue;
        }
        let pct = jf(info, "pct").unwrap_or(0.0);
        let at = info.get("alert_threshold").and_then(|v| v.as_i64()).unwrap_or(0);
        let mut reason = format!("{}预警 {} 级（气候分位 P{:.0}，阈值判级 {}）", xiang_cn(x), a, pct, at);
        let rtxt = info.get("reason").and_then(|v| v.as_str()).unwrap_or("");
        if !rtxt.is_empty() {
            reason.push('：');
            reason.push_str(rtxt);
        }
        let codes: Vec<String> = match x {
            "wind" => {
                let m = jget(da, "wind");
                match m.get(a.to_string()) {
                    Some(v) if v.is_array() => action_codes(v),
                    _ => m.get("1").map(action_codes).unwrap_or_default(),
                }
            }
            "rain" => {
                let m = jget(da, "rain");
                match m.get(a.to_string()) {
                    Some(v) if v.is_array() => action_codes(v),
                    _ => m.get("1").map(action_codes).unwrap_or_default(),
                }
            }
            "thunder" => {
                let mut codes: Vec<String> = Vec::new();
                let th = jget(jget(prof, "thresholds_by_stage"), js(snap, "stage_code"));
                let t_low_s = jarr(th, "t_low").first().and_then(|v| v.as_f64()).unwrap_or(f64::NEG_INFINITY);
                let t_high_s = jarr(th, "t_high").first().and_then(|v| v.as_f64()).unwrap_or(f64::INFINITY);
                let t_min = snap.get("t_min").and_then(|v| v.as_f64());
                let t_mean = snap.get("t_mean").and_then(|v| v.as_f64());
                let mut cold_on = t_min.map(|t| t <= t_low_s).unwrap_or(false);
                let mut heat_on = t_mean.map(|t| t >= t_high_s).unwrap_or(false);
                if !(cold_on || heat_on) {
                    let terms = jarr(info, "terms");
                    let heat_v = terms.first().and_then(|t| jf(t, "value")).unwrap_or(0.0);
                    let cold_v = terms.get(1).and_then(|t| jf(t, "value")).unwrap_or(0.0);
                    cold_on = cold_v < heat_v;
                    heat_on = heat_v <= cold_v;
                }
                if cold_on {
                    codes.extend(action_codes(jget(da, "thunder_cold")));
                }
                if heat_on {
                    codes.extend(action_codes(jget(da, "thunder_heat")));
                }
                codes
            }
            _ => {
                // electric
                let mut codes: Vec<String> = Vec::new();
                if pct <= 25.0 {
                    codes.extend(action_codes(jget(da, "electric_low")));
                }
                if a >= 2 {
                    codes.extend(action_codes(jget(da, "electric_high")));
                }
                codes
            }
        };
        for code in codes {
            b.add(&code, &reason, None, a as f64);
        }
    }

    // 3) 复合触发驱动
    let sustained: Vec<String> = jarr(drv_res, "compound_sustained")
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    for c in jarr(drv_res, "compound_today") {
        let id = js(c, "id");
        let tag = if sustained.iter().any(|s| s == id) {
            "（持续 2 周期，等级 +1）"
        } else {
            ""
        };
        for code in compound_actions(id) {
            b.add(code, &format!("复合触发：{}{}", js(c, "name"), tag), None, 2.0);
        }
    }

    // 4) 无动作 → 常规监测；Alert 0 追加阶段常规农事
    let mut routine: Vec<Value> = Vec::new();
    if b.candidates.is_empty() {
        let rm = jget(prof, "routine_monitor");
        routine.push(json!({"code": js(rm, "code"), "name": js(rm, "name"), "note": js(rm, "note")}));
    }
    if final_alert == 0 {
        let stage_routines = jget(jget(prof, "routine_by_stage"), js(snap, "stage_code"));
        if let Some(arr) = stage_routines.as_array() {
            for r in arr {
                routine.push(json!({"code": "ROUTINE-STAGE", "name": js(r, "name"), "note": js(r, "note")}));
            }
        }
    }

    // 5) 排序、编号、补全优先级/时限
    let mut ordered: Vec<(usize, String)> = b
        .order
        .iter()
        .enumerate()
        .map(|(i, c)| (i, c.clone()))
        .collect();
    ordered.sort_by(|x, y| {
        let sx = b.candidates[&x.1].get("severity").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let sy = b.candidates[&y.1].get("severity").and_then(|v| v.as_f64()).unwrap_or(0.0);
        sy.partial_cmp(&sx)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(x.0.cmp(&y.0))
    });

    let mut actions: Vec<Value> = Vec::new();
    let doc_type = if final_alert == 0 {
        "Y-F"
    } else if final_alert == 3 {
        "Y-E"
    } else {
        "Y-O"
    };
    let rho_txt = format!("{}", rho);
    for (i, (_, code)) in ordered.iter().enumerate() {
        let mut act: Map<String, Value> = b.candidates[code].as_object().unwrap().clone();
        act.insert("seq".into(), json!(format!("A-{:02}", i + 1)));
        act.insert("priority".into(), json!(priority(final_alert)));
        act.insert("response_h".into(), response_h(final_alert));
        act.insert("exec_h".into(), exec_h(final_alert));
        act.insert("receipt_h".into(), json!(receipt_h(final_alert)));
        act.insert("confirm".into(), json!(confirm_of(final_alert)));
        act.insert("doc_type".into(), json!(doc_type));
        let kind = act.get("kind").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let targets = act.get("targets").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if kind == "input_declaration" {
            let tgt_txt = if !targets.is_empty() {
                targets
                    .iter()
                    .map(|t| {
                        format!(
                            "{} 目标 {} {}",
                            js(t, "name"),
                            fmt_opt(t.get("target").and_then(|v| v.as_f64()), 1),
                            js(t, "unit")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("；")
            } else {
                act.get("target").and_then(|v| v.as_str()).unwrap_or("").to_string()
            };
            act.insert(
                "demand".into(),
                json!(format!("需求声明：{}（不指定产品与剂量，移交药疗 Φ₂）", tgt_txt)),
            );
            // 结构化需求声明（2026-12-17，光相 D.4.5 → 药疗 Φ₂ 字段级接口）
            let pharm = prof.get("pharma_interface").cloned().unwrap_or(Value::Null);
            let t0 = targets.first().cloned().unwrap_or(Value::Null);
            let region = js(snap, "region_code");
            let date_c = js(snap, "date").replace('-', "");
            let site_id = js(snap, "site_id");
            act.insert(
                "demand_schema".into(),
                json!({
                    "demand_id": format!("DM-{region}-{date_c}-{}{}", act.get("code").and_then(|v| v.as_str()).unwrap_or(""), ""),
                    "target_param": t0.get("param").cloned().or_else(|| act.get("target").cloned()).unwrap_or(Value::Null),
                    "param_name": t0.get("name").cloned().or_else(|| act.get("target").cloned()).unwrap_or(Value::Null),
                    "observed_value": t0.get("value").cloned().unwrap_or(Value::Null),
                    "target_value": t0.get("target").cloned().unwrap_or(Value::Null),
                    "unit": t0.get("unit").cloned().unwrap_or(Value::Null),
                    "side": t0.get("side").cloned().or_else(|| act.get("side").cloned()).unwrap_or(Value::Null),
                    "constraint": {
                        "step_max": pharm.get("step_max").cloned().unwrap_or(Value::Null),
                        "phi_h": pharm.get("phi_h").cloned().unwrap_or(Value::Null),
                        "mrl": pharm.get("mrl").cloned().unwrap_or(Value::Null),
                    },
                    "requested_by": format!("GXD-{site_id}-{date_c}-001"),
                    "deadline": snap.get("assess_time").cloned().unwrap_or(Value::Null),
                    "status": pharm.get("default_status").and_then(|v| v.as_str()).unwrap_or("OPEN"),
                    "route": "药疗 Φ₂（选产品与剂量）/ 华术 Φ₂（介入节律）",
                }),
            );
        }
        if !targets.is_empty() {
            let acc = targets
                .iter()
                .map(|t| {
                    format!(
                        "{} 回到目标 {} {} 的收缩区间（ρ={}）",
                        js(t, "name"),
                        fmt_opt(t.get("target").and_then(|v| v.as_f64()), 1),
                        js(t, "unit"),
                        rho_txt
                    )
                })
                .collect::<Vec<_>>()
                .join("；");
            act.insert("acceptance".into(), json!(acc));
        } else {
            act.insert(
                "acceptance".into(),
                json!("按动作库目标与守卫条件复核（见验收单 Y-R）"),
            );
        }
        actions.push(Value::Object(act));
    }

    let mut demand: Vec<Value> = actions
        .iter()
        .filter(|a| a.get("kind").and_then(|v| v.as_str()) == Some("input_declaration"))
        .cloned()
        .collect();
    let mut field: Vec<Value> = actions
        .iter()
        .filter(|a| a.get("kind").and_then(|v| v.as_str()) != Some("input_declaration"))
        .cloned()
        .collect();
    let mut suppressed = b.suppressed;
    if s0_degraded {
        actions = Vec::new();
        demand = Vec::new();
        field = Vec::new();
        suppressed = Vec::new();
        routine = vec![json!({
            "code": "S0-DEGRADED",
            "name": "数据缺测率超限：仅归档，不签发预警与作业单，先补测/检修",
            "note": "QYP-L0-G-13",
        })];
    }

    json!({
        "actions": actions,
        "field_actions": field,
        "demand_declarations": demand,
        "routine": routine,
        "suppressed": suppressed,
        "gentle_devs": gentle_devs,
    })
}

pub fn build_orders(
    snap: &Value,
    prof: &Value,
    final_alert: i64,
    actions: &[Value],
    s0_degraded: bool,
    assess_time: &str,
    is_solar_term: bool,
    reversibility: &str,
) -> Vec<Value> {
    if s0_degraded {
        return Vec::new();
    }
    let region = snap
        .get("region_code")
        .and_then(|v| v.as_str())
        .unwrap_or("000");
    let ymd = js(snap, "date").replace('-', "");
    let site = jget(prof, "site");
    let oid = |t: &str| -> String { format!("QY-{t}-{region}-{ymd}-001") };
    let gdd = snap.get("gdd_cum").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let status = js(prof, "status");
    let status_head = status.split('：').next().unwrap_or("");
    let base = json!({
        "target": format!("{}·{}示例田块", js(site, "name"), js(prof, "crop_name")),
        "crop": js(prof, "crop_name"),
        "variety": js(prof, "variety"),
        "stage": format!("{}（GDD {:.0} ℃·d）", js(snap, "stage_name"), gdd),
        "param_cluster": format!("{} / {}", js(prof, "pack_id"), status_head),
        "issued_at": assess_time,
        "alert_level": final_alert,
        "priority": priority(final_alert),
        "valid_from": assess_time,
        "valid_to": "事件结束 / 下一评估周期",
    });
    let codes: Vec<String> = actions
        .iter()
        .map(|a| js(a, "code").to_string())
        .collect();

    let solar_term = crate::util::solar_term(js(snap, "date"));
    let make = |t: &str, parent: Option<&str>, extra: Option<Map<String, Value>>| -> Value {
        let mut o = base.as_object().unwrap().clone();
        o.insert("order_id".into(), json!(oid(t)));
        o.insert("type".into(), json!(t));
        o.insert("type_name".into(), json!(order_type_name(t)));
        o.insert(
            "parent_id".into(),
            match parent {
                Some(p) => json!(p),
                None => Value::Null,
            },
        );
        o.insert("response_h".into(), response_h(final_alert));
        o.insert("confirm".into(), json!(confirm_of(final_alert)));
        o.insert(
            "actions".into(),
            if t == "Y-O" || t == "Y-E" { json!(codes) } else { json!([]) },
        );
        if let Some(ex) = extra {
            for (k, v) in ex {
                o.insert(k, v);
            }
        }
        Value::Object(o)
    };

    // 节气单 Y-S（2026-12-17）：节气交接日附加（气阳 §H.2：Y-S 节气基线 → Y-F → 触发 → Y-W → Y-O / Y-E）
    let ys: Option<Value> = if is_solar_term {
        let mut extra_s = Map::new();
        extra_s.insert("solar_term".into(), json!(solar_term));
        extra_s.insert("is_solar_term".into(), json!(true));
        extra_s.insert(
            "note".into(),
            json!("节气单：节气交接基线（Y-S→Y-F→触发→Y-W→派生 Y-O / 升级 Y-E；事后 → Y-R）"),
        );
        Some(make("Y-S", None, Some(extra_s)))
    } else {
        None
    };
    let mut out: Vec<Value>;
    if final_alert == 0 {
        let mut extra = Map::new();
        extra.insert(
            "note".into(),
            json!("常规预报单：无预警触发，仅归档并附阶段常规农事"),
        );
        out = vec![make("Y-F", None, Some(extra))];
    } else {
        let yf = make("Y-F", None, None);
        let yf_id = js(&yf, "order_id").to_string();
        let mut extra_w = Map::new();
        extra_w.insert("trigger".into(), json!("Alert ≥ 1：四象分位/阈值或 GXI 越界"));
        let yw = make("Y-W", Some(&yf_id), Some(extra_w));
        let yw_id = js(&yw, "order_id").to_string();
        if final_alert == 3 {
            let mut extra_e = Map::new();
            let mut trig = "Alert = 3：严重胁迫，紧急处置，同步 Φ₄ 损失评估与宋术登记".to_string();
            if reversibility == "CONTAIN" {
                // 宋术 §6.2.2 / 药疗 §7.3：局部止损——止损与改种并行，停止增量投入
                trig.push_str("；宋术：局部止损（停止增量投入，止损与改种并行）");
            } else if reversibility == "STOP" {
                // 华术 §7.3 / E.2 A 单：不可逆 → 无介入，仅记录归档
                trig.push_str("；宋术：放弃/改种（无介入，仅记录归档）");
            }
            extra_e.insert("trigger".into(), json!(trig));
            let ye = make("Y-E", Some(&yw_id), Some(extra_e));
            out = vec![yf, yw, ye];
        } else {
            let mut extra_o = Map::new();
            extra_o.insert("trigger".into(), json!("由 Y-W 派生：按动作清单执行并回执"));
            let yo = make("Y-O", Some(&yw_id), Some(extra_o));
            out = vec![yf, yw, yo];
        }
    }
    if let Some(s) = ys {
        out.insert(0, s);
    }
    out
}

/// 单日决策。state 为滞回/复合持续状态（跨日传递）；返回 (decision, new_state)。
pub fn decide(
    snap: &Value,
    prof: &Value,
    gxi_res: &Value,
    drv_res: &Value,
    state: Option<&Value>,
) -> (Value, Value) {
    let gcfg = jget(prof, "gxi");
    let hcfg = jget(gcfg, "hysteresis");
    let bands = jget(gcfg, "bands");
    let n_hyst = jf(hcfg, "n").unwrap_or(2.0) as i64;
    let margin = jf(hcfg, "margin").unwrap_or(0.02);

    let alert_gxi = gxi_res.get("alert_gxi").and_then(|v| v.as_i64()).unwrap_or(0);
    let alert_d = drv_res.get("alert_d").and_then(|v| v.as_i64()).unwrap_or(0);
    // 2026-12-17 定稿：Alert = max(Alert_QiYang, Alert_GXI, Alert_override)，不做跨分量加和。
    // 之前 raw=max(alert_gxi, alert_d)，其中 alert_gxi 已含 alert_override；显式并入 alert_override 后结果不变（最大仍是 max(alert_gxi, alert_d)）。
    let alert_override = gxi_res.get("alert_override").and_then(|v| v.as_i64()).unwrap_or(0);
    let raw_alert = alert_gxi.max(alert_d).max(alert_override);
    let cur_alert = state
        .and_then(|s| s.get("alert"))
        .and_then(|v| v.as_i64())
        .unwrap_or(raw_alert);
    let mut pending = state
        .and_then(|s| s.get("pending_downgrade"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let s0 = snap.get("degraded_s0").and_then(|v| v.as_bool()).unwrap_or(false);
    let final_alert: i64;
    let hyst: Value;
    if s0 {
        final_alert = 0;
        pending = 0;
        hyst = json!({
            "applied": true,
            "note": "S0 降级：缺测率超限，强制仅归档（不签发预警）",
            "raw_alert": raw_alert,
            "state_alert": cur_alert,
        });
    } else {
        let gxi_v = gxi_res.get("gxi").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let override_alert = gxi_res.get("alert_override").and_then(|v| v.as_i64()).unwrap_or(0);
        let (fa, p) = hysteresis_step(
            raw_alert,
            cur_alert,
            gxi_v,
            bands,
            override_alert,
            alert_d,
            n_hyst,
            margin,
            pending,
        );
        final_alert = fa;
        pending = p;
        let note = if raw_alert >= cur_alert {
            "升级即时生效"
        } else if final_alert == raw_alert {
            "降级需连续 n=2 次且 GXI≥阈值+0.02、无越界"
        } else {
            "降级滞回中：保留上一等级"
        };
        hyst = json!({
            "applied": final_alert != raw_alert,
            "note": note,
            "raw_alert": raw_alert,
            "state_alert": cur_alert,
            "pending_downgrade": pending,
        });
    }

    // 宋术可逆性（A1，2026-12-21）：decide 先读宋术（V / ΔV / W 临界 → RESCUE/CONTAIN/STOP），
    // 作为动作集合与单据的闸门；Alert 等级语义不变（宋术只改动作/单据，不改 alert）。
    let hist: Vec<Value> = state
        .and_then(|s| s.get("gxi_hist"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut win: Vec<Value> = hist.iter().map(|g| json!({"gxi": g})).collect();
    win.push(json!({"gxi": gxi_res.get("gxi").cloned().unwrap_or(Value::Null)}));
    let rev_params = crate::specialize::songshu_params();
    let rev = crate::songshu_rev::evaluate_reversibility(gxi_res, final_alert, &win, &rev_params);
    let rev_code = rev.get("code").and_then(|v| v.as_str()).unwrap_or("RESCUE").to_string();
    let mut acts = build_actions(snap, prof, gxi_res, drv_res, final_alert, s0, &rev_code);
    // 轻微偏离（0<d<d_min）只进 routine 监测提示，不生成农事动作（2026-12-17 约定）
    if let Some(gentle) = acts.get("gentle_devs").and_then(|v| v.as_array()).cloned() {
        if !gentle.is_empty() {
            if let Some(routine) = acts.get_mut("routine").and_then(|v| v.as_array_mut()) {
                for g in &gentle {
                    routine.push(json!({
                        "code": "PARAM-DEV",
                        "name": format!("{} {}", js(g, "name"), if js(g, "side") == "low" { "偏低" } else { "偏高" }),
                        "note": format!("{}（d={:.2} 未达动作门限，仅监测）", js(g, "reason"), g.get("d").and_then(|v| v.as_f64()).unwrap_or(0.0)),
                    }));
                }
            }
        }
    }
    let assess_time = js(snap, "assess_time");
    let is_solar = crate::util::is_solar_term_day(js(snap, "date"));
    let prev_alert = state.and_then(|s| s.get("alert")).and_then(|v| v.as_i64()).unwrap_or(final_alert);
    if !s0 && rev_code == "STOP" {
        // 宋术 §6.2.2 / 华术 §7.3：不可逆 → 放弃介入，仅记录归档（不签发抢救动作）
        let v = rev.get("V").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let dv = rev.get("delta").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let vc = rev.get("v_crit").and_then(|x| x.as_f64()).unwrap_or(0.20);
        if let Some(routine) = acts.get_mut("routine").and_then(|v| v.as_array_mut()) {
            routine.push(json!({
                "code": "SONGSHU-STOP",
                "name": "宋术判定不可逆：放弃抢救，转清园/改种（仅记录归档）",
                "note": format!("V={:.3} < V_crit {:.2} 且 7 天 ΔV={:+.3} < 0（宋术 §2 定义 2.2 死亡判定）", v, vc, dv),
            }));
        }
    }
    let action_arr: Vec<Value> = acts
        .get("actions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut orders = build_orders(snap, prof, final_alert, &action_arr, s0, assess_time, is_solar, &rev_code);
    // 复盘单 Y-R（2026-12-17）：前一日为警报（prev_alert ≥ 1）而本日降为 0 → 事件结束，生成复盘单
    if prev_alert >= 1 && final_alert == 0 && !s0 {
        let region = snap.get("region_code").and_then(|v| v.as_str()).unwrap_or("000");
        let ymd = js(snap, "date").replace('-', "");
        let mut yr = Map::new();
        if let Some(first) = orders.first() {
            if let Some(o) = first.as_object() {
                for (k, v) in o {
                    if !matches!(k.as_str(), "order_id" | "type" | "type_name" | "parent_id" | "actions" | "trigger" | "solar_term" | "is_solar_term" | "note") {
                        yr.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        yr.insert("order_id".into(), json!(format!("QY-Y-R-{region}-{ymd}-001")));
        yr.insert("type".into(), json!("Y-R"));
        yr.insert("type_name".into(), json!(order_type_name("Y-R")));
        yr.insert("parent_id".into(), json!(format!("QY-Y-W-{region}-{ymd}-001")));
        yr.insert("actions".into(), json!([]));
        yr.insert("response_h".into(), Value::Null);
        yr.insert("confirm".into(), json!("自动"));
        yr.insert("trigger".into(), json!("复盘单：前一日 Alert ≥ 1，本日降为 0（事件结束）→ 复盘回写参数集群（Y-R）"));
        yr.insert("prev_alert".into(), json!(prev_alert));
        orders.push(Value::Object(yr));
    }

    // ---- 代理数据降级（03 §3 约定 5）：越界偏差已封顶；确认方式升一级 + 强制现场复核 ----
    let mut proxy_caveats: Vec<Value> = Vec::new();
    if !s0 {
        for r in jarr(gxi_res, "params") {
            let is_proxy = r.get("proxy").and_then(|v| v.as_bool()).unwrap_or(false);
            let capped = r.get("proxy_capped").and_then(|v| v.as_bool()).unwrap_or(false);
            let status = r.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if is_proxy && (capped || status == "越界") {
                let d = r.get("d").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let d_raw = r.get("d_raw").and_then(|v| v.as_f64()).unwrap_or(d);
                proxy_caveats.push(json!({
                    "param": js(r, "id"),
                    "name": js(r, "name"),
                    "value": r.get("value").cloned().unwrap_or(Value::Null),
                    "unit": js(r, "unit"),
                    "status": status,
                    "d_raw": d_raw,
                    "d_used": d,
                    "proxy_capped": capped,
                    "data_source": r.get("data_source").and_then(|v| v.as_str()).unwrap_or("era5_0_7cm"),
                    "note": r.get("obs_note").and_then(|v| v.as_str()).unwrap_or(""),
                }));
            }
        }
    }
    let base_confirm = confirm_of(final_alert).to_string();
    let mut confirm = base_confirm.clone();
    let strict = jget(gcfg, "proxy")
        .get("confirm_strict")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if !proxy_caveats.is_empty() && strict {
        confirm = confirm_strict(&base_confirm).to_string();
        if confirm != base_confirm {
            if let Some(arr) = acts.get_mut("actions").and_then(|v| v.as_array_mut()) {
                for a in arr.iter_mut() {
                    a.as_object_mut().unwrap().insert("confirm".into(), json!(confirm));
                }
            }
            for o in orders.iter_mut() {
                o.as_object_mut().unwrap().insert("confirm".into(), json!(confirm));
            }
        }
        let cap = gxi_res.get("proxy_d_cap").and_then(|v| v.as_f64()).unwrap_or(1.0);
        let ds = proxy_caveats[0]
            .get("data_source")
            .and_then(|v| v.as_str())
            .unwrap_or("era5_0_7cm");
        if let Some(routine) = acts.get_mut("routine").and_then(|v| v.as_array_mut()) {
            routine.push(json!({
                "code": "DATA-CHECK-SOIL",
                "name": "现场实测复核土壤墒情（代理数据越界，确认前完成）",
                "note": format!("数据源 {}（代理）；越界偏差已封顶 d={:.1}", ds, cap),
            }));
        }
    }

    let decision = json!({
        "alert": final_alert,
        "alert_components": {
            "qi_yang": alert_d,
            "gxi": alert_gxi,
            "override": alert_override,
            "raw": raw_alert,
            "final": final_alert,
            "rule": "Alert = max(Alert_QiYang, Alert_GXI, Alert_override)，跨分量不叠加；滞后仅对 GXI 降级生效",
        },
        "raw_alert": raw_alert,
        "state_cn": state_cn(final_alert),
        "priority": priority(final_alert),
        "response_h": response_h(final_alert),
        "exec_h": exec_h(final_alert),
        "receipt_h": receipt_h(final_alert),
        "confirm": confirm,
        "confirm_upgraded": confirm != base_confirm,
        "hysteresis": hyst,
        "s0_degraded": s0,
        "reversibility": {"code": rev_code, "cn": rev.get("cn").cloned().unwrap_or(Value::Null),
                          "V": rev.get("V").cloned().unwrap_or(Value::Null), "delta": rev.get("delta").cloned().unwrap_or(Value::Null),
                          "source": "songshu"},
        "data_caveats": proxy_caveats,
        "proxy_limited": !proxy_caveats.is_empty(),
        "actions": acts.get("actions").cloned().unwrap_or(json!([])),
        "field_actions": acts.get("field_actions").cloned().unwrap_or(json!([])),
        "demand_declarations": acts.get("demand_declarations").cloned().unwrap_or(json!([])),
        "routine": acts.get("routine").cloned().unwrap_or(json!([])),
        "suppressed_actions": acts.get("suppressed").cloned().unwrap_or(json!([])),
        "orders": orders,
    });
    let mut hist_new = hist;
    hist_new.push(gxi_res.get("gxi").cloned().unwrap_or(Value::Null));
    let new_state = json!({
        "alert": final_alert,
        "pending_downgrade": pending,
        "compound_ids": drv_res.get("compound_ids_today").cloned().unwrap_or(json!([])),
        "gxi_hist": hist_new,
    });
    (decision, new_state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hysteresis_basics() {
        let bands = json!({"gxi_0": 0.85, "gxi_1": 0.7, "gxi_2": 0.5});
        // 升级即时
        assert_eq!(hysteresis_step(2, 0, 0.4, &bands, 0, 0, 2, 0.02, 0), (2, 0));
        // 降级需连续 2 次
        assert_eq!(hysteresis_step(0, 1, 0.90, &bands, 0, 0, 2, 0.02, 0), (1, 1));
        assert_eq!(hysteresis_step(0, 1, 0.90, &bands, 0, 0, 2, 0.02, 1), (0, 0));
        // 越界时不降级
        assert_eq!(hysteresis_step(0, 1, 0.90, &bands, 2, 0, 2, 0.02, 0), (1, 0));
    }

    #[test]
    fn target_value_cases() {
        assert_eq!(target_value(0.0, Some(20.0), Some(50.0), Some(8.0), Some(100.0), 0.25), Some(23.75));
        assert_eq!(target_value(10.0, Some(12.0), None, Some(10.0), None, 0.25), Some(12.5));
        assert_eq!(target_value(30.0, None, Some(22.0), None, Some(32.0), 0.25), Some(19.5));
        assert_eq!(target_value(5.0, None, None, None, None, 0.25), None);
    }
}
