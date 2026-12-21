//! 链路编排：把 ①→②→③→④ 串起来；支持单日评估与多日窗口（滞回/复合持续状态跨日传递）。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::audit::record_audit;
use crate::clock::{make_clock, now_utc_iso};
use crate::decide::decide;
use crate::drivers::{compute_climatology, evaluate_drivers, quantiles_of, XIANG};
use crate::gxi::evaluate_gxi;
use crate::preprocess::build_snapshot_rt;
use crate::realtime::{overlay_current, pick_current, realtime_block};
use crate::util::{add_days, jf, jget, js};

pub const MIN_POS_SAMPLES: usize = 10;

/// 气候窗口 → 四象驱动样本 → 正样本排序数组 + P75/P90/P97（按评估日物候阶段同口径计算）。
pub fn prepare_climatology(profile: &Value, clim_raw: &[Value], assess_snap: &Value) -> Value {
    let clim = compute_climatology(clim_raw, profile, js(assess_snap, "stage_code"), jf(assess_snap, "lai").unwrap_or(1.0));
    let qcfg = jget(jget(profile, "drivers"), "quantile_alert");
    let samples_val = clim.get("samples").cloned().unwrap_or(json!({}));
    let mut samples: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for x in XIANG {
        let vals: Vec<f64> = samples_val
            .get(x)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
            .unwrap_or_default();
        samples.insert(x.to_string(), vals);
    }

    let mut sorted_pos: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut n_pos: BTreeMap<String, usize> = BTreeMap::new();
    let mut quantiles = serde_json::Map::new();
    for x in XIANG {
        let all = &samples[x];
        let mut pos: Vec<f64> = all.iter().filter(|v| **v > 0.0).cloned().collect();
        pos.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let npos = pos.len();
        sorted_pos.insert(x.to_string(), pos.clone());
        n_pos.insert(x.to_string(), npos);

        let mut one: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        let (basis, q_input) = if npos >= MIN_POS_SAMPLES {
            one.insert(x.to_string(), pos);
            ("positive", one)
        } else {
            one.insert(x.to_string(), all.clone());
            ("all", one)
        };
        let qv = quantiles_of(&q_input, qcfg);
        let mut q = qv.get(x).and_then(|v| v.as_object()).cloned().unwrap_or_default();
        q.insert("basis".into(), json!(basis));
        q.insert("n_pos".into(), json!(npos));
        q.insert("n_all".into(), json!(all.len()));
        quantiles.insert(x.to_string(), Value::Object(q));
    }

    let mut sp = serde_json::Map::new();
    for (k, v) in &sorted_pos {
        sp.insert(k.clone(), json!(v));
    }
    let mut np = serde_json::Map::new();
    for (k, v) in &n_pos {
        np.insert(k.clone(), json!(v));
    }
    json!({
        "sorted_pos": Value::Object(sp),
        "n_pos": Value::Object(np),
        "quantiles": Value::Object(quantiles),
        "n_days": clim.get("n_days").cloned().unwrap_or(json!(0)),
    })
}

fn clim_maps(clim: &Value) -> (BTreeMap<String, Vec<f64>>, BTreeMap<String, usize>) {
    let mut sorted: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut npos: BTreeMap<String, usize> = BTreeMap::new();
    for x in XIANG {
        let vals = clim
            .get("sorted_pos")
            .and_then(|m| m.get(x))
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_f64()).collect())
            .unwrap_or_default();
        sorted.insert(x.to_string(), vals);
        let n = clim
            .get("n_pos")
            .and_then(|m| m.get(x))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        npos.insert(x.to_string(), n);
    }
    (sorted, npos)
}

