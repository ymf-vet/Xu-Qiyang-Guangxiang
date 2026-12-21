//! 徐农分特化模块接入层（Rust 版，2026-12-18）：华术五相 + 药疗六象。
//!
//! 与 Python `engine/specialize/` 同构的轻量实现：纯函数，只读 `result`（snapshot/drivers/gxi/decision）
//! + 编译期内嵌参数 `profiles/specialize.json`（与 Python 读同一文件，避免改 profile_hash）；
//! 输出挂 `result["specialize"]`，**不进入任何哈希**（audit 已在此之前算完）。

use serde_json::{json, Map, Value};

use crate::util::{jarr, jget, js};

const PARAMS_JSON: &str = include_str!("../../profiles/specialize.json");

fn params() -> Value {
    serde_json::from_str(PARAMS_JSON).unwrap_or(Value::Null)
}

/// 宋术可逆性参数（profiles/specialize.json songshu 段；decide() 与 build_songshu() 共用）。
pub fn songshu_params() -> Value {
    params().get("songshu").cloned().unwrap_or(Value::Null)
}

fn fval(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

fn ival(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(|x| x.as_i64()).unwrap_or(0)
}

fn bval(v: &Value, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}

fn clamp2(v: f64) -> f64 {
    v.clamp(0.0, 2.0)
}

fn round4(x: f64) -> f64 {
    (x * 10000.0).round() / 10000.0
}

const PHASES: [&str; 5] = ["hu", "lu", "xiong", "yuan", "he"];

fn phase_cn(p: &str) -> &'static str {
    match p {
        "hu" => "虎相·急救",
        "lu" => "鹿相·精准",
        "xiong" => "熊相·持续",
        "yuan" => "猿相·协同",
        "he" => "鹤相·调和",
        _ => "",
    }
}

fn action_phase(a: &Value, alert: i64) -> &'static str {
    let code = js(a, "code");
    let kind = js(a, "kind");
    if kind == "input_declaration" {
        return if alert <= 1 { "he" } else { "lu" };
    }
    if alert >= 2 {
        return "hu";
    }
    if code.ends_with("T06") || code.ends_with("M01") || code.ends_with("T01") {
        return if js(a, "priority") == "P0" { "hu" } else { "lu" };
    }
    if code.ends_with("C03") || code.ends_with("C04") || code.ends_with("C05") {
        return "xiong";
    }
    if code.ends_with("L03") || code.ends_with("T07") || code.ends_with("T08") {
        return "lu";
    }
    "xiong"
}

fn weights(params: &Value, stage: &str, dom_phase: &str, alert: i64) -> [f64; 5] {
    let sw = jget(params, "stage_weights");
    if sw.is_object() {
        if let Some(row) = sw.get(stage) {
            let mut vec = [0.0_f64; 5];
            for (i, p) in PHASES.iter().enumerate() {
                vec[i] = fval(row, p).unwrap_or(0.0);
            }
            let s: f64 = vec.iter().sum();
            if s > 0.0 {
                for x in vec.iter_mut() {
                    *x = round4(*x / s);
                }
                return vec;
            }
        }
    }
    let mut base: [f64; 5] = if alert >= 3 {
        [0.40, 0.20, 0.20, 0.12, 0.08]
    } else if alert == 2 {
        [0.30, 0.28, 0.22, 0.12, 0.08]
    } else if alert == 1 {
        [0.10, 0.35, 0.30, 0.13, 0.12]
    } else {
        [0.12, 0.25, 0.35, 0.15, 0.13]
    };
    if let Some(i) = PHASES.iter().position(|p| *p == dom_phase) {
        base[i] += 0.12;
    }
    let s: f64 = base.iter().sum();
    for x in base.iter_mut() {
        *x = round4(*x / s);
    }
    base
}

