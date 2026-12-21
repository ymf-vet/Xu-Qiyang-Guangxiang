//! ① 气阳输入：四象驱动算子（风/雨/雷/电）+ 气候分位 + 阈值触发判级 + 复合触发（对应 Python `engine/drivers.py`）。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::preprocess::sat_vapor_pressure_kpa;
use crate::util::{fopt, jarr, jf, jget, js, py_sum};

pub const XIANG: [&str; 4] = ["wind", "rain", "thunder", "electric"];

pub fn xiang_cn(x: &str) -> &'static str {
    match x {
        "wind" => "风象",
        "rain" => "雨象",
        "thunder" => "雷象",
        "electric" => "电象",
        _ => "",
    }
}

fn inp_f(inp: &Value, k: &str) -> Option<f64> {
    inp.get(k).and_then(|x| x.as_f64())
}

/// 四象驱动算子。
pub fn compute_drivers(inp: &Value, prof: &Value) -> Value {
    let cfg = jget(prof, "drivers");
    let stage = js(inp, "stage_code").to_string();
    let lai = inp_f(inp, "lai").unwrap_or(1.0);

    // ---------------- 风象 §3.3.1 ----------------
    let w = jget(cfg, "wind");
    let t_mean = inp_f(inp, "t_mean");
    let rh_mean = inp_f(inp, "rh_mean");
    let es = sat_vapor_pressure_kpa(t_mean.unwrap_or(0.0));
    let ea = es * rh_mean.unwrap_or(0.0) / 100.0;
    let vpd = (es - ea).max(0.0);
    let u = inp_f(inp, "wind_max").unwrap_or(0.0);
    let ca = jf(w, "ca_ppm").unwrap_or(420.0);
    let ci = jf(w, "ci_ppm").unwrap_or(280.0);
    let d_c = (ca - ci) / 1000.0;
    let c_trans = jf(w, "c_trans").unwrap_or(0.0);
    let c_gas = jf(w, "c_gas").unwrap_or(0.0);
    let c_mech = jf(w, "c_mech").unwrap_or(0.0);
    let u_crit = jf(w, "u_crit").unwrap_or(0.0);
    let t_trans = c_trans * u * vpd;
    let t_gas = c_gas * u * d_c;
    let t_mech = -c_mech * (u - u_crit).max(0.0).powi(2);
    let wind = json!({
        "value": t_trans + t_gas + t_mech,
        "inputs": {
            "u(m/s)": u,
            "VPD(kPa)": vpd,
            "ΔC(‰)": d_c,
            "u_crit(m/s)": u_crit,
        },
        "terms": [
            {"name": "蒸腾驱动 c_trans·u·(es−ea)", "value": t_trans},
            {"name": "CO₂ 补充 c_gas·u·(Ca−Ci)", "value": t_gas},
            {"name": "机械损伤 −c_mech·max(u−u_crit,0)²", "value": t_mech},
        ],
    });

    // ---------------- 雨象 §3.3.2 ----------------
    let r = jget(cfg, "rain");
    let precip_sum = inp_f(inp, "precip_sum");
    let p_h = precip_sum.unwrap_or(0.0) / 24.0;
    let fc = jf(jget(prof, "site"), "soil_fc_vol").unwrap_or(0.42);
    let w_soil = inp_f(inp, "soil_moisture_vol_day").unwrap_or(fc);
    let rh_max = inp_f(inp, "rh_max");
    let phi_rain = rh_max.unwrap_or(0.0) / 100.0;
    let c_infil = jf(r, "c_infil").unwrap_or(0.0);
    let i_soil = jf(r, "I_soil").unwrap_or(0.0);
    let c_waterlog = jf(r, "c_waterlog").unwrap_or(0.0);
    let c_nutri = jf(r, "c_nutri").unwrap_or(0.0);
    let n_soil = jf(r, "N_soil").unwrap_or(0.0);
    let c_disease = jf(r, "c_disease").unwrap_or(0.0);
    let theta_rain = jf(r, "theta_rain").unwrap_or(0.9);
    let p_pathogen = jf(r, "P_pathogen").unwrap_or(0.0);
    let t_infil = c_infil * p_h * i_soil;
    let t_waterlog = -c_waterlog * (w_soil - fc).max(0.0);
    let t_nutri = c_nutri * p_h * n_soil;
    let disease_on = if phi_rain > theta_rain { 1.0 } else { 0.0 };
    let t_disease = -c_disease * disease_on * p_pathogen;
    let rain = json!({
        "value": t_infil + t_waterlog + t_nutri + t_disease,
        "inputs": {
            "P(t)(mm/h)": p_h,
            "P_day(mm)": precip_sum.unwrap_or(0.0),
            "W_soil(m³/m³)": w_soil,
            "W_fc(m³/m³)": fc,
            "RH_max(%)": fopt(rh_max),
            "θ_rain": theta_rain,
        },
        "terms": [
            {"name": "水分补给 c_infil·P·I_soil", "value": t_infil},
            {"name": "涝渍胁迫 −c_waterlog·max(W_soil−W_fc,0)", "value": t_waterlog},
            {"name": "养分溶解 c_nutri·P·N_soil", "value": t_nutri},
            {"name": "湿度诱发病害 −c_disease·H(Φ_rain−θ_rain)·P_pathogen", "value": t_disease},
        ],
    });

    // ---------------- 雷象 §3.3.3 ----------------
    let th = jget(cfg, "thunder");
    let crit = jget(jget(th, "stage_crit"), &stage);
    let t_max = inp_f(inp, "t_max");
    let t_min = inp_f(inp, "t_min");
    let t_heat_crit = jf(crit, "t_heat").unwrap_or(35.0);
    let t_low_crit = jf(crit, "t_low").unwrap_or(0.0);
    let c_heat = jf(th, "c_heat").unwrap_or(0.0);
    let c_cold = jf(th, "c_cold").unwrap_or(0.0);
    let c_nfix = jf(th, "c_Nfix").unwrap_or(0.0);
    let l_lightning = jf(th, "L_lightning").unwrap_or(0.0);
    let delta_nox = jf(th, "delta_NOx").unwrap_or(0.0);
    let t_air_hot = t_max.unwrap_or(0.0);
    let t_air_cold = t_min.unwrap_or(0.0);
    let t_heat = -c_heat * (t_air_hot - t_heat_crit).max(0.0);
    let t_cold = -c_cold * (t_low_crit - t_air_cold).max(0.0);
    let t_nfix = c_nfix * l_lightning * delta_nox;
    let thunder = json!({
        "value": t_heat + t_cold + t_nfix,
        "inputs": {
            "T_max(℃)": fopt(t_max),
            "T_min(℃)": fopt(t_min),
            "T_crit(℃)": t_heat_crit,
            "T_crit,low(℃)": t_low_crit,
            "L_lightning": l_lightning,
        },
        "terms": [
            {"name": "热害 −c_heat·H(T−T_crit)·(T−T_crit)", "value": t_heat},
            {"name": "冷害 −c_cold·H(T_crit,low−T)·(T_crit,low−T)", "value": t_cold},
            {"name": "雷暴固氮 c_Nfix·L_lightning·δ_NOx（无闪电数据，按 0）", "value": t_nfix},
        ],
    });

    // ---------------- 电象 §3.3.4 ----------------
    let e = jget(cfg, "electric");
    let k_lai = jf(e, "k_lai").unwrap_or(0.55);
    let f_lai = 1.0 - (-k_lai * lai).exp();
    let par_peak = match inp_f(inp, "par_peak_umol") {
        Some(v) => v,
        None => inp_f(inp, "par_umol").unwrap_or(0.0),
    };
    let c_photo = jf(e, "c_photo").unwrap_or(0.0);
    let c_gdd = jf(e, "c_GDD").unwrap_or(0.0);
    let t_base = jf(e, "t_base").unwrap_or(0.0);
    let uv_threshold = jf(e, "uv_threshold").unwrap_or(8.0);
    let c_uv = jf(e, "c_UV").unwrap_or(0.0);
    let c_dif = jf(e, "c_DIF").unwrap_or(0.0);
    let t_photo = c_photo * (par_peak / 1000.0) * f_lai;
    let t_gdd = c_gdd * (t_mean.unwrap_or(0.0) - t_base).max(0.0);
    let uv = inp_f(inp, "uv_max");
    let uv_excess = match uv {
        Some(v) => (v - uv_threshold).max(0.0),
        None => 0.0,
    };
    let t_uv = -c_uv * uv_excess;
    let t_dif = c_dif * (t_max.unwrap_or(0.0) - t_min.unwrap_or(0.0));
    let electric = json!({
        "value": t_photo + t_gdd + t_uv + t_dif,
        "inputs": {
            "PAR_peak(μmol/m²/s)": par_peak,
            "f_LAI": f_lai,
            "LAI": lai,
            "T_mean(℃)": fopt(t_mean),
            "T_base(℃)": t_base,
            "UV_max": fopt(uv),
            "T_day−T_night(℃)": t_max.unwrap_or(0.0) - t_min.unwrap_or(0.0),
        },
        "terms": [
            {"name": "光合驱动 c_photo·PAR·f_LAI", "value": t_photo},
            {"name": "积温累积 c_GDD·max(T_mean−T_base,0)", "value": t_gdd},
            {"name": "紫外损伤 −c_UV·UV_excess", "value": t_uv},
            {"name": "温差品质 c_DIF·(T_day−T_night)", "value": t_dif},
        ],
    });

    let mut out = Map::new();
    out.insert("wind".into(), wind);
    out.insert("rain".into(), rain);
    out.insert("thunder".into(), thunder);
    out.insert("electric".into(), electric);
    Value::Object(out)
}