pub fn run_day(
    profile: &Value,
    daily: &Value,
    hourly: &Value,
    clim_sorted: &BTreeMap<String, Vec<f64>>,
    date_str: &str,
    hour: u32,
    state: Option<&Value>,
    fetched_at: &str,
    source: &str,
    n_pos: Option<&BTreeMap<String, usize>>,
    realtime: Option<Value>,
) -> Result<(Value, Value), String> {
    let snap = build_snapshot_rt(daily, hourly, profile, date_str, hour, fetched_at, source, realtime)?;
    let prev_combo: Option<BTreeSet<String>> = state
        .and_then(|s| s.get("compound_ids"))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect());
    let drv = evaluate_drivers(
        &snap,
        profile,
        Some(clim_sorted),
        prev_combo.as_ref(),
        n_pos,
        MIN_POS_SAMPLES,
    );
    let gxi = evaluate_gxi(&snap, profile);
    let (decision, new_state) = decide(&snap, profile, &gxi, &drv, state);
    let result = json!({
        "date": date_str,
        "hour": hour,
        "snapshot": snap,
        "drivers": drv,
        "gxi": gxi,
        "decision": decision,
    });
    Ok((result, new_state))
}

/// 多日窗口评估（含滞回/复合持续状态跨日传递）+ 审计段。
fn truthy_realtime(data: &Value) -> bool {
    match data.get("realtime") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => pick_current(data).is_some(),
        Some(_) => true,
    }
}


/// window 项的四象分位摘要：{pct, alert, quantile_enabled}
fn xiang_q(res: &Value, x: &str) -> Value {
    let xi = res.get("drivers").and_then(|d| d.get("xiang")).and_then(|m| m.get(x));
    match xi {
        Some(v) => json!({
            "pct": v.get("pct").cloned().unwrap_or(json!(0.0)),
            "alert": v.get("alert").cloned().unwrap_or(json!(0)),
            "quantile_enabled": v.get("quantile_enabled").cloned().unwrap_or(json!(false)),
        }),
        None => json!({"pct": 0.0, "alert": 0, "quantile_enabled": false}),
    }
}