pub fn build_huashu(result: &Value, params: &Value) -> Value {
    let snap = jget(result, "snapshot");
    let drv = jget(result, "drivers");
    let dec = jget(result, "decision");
    let alert = ival(dec, "alert");
    let stage = js(snap, "stage_name").to_string();
    let gates_p = jget(params, "gates");
    let wind = fval(snap, "wind_max").or_else(|| fval(snap, "wind_ms")).unwrap_or(0.0);
    let precip = fval(snap, "precip_h").unwrap_or(0.0);
    let t_max = fval(snap, "t_max").or_else(|| fval(snap, "t_air")).unwrap_or(0.0);
    let t_min = fval(snap, "t_min").or_else(|| fval(snap, "t_air")).unwrap_or(0.0);
    let xi = jget(drv, "xiang");
    let rain_pct = fval(jget(xi, "rain"), "pct").unwrap_or(0.0);
    let thunder_alert = ival(jget(xi, "thunder"), "alert");
    let electric_alert = ival(jget(xi, "electric"), "alert");
    let g_wind = fval(gates_p, "wind_speed_max_spray").unwrap_or(5.0);
    let g_rain = fval(gates_p, "rain_24h_mm_defer_leaf").unwrap_or(10.0);
    let g_cold = fval(gates_p, "cold_drop_c_advance").unwrap_or(8.0);
    let g_heat = fval(gates_p, "heat_c_avoid_noon").unwrap_or(32.0);
    let mut gates: Vec<Value> = Vec::new();
    if wind > g_wind {
        gates.push(json!({"code":"HS-G1","phase":"hu","rule":format!("风速 {:.1} m/s > {:.0} m/s：暂停叶面喷雾，改土壤/沟渠介入", wind, g_wind)}));
    }
    if precip >= g_rain || rain_pct >= 75.0 {
        gates.push(json!({"code":"HS-G2","phase":"hu","rule":format!("降水 {:.1} mm/h（雨象 P{:.0}）：推迟叶面施药，提前清沟排水（虎相）", precip, rain_pct)}));
    }
    if t_min <= g_cold || thunder_alert >= 1 {
        gates.push(json!({"code":"HS-G3","phase":"hu","rule":format!("最低温 {:.1} ℃ / 雷象预警 {}：提前防冻（虎相前置）", t_min, thunder_alert)}));
    }
    if t_max >= g_heat || electric_alert >= 2 {
        gates.push(json!({"code":"HS-G4","phase":"lu","rule":format!("最高温 {:.1} ℃ / 电象预警 {}：避开正午，改清晨/傍晚介入（鹿相）", t_max, electric_alert)}));
    }
    let mut acts: Vec<Value> = Vec::new();
    for a in jarr(dec, "actions") {
        let dom = action_phase(a, alert);
        let alpha = weights(params, &stage, dom, alert);
        let prio = js(a, "priority");
        let resp_h = a.get("response_h").and_then(|v| v.as_i64());
        let (rhythm, follow) = if prio == "P0" || resp_h.map(|h| h <= 1).unwrap_or(false) {
            (json!({"window_h":1,"intensity":"★★★★★","mode":"急救（<1h 响应，6h 内完成）"}), if dom == "hu" { "xiong" } else { dom })
        } else if resp_h.map(|h| h <= 4).unwrap_or(false) {
            (json!({"window_h":resp_h.unwrap_or(4),"intensity":"★★★★☆","mode":"精准（4h 响应，当日完成）"}), "lu")
        } else {
            (json!({"window_h":24,"intensity":"★★★☆☆","mode":"常规（24h 内完成）"}), "xiong")
        };
        let name = js(a, "name");
        let path = if js(a, "kind") == "input_declaration" {
            "需求声明→药疗选品；路径由药疗/华术联合定（叶面/灌根/土施）"
        } else if name.contains("排水") || name.contains("清沟") {
            "田间沟渠（土壤/根际）"
        } else if name.contains("冠层") || name.contains("遮阳") {
            "冠层/设施结构"
        } else {
            "田间作业"
        };
        acts.push(json!({
            "seq": a.get("seq").cloned().unwrap_or(Value::Null),
            "code": js(a, "code"), "name": name,
            "phase": dom, "phase_cn": phase_cn(dom),
            "alpha": {"hu": alpha[0], "lu": alpha[1], "xiong": alpha[2], "yuan": alpha[3], "he": alpha[4]},
            "rhythm": rhythm, "path": path,
            "follow_phase": follow, "follow_phase_cn": phase_cn(follow),
        }));
    }
    let stage_alpha = weights(params, &stage, if alert >= 2 { "hu" } else if alert == 1 { "lu" } else { "xiong" }, alert);
    let mut best = 0;
    for i in 1..5 {
        if stage_alpha[i] > stage_alpha[best] {
            best = i;
        }
    }
    let dom_stage = PHASES[best];
    json!({
        "module": "huashu", "version": "HS-PC-0.1",
        "stage": stage, "alert": alert,
        "dominant_phase": dom_stage, "dominant_phase_cn": phase_cn(dom_stage),
        "stage_alpha": {"hu": stage_alpha[0], "lu": stage_alpha[1], "xiong": stage_alpha[2], "yuan": stage_alpha[3], "he": stage_alpha[4]},
        "gates": gates, "actions": acts,
        "note": "介入结构派生视图：只读评估结果，不进 snapshot/decision 哈希；需求声明不指定产品与剂量。"
    })
}

fn param_of<'a>(gxi: &'a Value, pid: &str) -> Option<&'a Value> {
    gxi.get("params").and_then(|p| p.as_array()).and_then(|arr| arr.iter().find(|p| js(p, "id") == pid))
}