// ---------------------------------------------------------------------------
// 气候分位（P75 / P90 / P97）
// ---------------------------------------------------------------------------

pub fn quantile(sorted_vals: &[f64], p: f64) -> f64 {
    if sorted_vals.is_empty() {
        return f64::NAN;
    }
    if sorted_vals.len() == 1 {
        return sorted_vals[0];
    }
    let pos = (sorted_vals.len() - 1) as f64 * p / 100.0;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        return sorted_vals[lo];
    }
    sorted_vals[lo] + (sorted_vals[hi] - sorted_vals[lo]) * (pos - lo as f64)
}

/// 用于分位排序的“应激强度”：雷象取 −D，其余取驱动值本身。
pub fn stress_metric(xiang: &str, driver_value: f64) -> f64 {
    if xiang == "thunder" {
        -driver_value
    } else {
        driver_value
    }
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn day_hour_indices(hourly: &Value) -> (Vec<String>, BTreeMap<String, Vec<usize>>) {
    let times = jarr(hourly, "time");
    let mut by_date: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut date_list: Vec<String> = Vec::new();
    for (i, t) in times.iter().enumerate() {
        if let Some(s) = t.as_str() {
            if s.len() >= 10 {
                let d = s[..10].to_string();
                if !by_date.contains_key(&d) {
                    date_list.push(d.clone());
                }
                by_date.entry(d).or_default().push(i);
            }
        }
    }
    (date_list, by_date)
}

/// 把逐年的气候窗口原始数据（daily+hourly）折算成四象驱动样本分布。
pub fn compute_climatology(clim_raw: &[Value], prof: &Value, stage_code: &str, lai: f64) -> Value {
    let mut samples: BTreeMap<&'static str, Vec<f64>> = BTreeMap::new();
    for x in XIANG {
        samples.insert(x, Vec::new());
    }
    let fc = jf(jget(prof, "site"), "soil_fc_vol").unwrap_or(0.42);

    for year_raw in clim_raw {
        let daily = jget(year_raw, "daily");
        let hourly = jget(year_raw, "hourly");
        let (_, by_date) = day_hour_indices(hourly);
        let d_times = jarr(daily, "time");
        for (di, dv) in d_times.iter().enumerate() {
            let date_str = match dv.as_str() {
                Some(s) => s,
                None => continue,
            };
            let idxs = match by_date.get(date_str) {
                Some(v) if !v.is_empty() => v,
                _ => continue,
            };
            let col = |var: &str| -> Vec<f64> {
                let mut out = Vec::new();
                if let Some(c) = hourly.get(var).and_then(|x| x.as_array()) {
                    for &i in idxs {
                        if let Some(v) = c.get(i).and_then(num) {
                            out.push(v);
                        }
                    }
                }
                out
            };
            let rh = col("relative_humidity_2m");
            let sm = col("soil_moisture_0_to_7cm");
            let sw = col("shortwave_radiation");
            let uv = col("uv_index");
            if rh.is_empty() || sw.is_empty() {
                continue;
            }
            let rh_mean = py_sum(rh.iter().copied()) / rh.len() as f64;
            let rh_max = rh.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let sw_peak = sw.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let sm_mean = if sm.is_empty() {
                fc
            } else {
                py_sum(sm.iter().copied()) / sm.len() as f64
            };
            let uv_max = if uv.is_empty() {
                None
            } else {
                Some(uv.iter().cloned().fold(f64::NEG_INFINITY, f64::max))
            };

            let get_d = |var: &str| -> Option<f64> {
                daily.get(var).and_then(|c| c.get(di)).and_then(num)
            };
            let t_max = get_d("temperature_2m_max");
            let t_min = get_d("temperature_2m_min");
            let t_mean = get_d("temperature_2m_mean");
            let precip_sum = get_d("precipitation_sum");
            let wind_max = get_d("wind_speed_10m_max");
            if t_max.is_none() || t_min.is_none() || t_mean.is_none() || precip_sum.is_none() || wind_max.is_none() {
                continue;
            }
            let inp = json!({
                "t_max": t_max,
                "t_min": t_min,
                "t_mean": t_mean,
                "rh_mean": rh_mean,
                "rh_max": rh_max,
                "precip_sum": precip_sum,
                "wind_max": wind_max,
                "soil_moisture_vol_day": sm_mean,
                "par_peak_umol": sw_peak * 0.45 * 4.57,
                "uv_max": fopt(uv_max),
                "stage_code": stage_code,
                "lai": lai,
            });
            let d = compute_drivers(&inp, prof);
            for x in XIANG {
                let val = d.get(x).and_then(|v| jf(v, "value")).unwrap_or(0.0);
                samples.get_mut(x).unwrap().push(stress_metric(x, val));
            }
        }
    }

    let mut s_map = Map::new();
    for x in XIANG {
        s_map.insert(x.into(), json!(samples[x]));
    }
    let n_days = samples["wind"].len();
    json!({"samples": Value::Object(s_map), "n_days": n_days})
}

/// 计算分位表：输入 samples（象 → 样本数组），返回 象 → {p50,p75,p90,p97,n}。
pub fn quantiles_of(samples: &BTreeMap<String, Vec<f64>>, cfg: &Value) -> Value {
    let p75 = jf(cfg, "p75").unwrap_or(75.0);
    let p90 = jf(cfg, "p90").unwrap_or(90.0);
    let p97 = jf(cfg, "p97").unwrap_or(97.0);
    let mut out = Map::new();
    for (x, vals) in samples {
        let mut s = vals.clone();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let q = |p: f64| -> Value {
            let v = quantile(&s, p);
            if v.is_finite() {
                json!(v)
            } else {
                Value::Null
            }
        };
        out.insert(
            x.clone(),
            json!({
                "p50": q(50.0),
                "p75": q(p75),
                "p90": q(p90),
                "p97": q(p97),
                "n": s.len(),
            }),
        );
    }
    Value::Object(out)
}

/// value 在样本中的分位（0–100，小于 value 的样本占比，等价 bisect_left）。
pub fn percentile_rank(sorted_samples: &[f64], value: f64) -> f64 {
    if sorted_samples.is_empty() {
        return 0.0;
    }
    let idx = sorted_samples.partition_point(|&x| x < value);
    100.0 * idx as f64 / sorted_samples.len() as f64
}

/// 气阳 §I.4.1：<P75→0；P75–P90→1；P90–P97→2；>P97→3。
pub fn alert_from_quantile(pct: f64, cfg: &Value) -> i64 {
    let p75 = jf(cfg, "p75").unwrap_or(75.0);
    let p90 = jf(cfg, "p90").unwrap_or(90.0);
    let p97 = jf(cfg, "p97").unwrap_or(97.0);
    if pct < p75 {
        0
    } else if pct < p90 {
        1
    } else if pct < p97 {
        2
    } else {
        3
    }
}

/// 源文阈值（气阳 §I.4.2 S1）：超胁迫→2，超致死→3。返回 (等级, 原因)。
pub fn threshold_alert(xiang: &str, inp: &Value, prof: &Value) -> (i64, String) {
    let stage = js(inp, "stage_code");
    let th = jget(jget(prof, "thresholds_by_stage"), stage);
    let mut level = 0i64;
    let mut reason = String::new();
    match xiang {
        "wind" => {
            let arr = jarr(th, "wind");
            let stress = arr.first().and_then(|x| x.as_f64()).unwrap_or(f64::INFINITY);
            let lethal = arr.get(1).and_then(|x| x.as_f64()).unwrap_or(f64::INFINITY);
            let u = inp_f(inp, "wind_max").unwrap_or(0.0);
            if u >= lethal {
                level = 3;
                reason = format!("风速 {u:.1} m/s ≥ 致死阈值 {lethal} m/s");
            } else if u >= stress {
                level = 2;
                reason = format!("风速 {u:.1} m/s ≥ 胁迫阈值 {stress} m/s");
            }
        }
        "rain" => {
            let arr = jarr(th, "precip_day");
            let stress = arr.first().and_then(|x| x.as_f64()).unwrap_or(f64::INFINITY);
            let lethal = arr.get(1).and_then(|x| x.as_f64()).unwrap_or(f64::INFINITY);
            let p = inp_f(inp, "precip_sum").unwrap_or(0.0);
            if p >= lethal {
                level = 3;
                reason = format!("日降水 {p:.1} mm ≥ 致死阈值 {lethal} mm");
            } else if p >= stress {
                level = 2;
                reason = format!("日降水 {p:.1} mm ≥ 胁迫阈值 {stress} mm");
            }
        }
        "thunder" => {
            let lo = jarr(th, "t_low");
            let hi = jarr(th, "t_high");
            let lo_s = lo.first().and_then(|x| x.as_f64()).unwrap_or(f64::NEG_INFINITY);
            let lo_l = lo.get(1).and_then(|x| x.as_f64()).unwrap_or(f64::NEG_INFINITY);
            let hi_s = hi.first().and_then(|x| x.as_f64()).unwrap_or(f64::INFINITY);
            let hi_l = hi.get(1).and_then(|x| x.as_f64()).unwrap_or(f64::INFINITY);
            let tmin = inp_f(inp, "t_min");
            let tmean = inp_f(inp, "t_mean");
            if let Some(t) = tmin {
                if t <= lo_l {
                    level = 3;
                    reason = format!("最低气温 {t:.1}℃ ≤ 致死低温 {lo_l}℃");
                } else if t <= lo_s {
                    level = 2;
                    reason = format!("最低气温 {t:.1}℃ ≤ 胁迫低温 {lo_s}℃");
                }
            }
            if let Some(t) = tmean {
                if t >= hi_l {
                    if level < 3 {
                        level = 3;
                        reason = format!("日均温 {t:.1}℃ ≥ 致死高温 {hi_l}℃");
                    }
                } else if t >= hi_s {
                    if level < 2 {
                        level = 2;
                        reason = format!("日均温 {t:.1}℃ ≥ 胁迫高温 {hi_s}℃");
                    }
                }
            }
        }
        _ => {}
    }
    (level, reason)
}

/// §3.4 复合触发（小麦版适配）。
pub fn compound_today(pct: &BTreeMap<String, f64>, inp: &Value, prof: &Value) -> Vec<Value> {
    let cfg = jget(prof, "compound");
    let stage = js(inp, "stage_code");
    let th = jget(jget(prof, "thresholds_by_stage"), stage);
    let mut found: Vec<Value> = Vec::new();
    let p = |k: &str| -> f64 { pct.get(k).copied().unwrap_or(0.0) };

    if let Some(c) = cfg.get("dry_hot_wind") {
        let ep = jf(c, "electric_pct").unwrap_or(101.0);
        let rp = jf(c, "rain_pct").unwrap_or(-1.0);
        let tm = jf(c, "t_max").unwrap_or(f64::INFINITY);
        if p("electric") >= ep && p("rain") <= rp && inp_f(inp, "t_max").unwrap_or(0.0) >= tm {
            found.push(json!({"id": "dry_hot_wind", "name": js(c, "name")}));
        }
    }
    if let Some(c) = cfg.get("storm_convection") {
        let rp = jf(c, "rain_pct").unwrap_or(101.0);
        let tp = jf(c, "thunder_pct").unwrap_or(101.0);
        if p("rain") >= rp && p("thunder") >= tp {
            found.push(json!({"id": "storm_convection", "name": js(c, "name")}));
        }
    }
    if let Some(c) = cfg.get("cold_wave_wind") {
        let wp = jf(c, "wind_pct").unwrap_or(101.0);
        let t_low_stress = jarr(th, "t_low").first().and_then(|x| x.as_f64()).unwrap_or(f64::NEG_INFINITY);
        if p("wind") >= wp {
            if let Some(tmin) = inp_f(inp, "t_min") {
                if tmin <= t_low_stress {
                    found.push(json!({"id": "cold_wave_wind", "name": js(c, "name")}));
                }
            }
        }
    }
    if let Some(c) = cfg.get("severe_convection_heat") {
        let tp = jf(c, "thunder_pct").unwrap_or(101.0);
        let ep = jf(c, "electric_pct").unwrap_or(101.0);
        if p("thunder") >= tp && p("electric") >= ep {
            found.push(json!({"id": "severe_convection_heat", "name": js(c, "name")}));
        }
    }
    found
}

/// 完整驱动层评估：四象驱动值 + 分位 + 分位判级 + 阈值判级 + 复合触发（含持续 2 周期）。
pub fn evaluate_drivers(
    snap: &Value,
    prof: &Value,
    clim_sorted: Option<&BTreeMap<String, Vec<f64>>>,
    prev_compound_ids: Option<&BTreeSet<String>>,
    n_pos: Option<&BTreeMap<String, usize>>,
    min_pos_samples: usize,
) -> Value {
    let dcfg = jget(prof, "drivers");
    let qcfg = jget(dcfg, "quantile_alert");
    let drivers = compute_drivers(snap, prof);

    let mut per = Map::new();
    let mut pct_map: BTreeMap<String, f64> = BTreeMap::new();
    for x in XIANG {
        let info = jget(&drivers, x);
        let val = jf(info, "value").unwrap_or(0.0);
        let metric = stress_metric(x, val);
        let mut pct = 0.0f64;
        let mut quantile_enabled = false;
        if let Some(cs) = clim_sorted {
            if let Some(arr) = cs.get(x) {
                if !arr.is_empty() {
                    let np_ = n_pos
                        .and_then(|m| m.get(x).copied())
                        .unwrap_or(arr.len());
                    if metric > 0.0 && np_ >= min_pos_samples {
                        pct = percentile_rank(arr, metric);
                        quantile_enabled = true;
                    }
                }
            }
        }
        pct_map.insert(x.to_string(), pct);
        let aq = if quantile_enabled {
            alert_from_quantile(pct, qcfg)
        } else {
            0
        };
        let (at, reason) = threshold_alert(x, snap, prof);
        per.insert(
            x.to_string(),
            json!({
                "value": val,
                "metric": metric,
                "pct": pct,
                "quantile_enabled": quantile_enabled,
                "alert_quantile": aq,
                "alert_threshold": at,
                "alert": aq.max(at),
                "reason": reason,
                "terms": info.get("terms").cloned().unwrap_or(json!([])),
                "inputs": info.get("inputs").cloned().unwrap_or(json!({})),
            }),
        );
    }

    let mut base = 0i64;
    for x in XIANG {
        let a = per.get(x).and_then(|p| p.get("alert")).and_then(|v| v.as_i64()).unwrap_or(0);
        base = base.max(a);
    }
    let combo = compound_today(&pct_map, snap, prof);
    let mut combo_ids: BTreeSet<String> = BTreeSet::new();
    for c in &combo {
        if let Some(id) = c.get("id").and_then(|v| v.as_str()) {
            combo_ids.insert(id.to_string());
        }
    }
    let sustained: Vec<String> = match prev_compound_ids {
        Some(prev) => combo_ids.intersection(prev).cloned().collect(),
        None => Vec::new(),
    };
    let bonus = if !sustained.is_empty() {
        jf(dcfg, "compound_bonus").unwrap_or(1.0) as i64
    } else {
        0
    };
    let cap = jf(dcfg, "alert_cap").unwrap_or(3.0) as i64;
    let alert_d = (base + bonus).min(cap);

    // 主导象：有预警者优先（等级→分位）；全为 0 级时看绝对驱动强度
    let mut dominant = "wind";
    let mut best: (i64, f64, f64) = (-1, -1.0, -1.0);
    for x in XIANG {
        let p = per.get(x).unwrap_or(&Value::Null);
        let alert = p.get("alert").and_then(|v| v.as_i64()).unwrap_or(0);
        let pct = jf(p, "pct").unwrap_or(0.0);
        let metric_abs = jf(p, "metric").unwrap_or(0.0).abs();
        let key = if alert > 0 {
            (alert, pct, metric_abs)
        } else {
            (0, 0.0, metric_abs)
        };
        let better = if key.0 != best.0 {
            key.0 > best.0
        } else if key.1 != best.1 {
            key.1 > best.1
        } else {
            key.2 > best.2
        };
        if better {
            best = key;
            dominant = x;
        }
    }

    let climatology_n = clim_sorted
        .and_then(|cs| cs.get("wind"))
        .map(|v| v.len())
        .unwrap_or(0);

    let combo_ids_sorted: Vec<String> = combo_ids.into_iter().collect();
    json!({
        "xiang": Value::Object(per),
        "dominant": dominant,
        "dominant_cn": xiang_cn(dominant),
        "alert_base": base,
        "compound_today": combo,
        "compound_ids_today": combo_ids_sorted,
        "compound_sustained": sustained,
        "compound_bonus": bonus,
        // 2026-12-17 改名：四象驱动等级 = Alert_QiYang（原 alert_d；与光相 D_dev 分档 Alert_D 撞名）。保留旧键 alert_d 一版作 alias。
        "alert_qi_yang": alert_d,
        "alert_d": alert_d,
        "climatology_n": climatology_n,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantile_interpolation() {
        let s = vec![10.0, 20.0, 30.0, 40.0];
        assert!((quantile(&s, 50.0) - 25.0).abs() < 1e-12);
        assert!((quantile(&s, 75.0) - 32.5).abs() < 1e-12);
        assert_eq!(quantile(&s[..1], 90.0), 10.0);
    }

    #[test]
    fn percentile_and_alert() {
        let s = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert!((percentile_rank(&s, 7.0) - 60.0).abs() < 1e-12);
        assert!((percentile_rank(&s, 100.0) - 100.0).abs() < 1e-12);
        let cfg = json!({"p75": 75.0, "p90": 90.0, "p97": 97.0});
        assert_eq!(alert_from_quantile(74.9, &cfg), 0);
        assert_eq!(alert_from_quantile(75.0, &cfg), 1);
        assert_eq!(alert_from_quantile(90.0, &cfg), 2);
        assert_eq!(alert_from_quantile(97.0, &cfg), 3);
    }
}