pub fn run_window(
    profile: &Value,
    data: &Value,
    assess_date: &str,
    hour: u32,
    window_days: usize,
    use_system_clock: bool,
    clock_offset_limit_ms: f64,
) -> Result<Value, String> {
    let daily = jget(data, "daily");
    let hourly0 = jget(data, "hourly");
    let fetched_at = data.get("fetched_at").and_then(|v| v.as_str()).unwrap_or("").to_string();

    // 实时观测（2026-12-18）：data 带 current 且未显式关闭 realtime 时，覆盖评估时刻小时槽。
    // 只改小时值，日值 / 7 天窗口 / 水平衡保持原样；对外只多 snapshot["realtime"] 与 meta.realtime。
    let (rt_block, hourly_owned): (Option<Value>, Option<Value>) = if truthy_realtime(data) {
        match pick_current(data) {
            Some(cur) => (
                Some(realtime_block(cur, "open-meteo-current")),
                Some(overlay_current(hourly0, cur)),
            ),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let hourly: &Value = hourly_owned.as_ref().unwrap_or(hourly0);

    // 先用评估日的快照确定物候阶段，再算气候分位（同口径）
    let assess_snap = build_snapshot_rt(daily, hourly, profile, assess_date, hour, &fetched_at, "Open-Meteo", rt_block.clone())?;
    let clim_raw = data.get("clim_raw").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let clim = prepare_climatology(profile, &clim_raw, &assess_snap);
    let (sorted_pos, n_pos) = clim_maps(&clim);

    let mut state = json!({});
    let mut window: Vec<Value> = Vec::new();
    let mut last_result: Option<Value> = None;
    for offset in (0..window_days).rev() {
        let ds = add_days(assess_date, -(offset as i64))?;
        let (res, new_state) = run_day(
            profile,
            daily,
            hourly,
            &sorted_pos,
            &ds,
            hour,
            Some(&state),
            &fetched_at,
            "Open-Meteo（公开气象数据）",
            Some(&n_pos),
            if ds == assess_date { rt_block.clone() } else { None },
        )?;
        let alert = res.get("decision").and_then(|d| d.get("alert")).and_then(|v| v.as_i64()).unwrap_or(0);
        let raw_alert = res.get("decision").and_then(|d| d.get("raw_alert")).and_then(|v| v.as_i64()).unwrap_or(0);
        window.push(json!({
            "date": ds,
            "gxi": res.get("gxi").and_then(|g| g.get("gxi")).cloned().unwrap_or(Value::Null),
            "alert": alert,
            "raw_alert": raw_alert,
            "alert_gxi": res.get("gxi").and_then(|g| g.get("alert_gxi")).cloned().unwrap_or(Value::Null),
            // 2026-12-17 改名 Alert_QiYang（保留 alert_d 旧键 alias）
            "alert_qi_yang": res.get("drivers").and_then(|d| d.get("alert_d")).cloned().unwrap_or(Value::Null),
            "alert_d": res.get("drivers").and_then(|d| d.get("alert_d")).cloned().unwrap_or(Value::Null),
            "dominant": res.get("drivers").and_then(|d| d.get("dominant")).cloned().unwrap_or(Value::Null),
            "stage": res.get("snapshot").and_then(|s| s.get("stage_name")).cloned().unwrap_or(Value::Null),
            // 2026-12-18：逐日四象分位摘要（热力图用；window 不进快照/决策哈希，不影响 golden 四哈希）
            "xiang": {
                "wind": xiang_q(&res, "wind"),
                "rain": xiang_q(&res, "rain"),
                "thunder": xiang_q(&res, "thunder"),
                "electric": xiang_q(&res, "electric"),
            },
        }));
        state = new_state;
        last_result = Some(res);
    }
    let mut result = last_result.ok_or_else(|| "窗口为空".to_string())?;
    let obj = result.as_object_mut().unwrap();
    obj.insert("window".into(), json!(window));
    obj.insert(
        "climatology".into(),
        json!({
            "quantiles": clim.get("quantiles").cloned().unwrap_or(json!({})),
            "n_days": clim.get("n_days").cloned().unwrap_or(json!(0)),
            "years": "2016–2025",
            "half_window_days": 15,
        }),
    );
    obj.insert(
        "profile".into(),
        json!({
            "pack_id": js(profile, "pack_id"),
            "version": js(profile, "version"),
            "status": js(profile, "status"),
            "crop_name": js(profile, "crop_name"),
            "variety": js(profile, "variety"),
            "site": profile.get("site").cloned().unwrap_or(json!({})),
            "sowing_md": js(profile, "sowing_md"),
            "rho": jf(jget(profile, "gxi"), "rho").unwrap_or(0.25),
            "persistence": jget(jget(profile, "drivers"), "compound_persistence").clone(),
        }),
    );
    let generated_at = now_utc_iso()[..19].to_string();
    obj.insert(
        "meta".into(),
        json!({
            "engine": "xu-qiyang-guangxiang v0.1.0 (rust)",
            "generated_at": generated_at,
            "fetched_at": fetched_at,
            "sources": data.get("sources").cloned().unwrap_or(json!([])),
            "source_name": "Open-Meteo（公开气象数据）",
            "window_days": window_days,
            "assess_hour": hour,
            "realtime": rt_block.is_some(),
        }),
    );
    if rt_block.is_some() {
        let cur = pick_current(data).cloned().unwrap_or(Value::Null);
        let now_utc = crate::clock::now_utc_iso();
        let age = crate::realtime::obs_age_s(&cur, &now_utc);
        let stale = crate::realtime::is_stale(&cur, &now_utc, crate::realtime::STALE_AFTER_S);
        if let Some(m) = obj.get_mut("meta").and_then(|v| v.as_object_mut()) {
            m.insert("realtime".into(), json!({
                "obs_time": rt_block.as_ref().and_then(|b| b.get("obs_time")).cloned().unwrap_or(Value::Null),
                "age_s": age,
                "stale": stale,
                "note": "观测滞后为接收时刻信息，不进快照哈希",
            }));
        }
    }

    let assess_time = result
        .get("snapshot")
        .and_then(|s| s.get("assess_time"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let clock_fn = make_clock(use_system_clock, &assess_time, clock_offset_limit_ms);
    let audit = record_audit(&result, profile, Some(clock_fn.as_ref()));
    result.as_object_mut().unwrap().insert("audit".into(), audit);
    // 2026-12-18：特化模块派生视图（华术/药疗）；在 audit 之后算，不进任何哈希
    let sp = crate::specialize::build_specialize(&result);
    result.as_object_mut().unwrap().insert("specialize".into(), sp);
    Ok(result)
}