pub fn build_yaoliao(result: &Value, params: &Value) -> Value {
    let snap = jget(result, "snapshot");
    let drv = jget(result, "drivers");
    let gxi = jget(result, "gxi");
    let mut th = Map::new();
    th.insert("ok".into(), json!(0.35));
    th.insert("mild".into(), json!(0.70));
    th.insert("moderate".into(), json!(1.20));
    th.insert("trigger".into(), json!(0.50));
    if let Some(t) = params.get("thresholds").and_then(|v| v.as_object()) {
        for (k, v) in t {
            if v.is_number() {
                th.insert(k.clone(), v.clone());
            }
        }
    }
    let t_ok = th.get("ok").and_then(|v| v.as_f64()).unwrap_or(0.35);
    let t_mild = th.get("mild").and_then(|v| v.as_f64()).unwrap_or(0.70);
    let t_mod = th.get("moderate").and_then(|v| v.as_f64()).unwrap_or(1.20);
    let t_trig = th.get("trigger").and_then(|v| v.as_f64()).unwrap_or(0.50);
    let w_ch = fval(jget(params, "weights"), "CH").unwrap_or(0.4);
    let w_de = fval(jget(params, "weights"), "DE").unwrap_or(0.35);
    let w_ei = fval(jget(params, "weights"), "EI").unwrap_or(0.25);
    let xi = jget(drv, "xiang");
    let t_max = fval(snap, "t_max");
    let t_min = fval(snap, "t_min");
    let rh = fval(snap, "rh_mean");
    let heat = t_max.map(|v| clamp2((v - 30.0) / 5.0)).unwrap_or(0.0);
    let cold = t_min.map(|v| clamp2((5.0 - v) / 5.0)).unwrap_or(0.0);
    let mut defi = 0.0_f64;
    if let Some(p) = param_of(gxi, "WHT-L1") {
        if let Some(h) = p.get("h").and_then(|v| v.as_f64()) {
            defi += clamp2((1.0 - h) * 2.0) * 0.5;
        }
    }
    if let Some(p) = param_of(gxi, "WHT-T2") {
        if js(p, "status") == "越界" {
            if let (Some(v), Some(lo)) = (fval(p, "value"), fval(p, "lo")) {
                if v < lo {
                    defi += 1.0;
                }
            }
        }
    }
    let mut exc = 0.0_f64;
    if let Some(p) = param_of(gxi, "WHT-T2") {
        if js(p, "status") == "越界" {
            if let (Some(v), Some(hi)) = (fval(p, "value"), fval(p, "hi")) {
                if v > hi {
                    exc += 1.0;
                }
            }
        }
    }
    let rain_alert = ival(jget(xi, "rain"), "alert");
    exc += (rain_alert as f64 * 0.8).min(2.0);
    let thunder_alert = ival(jget(xi, "thunder"), "alert");
    exc += (thunder_alert as f64 * 0.5).min(1.0);
    let mut surf = 0.0_f64;
    let mut inner = 0.0_f64;
    let over: Vec<&Value> = gxi.get("params").and_then(|p| p.as_array()).map(|a| a.iter().filter(|p| js(p, "status") == "越界").collect()).unwrap_or_default();
    if !over.is_empty() {
        let has_t = over.iter().any(|p| js(p, "channel") == "T");
        let has_l = over.iter().any(|p| js(p, "channel") == "L");
        if has_t && has_l {
            surf = 1.0;
            inner = 1.0;
        } else if has_l {
            surf = 1.2;
            inner = 0.4;
        } else {
            surf = 0.4;
            inner = 1.2;
        }
    }
    if rh.map(|v| v >= 90.0).unwrap_or(false) {
        inner = clamp2(inner + 0.4);
    }
    let theta_ch = heat - cold;
    let theta_de = exc - defi;
    let theta_ei = surf - inner;
    let d = ((w_ch * theta_ch * theta_ch + w_de * theta_de * theta_de + w_ei * theta_ei * theta_ei).sqrt() * 1000.0).round() / 1000.0;
    let level = if d <= t_ok { "平衡" } else if d <= t_mild { "轻度" } else if d <= t_mod { "中度" } else { "重度" };
    let need = d >= t_trig;
    let six = json!({
        "cold": round4((-theta_ch).max(0.0)), "heat": round4(theta_ch.max(0.0)),
        "def": round4((-theta_de).max(0.0)), "exc": round4(theta_de.max(0.0)),
        "surf": round4(theta_ei.max(0.0)), "inner": round4((-theta_ei).max(0.0)),
    });
    let six_cn = json!({
        "寒象": six["cold"], "热象": six["heat"], "虚象": six["def"],
        "实象": six["exc"], "表象": six["surf"], "里象": six["inner"],
    });
    // 主导两象 → 证候名
    let mut pairs: Vec<(&str, f64, &str)> = vec![
        ("cold", six["cold"].as_f64().unwrap_or(0.0), "寒"),
        ("heat", six["heat"].as_f64().unwrap_or(0.0), "热"),
        ("def", six["def"].as_f64().unwrap_or(0.0), "虚"),
        ("exc", six["exc"].as_f64().unwrap_or(0.0), "实"),
        ("surf", six["surf"].as_f64().unwrap_or(0.0), "表"),
        ("inner", six["inner"].as_f64().unwrap_or(0.0), "里"),
    ];
    pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let tops: Vec<&(&str, f64, &str)> = pairs.iter().filter(|p| p.1 > 0.15).take(2).collect();
    let syndrome = if tops.is_empty() { "balanced".to_string() } else { tops.iter().map(|p| p.0).collect::<Vec<_>>().join("-") };
    let syndrome_cn = if tops.is_empty() { "和平".to_string() } else { tops.iter().map(|p| p.2).collect::<Vec<_>>().join("") };
    let mut modules: Vec<Value> = Vec::new();
    if need {
        if six["exc"].as_f64().unwrap_or(0.0) >= 0.5 {
            modules.push(json!({"role":"君","target":"实象","demand":"排涝降渍 / 根际增氧（土壤水分回到适宜区间）"}));
        }
        if six["def"].as_f64().unwrap_or(0.0) >= 0.5 {
            modules.push(json!({"role":"君","target":"虚象","demand":"补充冠层截光（PAR 回到适宜区间）与根际水分"}));
        }
        if six["cold"].as_f64().unwrap_or(0.0) >= 0.5 {
            modules.push(json!({"role":"君","target":"寒象","demand":"低温缓释 / 防冻保护（保温、减少夜间散热）"}));
        }
        if six["heat"].as_f64().unwrap_or(0.0) >= 0.5 {
            modules.push(json!({"role":"君","target":"热象","demand":"降温缓释（遮阳、通风、避开正午）"}));
        }
        if six["exc"].as_f64().unwrap_or(0.0) >= 0.5 {
            modules.push(json!({"role":"臣","target":"实象/里象","demand":"根际微生态恢复（排水后补菌/通气）"}));
        }
        if six["def"].as_f64().unwrap_or(0.0) >= 0.5 {
            modules.push(json!({"role":"臣","target":"虚象","demand":"叶面营养补充（与冠层管理协同）"}));
        }
        modules.push(json!({"role":"佐","target":"全象","demand":"药害/肥害风险缓冲；按 pharma_interface 约束（安全间隔期/残留）"}));
        modules.push(json!({"role":"使","target":"全象","demand":"施用助剂与时机选择由华术介入结构约束"}));
    }
    let mut hints: Vec<Value> = Vec::new();
    if rain_alert >= 2 {
        hints.push(json!({"code":"YL-H1","text":"雨象预警 ≥2：叶面施用窗口受限，优先土壤/沟渠路径；见表里轴偏聚"}));
    }
    if t_max.map(|v| v >= 32.0).unwrap_or(false) {
        hints.push(json!({"code":"YL-H2","text":"高温 ≥32℃：避免正午施用，药害风险升高"}));
    }
    let wind = fval(snap, "wind_max").or_else(|| fval(snap, "wind_ms")).unwrap_or(0.0);
    if wind > 5.0 {
        hints.push(json!({"code":"YL-H3","text":"风速 >5 m/s：暂停叶面喷雾"}));
    }
    json!({
        "module": "yaoliao", "version": "XNF-YL-P0.1",
        "six": six, "six_cn": six_cn,
        "axes": {"CH": round4(theta_ch), "DE": round4(theta_de), "EI": round4(theta_ei)},
        "D": d, "level": level, "need_prescription": need,
        "syndrome": syndrome, "syndrome_cn": syndrome_cn,
        "modules": modules, "hints": hints,
        "note": "六象辨证派生视图：只读评估结果，不进 snapshot/decision 哈希；投入品只给需求声明，不指定产品与剂量。"
    })
}


/// 宋术（Φ₁ 内部 · 逆向特化）：消亡五维诊断轻量版（与 Python `engine/specialize/songshu.py` 同构）。
pub fn build_songshu(result: &Value, params: &Value) -> Value {
    let snap = jget(result, "snapshot");
    let drv = jget(result, "drivers");
    let gxi = jget(result, "gxi");
    let dec = jget(result, "decision");
    let window = jarr(result, "window");
    let v_alert = fval(params, "v_alert").unwrap_or(0.50);
    let v_crit = fval(params, "v_crit").unwrap_or(0.20);

    // GXI → V 分段线性标定（与 Python 同锚点；参数可覆盖）
    let gxi_v = fval(gxi, "gxi").unwrap_or(1.0);
    let mut anchors: Vec<(f64, f64)> = params
        .get("gxi_to_v")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|a| {
            let x = a.get(0).and_then(|z| z.as_f64())?;
            let y = a.get(1).and_then(|z| z.as_f64())?;
            Some((x, y))
        }).collect())
        .unwrap_or_default();
    if anchors.is_empty() {
        anchors = vec![(0.50, 0.25), (0.70, 0.50), (0.85, 0.75), (1.00, 1.00)];
    }
    anchors.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut v = anchors[0].1;
    if gxi_v >= anchors[anchors.len() - 1].0 {
        v = anchors[anchors.len() - 1].1;
    } else if gxi_v > anchors[0].0 {
        for i in 0..anchors.len() - 1 {
            let (x0, y0) = anchors[i];
            let (x1, y1) = anchors[i + 1];
            if gxi_v >= x0 && gxi_v <= x1 {
                v = if x1 > x0 { y0 + (y1 - y0) * (gxi_v - x0) / (x1 - x0) } else { y0 };
                break;
            }
        }
    }
    let alert = ival(dec, "alert");
    let xi = jget(drv, "xiang");

    // 窗口趋势
    let vals: Vec<f64> = window.iter().filter_map(|w| w.get("gxi").and_then(|z| z.as_f64())).collect();
    let dv = if vals.len() >= 2 { vals[vals.len() - 1] - vals[0] } else { 0.0 };
    let mut streak = 0i64;
    for w in window.iter().rev() {
        if ival(w, "alert") >= 2 {
            streak += 1;
        } else {
            break;
        }
    }
    let v_trend = if dv < -0.02 { "下降" } else if dv > 0.02 { "上升" } else { "持平" };

    // D 致死因子候选
    let mut cand: Vec<Value> = Vec::new();
    let mut add = |code: &str, name: &str, score: f64, ev: String| {
        if score > 0.0 {
            cand.push(json!({"code": code, "name": name, "posterior": round4(score.clamp(0.0, 1.0)), "evidence": ev}));
        }
    };
    let th = jget(xi, "thunder");
    let term_val = |x: &Value, prefix: &str| -> f64 {
        jarr(x, "terms").iter().filter(|t| js(t, "name").starts_with(prefix)).filter_map(|t| fval(t, "value")).sum()
    };
    // 热害
    let mut heat_sig = 0.0_f64;
    let th_heat = term_val(th, "热害");
    if th_heat < -0.05 { heat_sig = (th_heat.abs() / 0.5).min(1.0); }
    let t_max = fval(snap, "t_max");
    if let Some(tm) = t_max {
        if tm >= 35.0 { heat_sig = heat_sig.max(((tm - 32.0) / 6.0).min(1.0)); }
    }
    if let Some(p) = param_of(gxi, "WHT-T1") {
        if js(p, "status") == "越界" {
            if let (Some(vv), Some(hi)) = (fval(p, "value"), fval(p, "hi")) {
                if vv > hi { heat_sig = heat_sig.max(((vv - hi) / 10.0).min(1.0)); }
            }
        }
    }
    if heat_sig > 0.0 { add("F-HEAT", "热害", heat_sig, format!("最高温 {}℃；雷象热害项 {:.2}", t_max.unwrap_or(0.0), th_heat)); }
    // 冷害
    let mut cold_sig = 0.0_f64;
    let th_cold = term_val(th, "冷害");
    if th_cold < -0.05 { cold_sig = (th_cold.abs() / 0.5).min(1.0); }
    let t_min = fval(snap, "t_min");
    if let Some(tm) = t_min {
        if tm <= 0.0 { cold_sig = cold_sig.max(((0.0 - tm) / 5.0).min(1.0)); }
    }
    if cold_sig > 0.0 { add("F-COLD", "冻害/低温冷害", cold_sig, format!("最低温 {}℃；雷象冷害项 {:.2}", t_min.unwrap_or(0.0), th_cold)); }
    // 涝渍
    let rain = jget(xi, "rain");
    let rain_wl = term_val(rain, "涝渍胁迫");
    let mut wl = 0.0_f64;
    let p_w = param_of(gxi, "WHT-T2");
    if let Some(p) = p_w {
        if js(p, "status") == "越界" {
            if let (Some(vv), Some(hi)) = (fval(p, "value"), fval(p, "hi")) {
                if vv > hi { wl = ((vv - hi) / hi.max(1.0) + 0.5).min(1.0); }
            }
        }
    }
    if rain_wl < -0.05 { wl = wl.max((rain_wl.abs() / 0.3).min(1.0)); }
    if wl > 0.0 { add("F-WATERLOG", "涝渍", wl, format!("土壤含水量 {:?}%（上限 {:?}%）；雨象 P{:.0}", p_w.and_then(|p| fval(p, "value")), p_w.and_then(|p| fval(p, "hi")), fval(rain, "pct").unwrap_or(0.0))); }
    // 干旱
    let mut dr = 0.0_f64;
    if let Some(p) = p_w {
        if js(p, "status") == "越界" {
            if let (Some(vv), Some(lo)) = (fval(p, "value"), fval(p, "lo")) {
                if vv < lo { dr = ((lo - vv) / lo.max(1.0) + 0.5).min(1.0); }
            }
        }
    }
    if dr > 0.0 { add("F-DROUGHT", "干旱", dr, format!("土壤含水量低于下限 {:?}%", p_w.and_then(|p| fval(p, "lo")))); }
    // 光胁迫（PAR 越界）
    let p_l = param_of(gxi, "WHT-L1");
    if let Some(p) = p_l {
        if js(p, "status") == "越界" {
            if let (Some(vv), Some(hi)) = (fval(p, "value"), fval(p, "hi")) {
                if vv > hi { add("F-LIGHT-HI", "强光/高温光抑制", ((vv - hi) / hi.max(1.0) + 0.3).min(1.0), format!("PAR {:.0} 高于上限 {}", vv, hi)); }
            }
            if let (Some(vv), Some(lo)) = (fval(p, "value"), fval(p, "lo")) {
                if vv < lo { add("F-LIGHT-LO", "弱光/碳饥饿", ((lo - vv) / lo.max(1.0) + 0.3).min(1.0), format!("PAR {:.0} 低于下限 {}", vv, lo)); }
            }
        }
    }
    cand.sort_by(|a, b| fval(b, "posterior").partial_cmp(&fval(a, "posterior")).unwrap_or(std::cmp::Ordering::Equal));
    let composite = cand.len() >= 2 && fval(&cand[1], "posterior").unwrap_or(0.0) >= 0.25;
    let d_top = cand.first().map(|c| js(c, "name").to_string()).unwrap_or_else(|| "—".to_string());
    let n_d: i64 = if cand.is_empty() { 0 } else if composite { 2 } else { 1 };
    let cand_top3: Vec<Value> = cand.iter().take(3).cloned().collect();

    // M 死亡方式
    let (m_code, m_name, m_text) = if v < v_crit && dv < 0.0 {
        ("M-DEATH", "不可逆/死亡判定", format!("V={:.2} < 临界 {:.2} 且 7 天变化 {:+.3} < 0，满足死亡判定（宋术 §2 定义2.2）", v, v_crit, dv))
    } else if streak >= 3 {
        ("M-CHRONIC", "慢性胁迫（累积性损伤）", format!("连续 {} 天 Alert≥2 + 7 天 GXI 变化 {:+.3}，属累积性损伤（>14d 窗）", streak, dv))
    } else if alert >= 3 && streak <= 1 && dv <= -0.02 {
        ("M-ACUTE", "急性胁迫（突发）", format!("Alert 刚升至 3（连续 {} 天）且 7 天 GXI 变化 {:+.3}，属 72h 内突发胁迫", streak, dv))
    } else if alert >= 2 {
        ("M-SUBACUTE", "亚急性/过渡态", format!("Alert {}，趋势 {}，尚未确认急性或慢性", alert, v_trend))
    } else {
        ("M-NORMAL", "未达死亡诊断门槛", format!("V={:.2} ≥ 阈值、Alert {}，仅常规监测", v, alert))
    };
    let n_m: i64 = if m_code != "M-NORMAL" { 1 } else { 0 };

    // T 时序
    let t_text = if vals.len() >= 2 {
        format!("7 天 GXI {:.2}→{:.2}（{:+.3}），连续 Alert≥2 {} 天", vals[0], vals[vals.len() - 1], dv, streak)
    } else { "窗口不足".to_string() };
    let n_t: i64 = if vals.len() >= 2 { 1 } else { 0 };

    // I 受害识别
    let over: Vec<&Value> = gxi.get("params").and_then(|p| p.as_array()).map(|a| a.iter().filter(|p| matches!(js(p, "status"), "越界" | "偏离")).collect()).unwrap_or_default();
    let total_w: f64 = gxi.get("params").and_then(|p| p.as_array()).map(|a| a.iter().filter_map(|p| fval(p, "w_eff")).sum()).unwrap_or(0.0);
    let over_w: f64 = over.iter().filter_map(|p| fval(p, "w_eff")).sum();
    let coverage = if total_w > 0.0 { round4(over_w / total_w) } else { 0.0 };
    let over_ids: Vec<Value> = over.iter().map(|p| json!(js(p, "id"))).collect();
    let over_names: Vec<Value> = over.iter().map(|p| json!(js(p, "name"))).collect();
    let n_i: i64 = if over.is_empty() { 0 } else { 1 };

    // W 损伤微观
    let mut w_rows: Vec<Value> = Vec::new();
    for p in &over {
        let vv = match fval(p, "value") { Some(x) => x, None => continue };
        let lo = fval(p, "lo");
        let hi = fval(p, "hi");
        let crit_lo = fval(p, "crit_lo");
        let crit_hi = fval(p, "crit_hi");
        let mut ratio = 0.0_f64;
        if let (Some(ch), Some(h)) = (crit_hi, hi) {
            if vv > h && ch > h { ratio = (vv - h) / (ch - h); }
        } else if let (Some(cl), Some(l)) = (crit_lo, lo) {
            if vv < l && l > cl { ratio = (l - vv) / (l - cl); }
        }
        let ratio = ratio.clamp(0.0, 1.0);
        w_rows.push(json!({"id": js(p, "id"), "name": js(p, "name"), "ratio": round4(ratio), "beyond_crit": ratio >= 1.0}));
    }
    let w_max = w_rows.iter().filter_map(|r| fval(r, "ratio")).fold(0.0_f64, f64::max);
    let w_any_crit = w_rows.iter().any(|r| bval(r, "beyond_crit"));
    let n_w: i64 = if w_rows.is_empty() { 0 } else { 1 };

    // 可逆性 + 证据链
    // 2026-12-21：可逆性判定走共享纯函数 songshu_rev::evaluate_reversibility，decide() 与这里共用同一函数，
    // 保证「decide 闸门用的可逆性」与「看板宋术卡展示的可逆性」永远一致。
    let rev = crate::songshu_rev::evaluate_reversibility(gxi, alert, window, params);
    let reversibility = rev.get("code").and_then(|x| x.as_str()).unwrap_or("RESCUE").to_string();
    let reversibility_cn = rev.get("cn").and_then(|x| x.as_str()).unwrap_or("全力抢救").to_string();
    let alert_death = if v < v_crit { 3 } else if v < v_alert { 2 } else if v < 0.70 { 1 } else { 0 };
    let req = [("D", 3i64), ("M", 2), ("T", 2), ("I", 2), ("W", 2)];
    let got = [("D", n_d), ("M", n_m), ("T", n_t), ("I", n_i), ("W", n_w)];
    let mut chain = 1.0_f64;
    let mut got_map = Map::new();
    let mut req_map = Map::new();
    for ((k, r), (_, g)) in req.iter().zip(got.iter()) {
        chain *= (*g as f64 / *r as f64).min(1.0);
        got_map.insert(k.to_string(), json!(g));
        req_map.insert(k.to_string(), json!(r));
    }
    let obs_ratio = fval(gxi, "coverage").unwrap_or(0.0);
    let conf = (chain * (0.5 + 0.5 * obs_ratio)).clamp(0.0, 1.0);
    let grade = if conf >= 0.85 { "标准签发" } else if conf >= 0.60 { "暂定签发" } else { "仅取证" };
    json!({
        "module": "songshu", "version": "SS-PC-0.1",
        "V": round4(v), "V_trend": v_trend, "delta": round4(dv), "alert_death": alert_death,
        "reversibility": reversibility, "reversibility_cn": reversibility_cn,
        "D": {"candidates": cand_top3, "top": d_top, "composite": composite,
              "note": "无病虫/施药记录数据源，候选仅覆盖气象-土壤-光可推断因子；复合判定：第二高后验 ≥0.25"},
        "M": {"code": m_code, "name": m_name, "text": m_text},
        "T": {"window_x": vals, "delta": round4(dv), "trend": v_trend, "alert_streak": streak, "text": t_text},
        "I": {"coverage": coverage, "over_params": over_ids, "over_names": over_names,
              "note": "无田间调查/遥感数据源：受害范围以越界参数权重覆盖率代理（I 维证据为 1 条，置信度受限）"},
        "W": {"params": w_rows, "max_ratio": round4(w_max), "any_beyond_crit": w_any_crit,
              "note": "无解剖/生化检测数据源：以越界参数到临界值(lo/hi→crit)的归一化距离代理微观损伤；≥1 视为达临界"},
        "evidence": {"required": req_map, "got": got_map, "chain": round4(chain), "confidence": round4(conf), "grade": grade, "coverage": round4(obs_ratio)},
        "note": "宋术消亡诊断派生视图：只读评估结果，不进 snapshot/decision 哈希；V(t) 以 GXI 标定映射；无调查/施药数据，证据链完整度受限。"
    })
}


fn score_band(x: f64, suitable: [f64; 2], crit: [f64; 2], warn: [f64; 2]) -> f64 {
    let low = |x: f64, s: f64, c: f64, w: f64| -> f64 {
        if x >= s { 100.0 }
        else if x >= c { 60.0 + 40.0 * (x - c) / (s - c).max(1e-9) }
        else if x >= w { 60.0 * (x - w) / (c - w).max(1e-9) }
        else { 0.0 }
    };
    let high = |x: f64, s: f64, c: f64, w: f64| -> f64 {
        if x <= s { 100.0 }
        else if x <= c { 60.0 + 40.0 * (c - x) / (c - s).max(1e-9) }
        else if x <= w { 60.0 * (w - x) / (w - c).max(1e-9) }
        else { 0.0 }
    };
    let v = low(x, suitable[0], crit[0], warn[0]).min(high(x, suitable[1], crit[1], warn[1]));
    (v * 10.0).round() / 10.0
}

fn band_label(score: f64) -> &'static str {
    if score >= 90.0 { "适宜" } else if score >= 60.0 { "临界" } else if score > 0.0 { "警戒" } else { "严重超限" }
}

fn pair(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_array()?;
    Some([a.get(0)?.as_f64()?, a.get(1)?.as_f64()?])
}

/// 阳宅（Φ₃ 外部 · 设计侧）：环境设计体检（与 Python `engine/specialize/yangzhai.py` 同构）。
pub fn build_yangzhai(result: &Value, params: &Value) -> Value {
    let snap = jget(result, "snapshot");
    let prof = jget(result, "profile");
    let ind_cfg = jget(params, "indicators");
    let dim_w = jget(params, "dim_weights");
    let crop_weights = jget(params, "crop_weights");
    let grades = params.get("grades").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let min_cov = fval(params, "min_full_coverage").unwrap_or(0.75);

    let site_id = {
        let sid = jget(prof, "site").get("id").and_then(|v| v.as_str()).unwrap_or("default").to_string();
        if sid.is_empty() { "default".to_string() } else { sid }
    };
    let sites = jget(params, "sites");
    let site_cfg = if sites.get(&site_id).is_some() { sites.get(&site_id).cloned().unwrap_or(Value::Null) } else { jget(sites, "default").clone() };
    let site_scores = jget(&site_cfg, "scores");
    let crop = jget(prof, "crop_name").as_str().unwrap_or("").to_string();
    let cw_key = if crop.contains('麦') { "wheat" } else if crop.contains('稻') { "rice" } else { "default" };
    let cw = if jget(crop_weights, cw_key).is_object() { jget(crop_weights, cw_key) } else { jget(crop_weights, "default") };
    let cw_of = |d: &str| -> f64 { fval(cw, d).unwrap_or(0.25) };

    // 6 个代理指标
    let proxy: [(&str, Option<f64>, &str); 6] = [
        ("O1", fval(snap, "par_umol"), "快照 par_umol（PAR 冠层顶部）"),
        ("O3", fval(snap, "soil_moisture_pct"), "快照 soil_moisture_pct（% FC）"),
        ("Q1", fval(snap, "wind_ms"), "快照 wind_ms"),
        ("Q2", fval(snap, "co2_ppm"), "快照 co2_ppm（大气本底 420）"),
        ("Q3", fval(snap, "vpd_kpa"), "快照 vpd_kpa"),
        ("M4", fval(snap, "rh_mean"), "快照 rh_mean"),
    ];
    let mut indicators = Map::new();
    for (code, val, src) in proxy.iter() {
        let cfg = jget(ind_cfg, code);
        let name = cfg.get("name").and_then(|v| v.as_str()).unwrap_or(code).to_string();
        if let Some(fv) = val {
            let sc = match (pair(jget(&cfg, "suitable")), pair(jget(&cfg, "crit")), pair(jget(&cfg, "warn"))) {
                (Some(su), Some(cr), Some(wa)) => score_band(*fv, su, cr, wa),
                _ => 0.0,
            };
            indicators.insert(code.to_string(), json!({"code": code, "name": name, "value": round4(*fv), "score": sc, "source": src, "band": band_label(sc), "suitable": cfg.get("suitable").cloned().unwrap_or(Value::Null)}));
        } else {
            indicators.insert(code.to_string(), json!({"code": code, "name": name, "value": Value::Null, "score": Value::Null, "source": "待录入/缺数据", "band": "待录入"}));
        }
    }
    // 7 个现场小单项
    let site_codes = [("S1", "田块布局对称率"), ("S2", "种植结构明确度"), ("S3", "行向-密度均衡"), ("S4", "四象地形符合度"), ("M1", "土壤基质适配"), ("M2", "覆盖材料适配"), ("M3", "水质品质")];
    for (code, nm) in site_codes {
        let sc = site_scores.get(code).and_then(|v| v.as_f64());
        if let Some(sc) = sc {
            indicators.insert(code.to_string(), json!({"code": code, "name": nm, "value": Value::Null, "score": (sc * 10.0).round() / 10.0, "source": "阳宅小单（现场）", "band": band_label(sc)}));
        } else {
            indicators.insert(code.to_string(), json!({"code": code, "name": nm, "value": Value::Null, "score": Value::Null, "source": "阳宅小单待录入", "band": "待录入"}));
        }
    }

    // 四维分
    let dims_order = ["S", "O", "Q", "M"];
    let dim_cn = |d: &str| -> &'static str { match d { "S" => "空间秩序", "O" => "环境适配", "Q" => "气场流动", "M" => "材质感知", _ => "" } };
    let mut dims = Map::new();
    let mut total_w_recorded = 0.0_f64;
    let mut total_w_all = 0.0_f64;
    for d in dims_order {
        let ws = jget(dim_w, d);
        let mut got_w = 0.0_f64;
        let mut got_s = 0.0_f64;
        if let Some(obj) = ws.as_object() {
            for (code, wv) in obj {
                let w = wv.as_f64().unwrap_or(0.0);
                total_w_all += w * cw_of(d);
                if let Some(ind) = indicators.get(code) {
                    if let Some(sc) = ind.get("score").and_then(|v| v.as_f64()) {
                        got_w += w;
                        got_s += w * sc;
                    }
                }
            }
        }
        total_w_recorded += got_w * cw_of(d);
        let score = if got_w > 0.0 { json!(((got_s / got_w) * 10.0).round() / 10.0) } else { Value::Null };
        dims.insert(d.to_string(), json!({"score": score, "coverage": round4(got_w), "weight": cw_of(d), "name": dim_cn(d)}));
    }

    // AHI
    let mut w_sum = 0.0_f64;
    let mut ahi_num = 0.0_f64;
    for d in dims_order {
        if let Some(sc) = jget(&Value::Object(dims.clone()), d).get("score").and_then(|v| v.as_f64()) {
            w_sum += cw_of(d);
            ahi_num += cw_of(d) * sc;
        }
    }
    let coverage = if total_w_all > 0.0 { round4(total_w_recorded / total_w_all) } else { 0.0 };
    let ahi = if w_sum > 0.0 { Some(((ahi_num / w_sum) * 10.0).round() / 10.0) } else { None };
    let full = coverage >= min_cov;
    let mut grade: Option<String> = None;
    if let Some(a) = ahi {
        for g in &grades {
            let th = g.get(0).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let nm = g.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string();
            if a >= th { grade = Some(nm); break; }
        }
    }
    // 短板维度
    let mut short: Option<(String, f64)> = None;
    for d in dims_order {
        if let Some(sc) = jget(&Value::Object(dims.clone()), d).get("score").and_then(|v| v.as_f64()) {
            if short.as_ref().map(|x| sc < x.1).unwrap_or(true) {
                short = Some((d.to_string(), sc));
            }
        }
    }
    // 待录入 + 建议
    let mut todo: Vec<Value> = Vec::new();
    let mut advice: Vec<Value> = Vec::new();
    let ind_map = indicators.clone();
    for d in dims_order {
        if let Some(obj) = jget(dim_w, d).as_object() {
            for (code, _) in obj {
                if let Some(ind) = ind_map.get(code) {
                    let sc = ind.get("score").and_then(|v| v.as_f64());
                    match sc {
                        None => todo.push(json!({"code": code, "name": ind.get("name").cloned().unwrap_or(Value::Null)})),
                        Some(s) if s < 60.0 => {
                            let txt = match code.as_str() {
                                "O1" => "O1 光合效能偏低（PAR 远低于适宜下限）：核查遮荫/行向/冠层截光，考虑调整行向、间苗或补光".to_string(),
                                "O3" => "O3 水分适配超上限（土壤含水量 %FC 偏高）：核查排水沟、畦面平整与灌排系统，雨前清沟".to_string(),
                                "Q3" => {
                                    let v = ind.get("value").and_then(|v| v.as_f64());
                                    let hi = ind.get("suitable").and_then(|s| s.get(1)).and_then(|v| v.as_f64()).unwrap_or(99.0);
                                    if v.map(|x| x > hi).unwrap_or(false) {
                                        "Q3 VPD 偏高（干热）：增加通风/喷雾降温或灌溉，缓解蒸腾胁迫".to_string()
                                    } else {
                                        "Q3 VPD 偏低（湿度过饱和）：加强通风排湿，降低冠层湿度以抑制病害".to_string()
                                    }
                                }
                                "M4" => "M4 微环境湿度偏高：改善通风/排湿，必要时调整覆盖材料".to_string(),
                                _ => format!("{} {} 处于临界/警戒（{} 分），列入阳宅单整改", code, ind.get("name").and_then(|v| v.as_str()).unwrap_or(""), s),
                            };
                            advice.push(json!(txt));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if let Some((sd, sv)) = &short {
        advice.push(json!(format!("短板维度：{}（{} 分）——优先按阳宅小单补录该维度调研项", dim_cn(sd), sv)));
    }
    let grade_out = if full {
        json!(grade.clone())
    } else if ahi.is_some() {
        json!("部分 AHI · 不评级")
    } else {
        Value::Null
    };
    let partial_note = if full { Value::Null } else { json!(format!("证据覆盖率 {:.0}% < {:.0}%，当前为部分 AHI，不可与 88/78/68/60 分级直接比较", coverage * 100.0, min_cov * 100.0)) };
    json!({
        "module": "yangzhai", "version": "YZ-PC-0.1",
        "site": site_id, "crop": crop,
        "AHI": ahi, "coverage": coverage, "full": full, "grade": grade_out,
        "partial_note": partial_note,
        "dims": dims, "short_dim": short.as_ref().map(|x| x.0.clone()), "short_dim_cn": short.as_ref().map(|x| dim_cn(&x.0)),
        "indicators": Value::Object(indicators), "todo": todo, "advice": advice,
        "note": "阳宅体检派生视图：只读评估结果 + 静态小单；不进 snapshot/decision 哈希；6 项气象/土壤代理 + 7 项待现场录入。"
    })
}

/// 统一入口：{modules, huashu, yaoliao}；单模块失败只带 error，不阻断。
pub fn build_specialize(result: &Value) -> Value {
    let p = params();
    let hs = build_huashu(result, jget(&p, "huashu"));
    let yl = build_yaoliao(result, jget(&p, "yaoliao"));
    let ss = build_songshu(result, jget(&p, "songshu"));
    let yz = build_yangzhai(result, jget(&p, "yangzhai"));
    json!({"modules": ["huashu", "yaoliao", "songshu", "yangzhai"], "huashu": hs, "yaoliao": yl, "songshu": ss, "yangzhai": yz})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songshu_shape_and_calibration() {
        use serde_json::json;
        // 最小 result：GXI 0.735 → V 应在 (0.50, 0.75) 之间；连续 3 天 Alert≥2 → 慢性
        let r = json!({
            "snapshot": {"stage_name": "分蘖期", "t_max": 7.2, "t_min": 3.8, "rh_mean": 92.0, "wind_max": 3.3, "precip_h": 3.5, "soil_moisture_pct": 100.0},
            "drivers": {"alert_d": 2, "xiang": {
                "wind": {"pct": 3.0, "alert": 0, "terms": []},
                "rain": {"pct": 93.0, "alert": 2, "terms": [{"name": "涝渍胁迫", "value": -0.01}]},
                "thunder": {"pct": 0.0, "alert": 0, "terms": [{"name": "热害", "value": 0.0}]},
                "electric": {"pct": 30.0, "alert": 0, "terms": []}
            }},
            "gxi": {"gxi": 0.735, "coverage": 0.78, "alert_gxi": 2,
                "params": [
                    {"id": "WHT-L1", "name": "PAR", "status": "越界", "value": 123.39, "lo": 600, "hi": 1400, "crit_lo": 150, "crit_hi": 2000, "w_eff": 0.22},
                    {"id": "WHT-T2", "name": "土壤含水量", "status": "越界", "value": 100.0, "lo": 60, "hi": 80, "crit_lo": 40, "crit_hi": 95, "w_eff": 0.12}
                ]},
            "decision": {"alert": 3},
            "window": [
                {"date": "2026-12-16", "gxi": 0.85, "alert": 3},
                {"date": "2026-12-17", "gxi": 0.80, "alert": 3},
                {"date": "2026-12-18", "gxi": 0.735, "alert": 3}
            ]
        });
        let p = serde_json::from_str::<Value>(PARAMS_JSON).unwrap();
        let ss = build_songshu(&r, jget(&p, "songshu"));
        assert_eq!(ss["module"], "songshu");
        let v = ss["V"].as_f64().unwrap();
        assert!(v > 0.50 && v < 0.75, "V={v} 应在 GXI 0.70→0.50 与 0.85→0.75 之间");
        assert_eq!(ss["V_trend"], "下降");
        assert_eq!(ss["reversibility"], "CONTAIN");       // 达临界 + Alert 3 → 局部止损
        assert_eq!(ss["M"]["code"], "M-CHRONIC");          // 连续 3 天 Alert≥2
        assert!(ss["D"]["candidates"].as_array().unwrap().iter().any(|c| c["code"] == "F-WATERLOG"));
        let conf = ss["evidence"]["confidence"].as_f64().unwrap();
        assert!(conf < 0.60, "无调查数据时置信度应 <0.60: {conf}");
        assert_eq!(ss["evidence"]["grade"], "仅取证");
        // 正常日：V 高、不应止损
        let mut r2 = r.clone();
        r2["gxi"]["gxi"] = json!(0.996);
        r2["decision"]["alert"] = json!(1);
        r2["gxi"]["params"] = json!([]);
        for w in r2["window"].as_array_mut().unwrap() {
            w["alert"] = json!(1);
            w["gxi"] = json!(0.95);
        }
        let ss2 = build_songshu(&r2, jget(&p, "songshu"));
        assert_eq!(ss2["reversibility"], "RESCUE");
        assert_eq!(ss2["M"]["code"], "M-NORMAL");
    }

    #[test]
    fn yangzhai_partial_and_scored() {
        use serde_json::json;
        let p = serde_json::from_str::<Value>(PARAMS_JSON).unwrap();
        // 无小单录入：只有 6 项代理 → 部分 AHI 不评级，S 维全待录入
        let r = json!({
            "snapshot": {"par_umol": 900.0, "soil_moisture_pct": 70.0, "wind_ms": 1.5, "co2_ppm": 420.0, "vpd_kpa": 0.8, "rh_mean": 65.0},
            "profile": {"site": {"id": "hangzhou"}, "crop_name": "冬小麦"}
        });
        let yz = build_yangzhai(&r, jget(&p, "yangzhai"));
        assert_eq!(yz["module"], "yangzhai");
        assert_eq!(yz["full"], false);
        assert!(yz["grade"].as_str().unwrap().contains("部分 AHI"));
        assert_eq!(yz["dims"]["S"]["score"], Value::Null);
        assert_eq!(yz["dims"]["O"]["coverage"], 0.6);
        assert_eq!(yz["dims"]["Q"]["coverage"], 0.75);
        assert_eq!(yz["todo"].as_array().unwrap().len(), 7);
        assert!(yz["AHI"].as_f64().unwrap() > 80.0);
        // 注入小单分数 + 全部代理在适宜带 → 全覆盖可评级
        let mut p2 = p.clone();
        p2["yangzhai"]["sites"]["zhengzhou"]["scores"] = json!({"S1": 90, "S2": 88, "S3": 85, "S4": 92, "M1": 86, "M2": 84, "M3": 88});
        let r2 = json!({
            "snapshot": {"par_umol": 900.0, "soil_moisture_pct": 70.0, "wind_ms": 1.5, "co2_ppm": 420.0, "vpd_kpa": 0.8, "rh_mean": 65.0},
            "profile": {"site": {"id": "zhengzhou"}, "crop_name": "冬小麦"}
        });
        let yz2 = build_yangzhai(&r2, jget(&p2, "yangzhai"));
        assert_eq!(yz2["full"], true);
        assert!(yz2["coverage"].as_f64().unwrap() >= 0.75);
        assert!(yz2["AHI"].as_f64().unwrap() > 85.0);
        assert_eq!(yz2["todo"].as_array().unwrap().len(), 0);
        assert!(yz2["grade"].as_str().unwrap().contains("级"));
    }

    #[test]
    fn specialize_has_four_modules() {
        use serde_json::json;
        let r = json!({"snapshot": {}, "drivers": {"xiang": {}}, "gxi": {"params": [], "gxi": 0.9, "coverage": 0.8}, "decision": {"alert": 0, "actions": []}, "window": []});
        let sp = build_specialize(&r);
        assert_eq!(sp["modules"], json!(["huashu", "yaoliao", "songshu", "yangzhai"]));
        for k in ["huashu", "yaoliao", "songshu", "yangzhai"] {
            assert!(sp.get(k).map(|v| v.is_object()).unwrap_or(false), "{k}");
            assert!(sp.get(k).and_then(|v| v.get("error")).is_none(), "{k} error");
        }
    }
}
