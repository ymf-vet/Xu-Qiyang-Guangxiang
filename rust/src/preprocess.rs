//! ② 预处理：缺测率校验（S0 降级）、时间对齐、单位统一、快照构建（对应 Python `engine/preprocess.py`）。

use serde_json::{json, Value};

use crate::profile::stage_for_gdd;
use crate::util::{add_days, date_to_days, day_of_year, fopt, jarr, jf, jget, js, parse_date, py_sum};

pub const CORE_VARS: [&str; 6] = [
    "temperature_2m",
    "relative_humidity_2m",
    "precipitation",
    "wind_speed_10m",
    "shortwave_radiation",
    "soil_moisture_0_to_7cm",
];
pub const MISSING_RATE_LIMIT: f64 = 0.20;
pub const CO2_AMBIENT_PPM: f64 = 420.0;
pub const SHORTWAVE_TO_PAR: f64 = 0.45 * 4.57;

pub fn sat_vapor_pressure_kpa(t_c: f64) -> f64 {
    0.6108 * (17.27 * t_c / (t_c + 237.3)).exp()
}

pub fn vpd_kpa(t_c: f64, rh_pct: f64) -> f64 {
    let es = sat_vapor_pressure_kpa(t_c);
    (es - es * rh_pct / 100.0).max(0.0)
}

pub fn par_umol_from_shortwave(sw_wm2: f64) -> f64 {
    sw_wm2.max(0.0) * SHORTWAVE_TO_PAR
}

/// 天文日长（含大气折射修正的常用近似），输入日期 YYYY-MM-DD。
pub fn day_length_hours(lat_deg: f64, date_str: &str) -> Result<f64, String> {
    let doy = day_of_year(date_str)? as f64;
    let decl = (23.44_f64).to_radians() * (2.0 * std::f64::consts::PI * (284.0 + doy) / 365.0).sin();
    let phi = lat_deg.to_radians();
    let x = (-phi.tan() * decl.tan()).clamp(-1.0, 1.0);
    let omega0 = x.acos();
    Ok(24.0 * omega0 / std::f64::consts::PI)
}

pub fn soil_moisture_pct(vol: f64, fc_vol: f64) -> f64 {
    vol.max(0.0) / fc_vol * 100.0
}

/// 土壤水分水平衡模型（FAO-56 日尺度 ET0 + 单层根区水量平衡）；对应 Python `engine/preprocess.py::soil_balance`。
/// 返回：评估日土壤体积含水率 vol（m³/m³）+ 追踪摘要（逐日 W/Dr/ETc/Ks 末值 + 补给天数）。
pub fn soil_balance(
    daily: &Value,
    prof: &Value,
    assess_date: &str,
) -> Result<(Option<f64>, Value), String> {
    let site = jget(prof, "site");
    let fc = jf(site, "soil_fc_vol").unwrap_or(0.42);
    let cfg = prof.get("soil_balance").cloned().unwrap_or(Value::Null);
    let et0c = cfg.get("et0").cloned().unwrap_or(Value::Null);
    let wc = cfg.get("water").cloned().unwrap_or(Value::Null);
    let rh_pct = jf(&et0c, "rh_mean_pct").unwrap_or(60.0);
    let u2 = jf(&et0c, "u2_ms").unwrap_or(2.0);
    let albedo = jf(&et0c, "albedo").unwrap_or(0.23);
    let gsc = jf(&et0c, "g_sc").unwrap_or(0.066);
    let rnl_a = jf(&et0c, "rnl_a").unwrap_or(0.34);
    let rnl_b = jf(&et0c, "rnl_b").unwrap_or(0.14);
    let init_pct = jf(&wc, "init_pct").unwrap_or(70.0);
    let wp_frac = jf(&wc, "wp_frac").unwrap_or(0.30);
    let rd_mm = jf(&wc, "root_depth_mm").unwrap_or(150.0);
    let kc = jf(&wc, "kc").unwrap_or(0.7);
    let p_eff = jf(&wc, "p_eff").unwrap_or(0.8);
    let p_wet_eff = jf(&wc, "p_wet_eff").unwrap_or(1.0);

    // 天文辐射 Ra（FAO-56 式 21/23/24/25）：按纬度与日序逐日计算（MJ/m²/d）
    let lat_rad = jf(site, "lat").unwrap_or(34.75).to_radians();
    let ra_for = |date: &str| -> f64 {
        let doy = day_of_year(date).unwrap_or(180) as f64;
        let dr = 1.0 + 0.033 * (2.0 * std::f64::consts::PI * doy / 365.0).cos();
        let decl = 0.409 * (2.0 * std::f64::consts::PI * doy / 365.0 - 1.39).sin();
        let ws = (-lat_rad.tan() * decl.tan()).clamp(-1.0, 1.0).acos();
        (24.0 * 60.0 / std::f64::consts::PI) * 0.0820 * dr * (ws * lat_rad.sin() * decl.sin() + lat_rad.cos() * decl.cos() * ws.sin())
    };
    let time_to_days = |s: &str| -> Option<i64> { date_to_days(s).ok() };
    let a_days = time_to_days(assess_date).ok_or_else(|| format!("评估日非法：{assess_date}"))?;
    let times = jarr(daily, "time");
    let tmax = daily.get("temperature_2m_max");
    let tmin = daily.get("temperature_2m_min");
    let psum = daily.get("precipitation_sum");
    let rs = daily.get("shortwave_radiation_sum");
    let idx = times.iter().position(|t| t.as_str() == Some(assess_date));
    let Some(idx) = idx else {
        return Ok((None, json!({"status": "no_daily_row", "date": assess_date})));
    };
    let tmax_ok = tmax.and_then(|c| c.get(idx)).and_then(|x| x.as_f64()).is_some();
    let tmin_ok = tmin.and_then(|c| c.get(idx)).and_then(|x| x.as_f64()).is_some();
    if !(tmax_ok && tmin_ok) {
        return Ok((None, json!({"status": "missing_tmax_and_tmin", "date": assess_date})));
    }
    let rs_i = rs.and_then(|c| c.get(idx)).and_then(|x| x.as_f64()).unwrap_or(0.0);
    if rs_i <= 0.0 {
        return Ok((None, json!({"status": "missing_radiation", "date": assess_date})));
    }

    // 根区有效持水：TAW = 1000·(θ_fc − θ_wp)·Zr，θ_wp = θ_fc·wp_frac
    let wp = fc * wp_frac;
    let taw = (fc - wp) * rd_mm; // mm
    let mut dr = (fc - init_pct / 100.0 * fc) * rd_mm;
    // 模拟从播种日起算（2026-12-18 修复，对应 Python `preprocess.soil_balance`）：
    // 共用一个 data/raw 时，早于播种日的日值不得计入，否则缓存覆盖范围变化会改 snapshot 哈希。
    let sow_days = time_to_days(&sowing_date_for(prof, assess_date)?).unwrap_or(i64::MIN);

    let mut first_valid: Option<usize> = None;
    let mut last_valid: Option<usize> = None;
    for i in 0..=idx {
        let ds = match times.get(i).and_then(|x| x.as_str()) {
            Some(s) => s,
            None => continue,
        };
        let d_days = match time_to_days(ds) {
            Some(d) => d,
            None => continue,
        };
        if d_days < sow_days || d_days > a_days {
            continue;
        }
        let tx = tmax.and_then(|c| c.get(i)).and_then(|x| x.as_f64());
        let tn = tmin.and_then(|c| c.get(i)).and_then(|x| x.as_f64());
        let (Some(tx), Some(tn)) = (tx, tn) else { continue };
        let rsv = rs.and_then(|c| c.get(i)).and_then(|x| x.as_f64()).unwrap_or(0.0);
        if rsv <= 0.0 {
            continue;
        }
        if first_valid.is_none() {
            first_valid = Some(i);
        }
        last_valid = Some(i);
        // FAO-56 Penman-Monteith（日尺度）
        let tm = (tx + tn) / 2.0;
        let es_tx = 0.6108 * (17.27 * tx / (tx + 237.3)).exp();
        let es_tn = 0.6108 * (17.27 * tn / (tn + 237.3)).exp();
        let es = (es_tx + es_tn) / 2.0;
        let ea = es * rh_pct / 100.0;
        let es_tm = 0.6108 * (17.27 * tm / (tm + 237.3)).exp();
        let slope = 4098.0 * es_tm / (tm + 237.3).powi(2);
        let rns = (1.0 - albedo) * rsv;
        let rso_d = (0.75 + 2e-5 * 60.0) * ra_for(ds);
        let rnl = 4.903e-9 * (((tx + 273.16).powi(4) + (tn + 273.16).powi(4)) / 2.0) * (rnl_a - rnl_b * ea.sqrt()) * (1.35 * rsv / rso_d - 0.35);
        let rn = rns - rnl.max(0.0);
        let et0 = ((0.408 * slope * rn + gsc * 900.0 / (tm + 273.3) * u2 * (es - ea)) / (slope + gsc * (1.0 + 0.34 * u2))).max(0.0);
        // 降水有效入渗：日雨 ≤ 10mm 按 p_eff 折减，> 10mm 全额入渗（v0 简化）
        let p_day = psum.and_then(|c| c.get(i)).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let pe = if p_day > 10.0 { p_wet_eff * p_day } else { p_eff * p_day };
        let ks = if taw > 0.0 { ((taw - dr) / taw).clamp(0.0, 1.0) } else { 0.0 };
        let etc = et0 * kc * ks;
        dr = (dr + etc - pe).clamp(0.0, taw);
    }
    if first_valid.is_none() {
        return Ok((None, json!({"status": "no_valid_day", "date": assess_date})));
    }
    let remain = (taw - dr).max(0.0);
    // dr 是根区亏缺（mm）：含水率 vol = (θ_fc − Dr/Zr)（m³/m³），水位 = vol·Zr（mm）≡ remain
    let vol = (fc - dr / rd_mm).max(0.0); // m³/m³
    let summary = json!({
        "status": "ok",
        "date": assess_date,
        "method": cfg.get("method").and_then(|v| v.as_str()).unwrap_or("fao56_single_layer"),
        "model": "fao56_single_layer",
        "taw_mm": taw,
        "dr_mm": dr,
        "water_mm": remain,
        "vol": vol,
        "pct_fc": soil_moisture_pct(vol, fc),
        "days_simulated": last_valid.unwrap_or(0) - first_valid.unwrap_or(0) + 1,
        "first_day": first_valid.and_then(|i| times.get(i)).and_then(|x| x.as_str()).unwrap_or(""),
        "last_day": last_valid.and_then(|i| times.get(i)).and_then(|x| x.as_str()).unwrap_or(""),
        "params": {
            "init_pct": init_pct, "wp_frac": wp_frac, "root_depth_mm": rd_mm, "kc": kc,
            "p_eff": p_eff, "p_wet_eff": p_wet_eff, "rh_mean_pct": rh_pct, "u2_ms": u2,
        },
    });
    Ok((Some(vol), summary))
}

/// 播种规则：取 assess_date 之前（含）最近的 sowing_md（默认 10-12）。
pub fn sowing_date_for(prof: &Value, assess_date: &str) -> Result<String, String> {
    let (ay, _, _) = parse_date(assess_date)?;
    let md = js(prof, "sowing_md");
    let md = if md.is_empty() { "10-12" } else { md };
    let parts: Vec<&str> = md.split('-').collect();
    let mm: u32 = parts[0].parse().map_err(|_| "sowing_md 非法".to_string())?;
    let dd: u32 = parts[1].parse().map_err(|_| "sowing_md 非法".to_string())?;
    let mut cand = format!("{ay:04}-{mm:02}-{dd:02}");
    if cand.as_str() > assess_date {
        cand = format!("{:04}-{mm:02}-{dd:02}", ay - 1);
    }
    Ok(cand)
}

pub fn compute_gdd_and_vern(daily: &Value, prof: &Value, assess_date: &str) -> Result<(f64, f64, String, i64), String> {
    let sow = sowing_date_for(prof, assess_date)?;
    let gcfg = jget(prof, "gdd");
    let base = jf(gcfg, "base").unwrap_or(0.0);
    let vlo = jf(gcfg, "vern_lo").unwrap_or(0.0);
    let vhi = jf(gcfg, "vern_hi").unwrap_or(10.0);
    let cap = jf(gcfg, "tmax_cap").unwrap_or(31.0);
    let times = jarr(daily, "time");
    let tmean = jarr(daily, "temperature_2m_mean");
    let sow_days = date_to_days(&sow)?;
    let assess_days = date_to_days(assess_date)?;
    let mut gdd = 0.0;
    let mut vern = 0.0;
    let mut days = 0i64;
    for (i, t) in times.iter().enumerate() {
        let ds = match t.as_str() {
            Some(s) => s,
            None => continue,
        };
        let d_days = date_to_days(ds)?;
        if d_days < sow_days || d_days > assess_days {
            continue;
        }
        let tm = match tmean.get(i).and_then(|x| x.as_f64()) {
            Some(v) => v,
            None => continue,
        };
        // 2026-12-17 参数标定（§7-3）：GDD 上限截断——日均温超过 tmax_cap（缺省 31℃，可被作物包 gdd.tmax_cap 覆盖）时按 cap 计，
        // 避免高温日仍线性累加（原文 §9/S1 口径：31℃ 以上不增加有效积温；S0 初值）。
        gdd += (tm.min(cap) - base).max(0.0);
        if tm >= vlo && tm <= vhi {
            vern += tm;
        }
        days += 1;
    }
    Ok((gdd, vern, sow, days))
}

pub fn build_snapshot(
    daily: &Value,
    hourly: &Value,
    prof: &Value,
    date_str: &str,
    hour: u32,
    fetched_at: &str,
    source: &str,
) -> Result<Value, String> {
    build_snapshot_rt(daily, hourly, prof, date_str, hour, fetched_at, source, None)
}

/// 带实时观测溯源块的快照（2026-12-18）：realtime=Some(块) 时才写 snapshot["realtime"]，
/// 未传时输出与旧口径逐位一致（golden 四哈希不变）。对应 Python `preprocess.build_snapshot(..., realtime=)`。
pub fn build_snapshot_rt(
    daily: &Value,
    hourly: &Value,
    prof: &Value,
    date_str: &str,
    hour: u32,
    fetched_at: &str,
    source: &str,
    realtime: Option<Value>,
) -> Result<Value, String> {
    let site = jget(prof, "site");
    let times = jarr(hourly, "time");
    let target = format!("{date_str}T{hour:02}:00");
    let h_idx = times.iter().position(|t| t.as_str() == Some(target.as_str()));

    let hval = |var: &str| -> Option<f64> {
        let idx = h_idx?;
        let col = hourly.get(var);
        col.and_then(|c| c.get(idx)).and_then(|x| x.as_f64())
    };

    // 评估日 24 小时缺失统计（核心变量）
    let day_rows: Vec<usize> = times
        .iter()
        .enumerate()
        .filter(|(_, t)| t.as_str().map(|s| s.starts_with(&format!("{date_str}T"))).unwrap_or(false))
        .map(|(i, _)| i)
        .collect();
    let expected = 24 * CORE_VARS.len();
    let mut missing = 0usize;
    for var in CORE_VARS {
        let col = hourly.get(var).and_then(|x| x.as_array());
        for &i in &day_rows {
            let ok = col.and_then(|c| c.get(i)).map(|x| x.as_f64().is_some()).unwrap_or(false);
            if !ok {
                missing += 1;
            }
        }
    }
    missing += (24usize.saturating_sub(day_rows.len())) * CORE_VARS.len();
    let missing_rate = if expected > 0 { missing as f64 / expected as f64 } else { 1.0 };
    let degraded_s0 = missing_rate > MISSING_RATE_LIMIT;

    // 日值
    let d_times = jarr(daily, "time");
    let d_idx = d_times
        .iter()
        .position(|t| t.as_str() == Some(date_str))
        .ok_or_else(|| format!("日值数据中找不到 {date_str}"))?;

    let day_col = |var: &str| -> Vec<f64> {
        let mut out = Vec::new();
        if let Some(col) = hourly.get(var).and_then(|x| x.as_array()) {
            for &i in &day_rows {
                if let Some(v) = col.get(i).and_then(|x| x.as_f64()) {
                    out.push(v);
                }
            }
        }
        out
    };
    let mean = |v: &[f64]| -> Option<f64> {
        if v.is_empty() {
            None
        } else {
            Some(py_sum(v.iter().copied()) / v.len() as f64)
        }
    };
    let max_of = |v: &[f64]| -> Option<f64> { v.iter().cloned().fold(None, |a, b| Some(match a { Some(x) => x.max(b), None => b })) };

    let rh_vals = day_col("relative_humidity_2m");
    let rh_mean = mean(&rh_vals);
    let rh_max = max_of(&rh_vals);
    let _sm_vals_era5 = day_col("soil_moisture_0_to_7cm");
    let _sm_day_era5 = mean(&_sm_vals_era5);
    let sw_vals = day_col("shortwave_radiation");
    let sw_peak = max_of(&sw_vals);
    let uv_vals = day_col("uv_index");
    let uv_max = max_of(&uv_vals);

    let t_air = hval("temperature_2m");
    let rh = hval("relative_humidity_2m");
    let precip_h_raw = hval("precipitation");
    let wind_ms = hval("wind_speed_10m");
    let sw_raw = hval("shortwave_radiation");
    let diffuse = hval("diffuse_radiation");
    let uv = hval("uv_index");

    let (gdd, vern, sow, gdays) = compute_gdd_and_vern(daily, prof, date_str)?;
    let stage = stage_for_gdd(prof, gdd);
    let lai = jf(stage, "lai").unwrap_or(1.0);
    let k_lai = jf(jget(jget(prof, "drivers"), "electric"), "k_lai").unwrap_or(0.55);
    let canopy = 100.0 * (1.0 - (-k_lai * lai).exp());
    let fc = jf(site, "soil_fc_vol").unwrap_or(0.42);
    let sm_cfg = site.get("soil_moisture").cloned().unwrap_or(Value::Null);
    let sm_source = sm_cfg.get("source").and_then(|x| x.as_str()).unwrap_or("era5_0_7cm").to_string();
    let sm_proxy = sm_cfg.get("proxy").and_then(|x| x.as_bool()).unwrap_or(true);
    // 土壤水分换源（03 §10）：site.soil_moisture.source = "soil_balance" 时走水平衡模型；否则沿用 ERA5 代理
    let (sm_vol, sm_day, wb_summary): (Option<f64>, Option<f64>, Option<Value>) = if sm_source == "soil_balance" {
        let (wb_vol, summary) = soil_balance(daily, prof, date_str)?;
        let sm_day_h = mean(&_sm_vals_era5);
        (wb_vol, sm_day_h.or(wb_vol), Some(summary))
    } else {
        (hval("soil_moisture_0_to_7cm"), mean(&_sm_vals_era5), None)
    };

    let mut notes: Vec<String> = Vec::new();
    if t_air.is_none() || rh.is_none() {
        notes.push("评估时刻气温/湿度缺测".into());
    }
    if uv.is_none() {
        notes.push("UV 指数缺测，电象 UV 项按 0 计".into());
    }
    if sm_vol.is_none() {
        if sm_source == "soil_balance" {
            notes.push("水平衡模型无法计算土壤含水（缺日值温度/辐射）".into());
        } else {
            notes.push("土壤含水缺测".into());
        }
    }
    let precip_h = precip_h_raw.unwrap_or(0.0);
    let sw = sw_raw.unwrap_or(0.0);

    let snap = json!({
        "site_id": js(site, "id"),
        "site_name": js(site, "name"),
        "region_code": site.get("region_code").and_then(|x| x.as_str()).unwrap_or("000"),
        "lat": jf(site, "lat"),
        "lon": jf(site, "lon"),
        "date": date_str,
        "hour": hour,
        "assess_time": format!("{date_str} {hour:02}:00"),
        // 日值
        "t_max": daily.get("temperature_2m_max").and_then(|c| c.get(d_idx)).cloned().unwrap_or(Value::Null),
        "t_min": daily.get("temperature_2m_min").and_then(|c| c.get(d_idx)).cloned().unwrap_or(Value::Null),
        "t_mean": daily.get("temperature_2m_mean").and_then(|c| c.get(d_idx)).cloned().unwrap_or(Value::Null),
        "rh_mean": fopt(rh_mean),
        "rh_max": fopt(rh_max),
        "precip_sum": daily.get("precipitation_sum").and_then(|c| c.get(d_idx)).cloned().unwrap_or(Value::Null),
        "wind_max": daily.get("wind_speed_10m_max").and_then(|c| c.get(d_idx)).cloned().unwrap_or(Value::Null),
        "radiation_sum_mj": daily.get("shortwave_radiation_sum").and_then(|c| c.get(d_idx)).cloned().unwrap_or(Value::Null),
        "soil_moisture_vol_day": fopt(sm_day.or(sm_vol)),
        "par_peak_umol": fopt(sw_peak.map(par_umol_from_shortwave)),
        "uv_max": fopt(uv_max),
        // 评估时刻小时值
        "t_air": fopt(t_air),
        "rh": fopt(rh),
        "precip_h": precip_h,
        "wind_ms": fopt(wind_ms),
        "shortwave_wm2": sw,
        "diffuse_wm2": fopt(diffuse),
        "soil_moisture_vol": fopt(sm_vol),
        "uv_index": fopt(uv),
        // 派生量
        "par_umol": par_umol_from_shortwave(sw),
        "vpd_kpa": fopt(match (t_air, rh) { (Some(t), Some(r)) => Some(vpd_kpa(t, r)), _ => None }),
        "day_length_h": day_length_hours(jf(site, "lat").unwrap_or(0.0), date_str)?,
        "soil_moisture_pct": fopt(sm_vol.map(|v| soil_moisture_pct(v, fc))),
        "soil_moisture_source": sm_source,
        "soil_moisture_proxy": sm_proxy,
        "soil_balance": wb_summary,
        "data_flags": if sm_proxy { json!(["SOIL_MOISTURE_PROXY"]) } else { json!([]) },
        "canopy_interception_pct": canopy,
        "co2_ppm": CO2_AMBIENT_PPM,
        "gdd_cum": gdd,
        "vern_cdd": vern,
        "sowing_date": sow,
        "days_since_sowing": gdays,
        "stage_code": js(stage, "code"),
        "stage_name": js(stage, "name"),
        "gx_stage": js(stage, "gx_stage"),
        "gx_stage_name": js(stage, "gx_stage_name"),
        "lai": lai,
        // 数据质量
        "missing_rate": missing_rate,
        "missing_hours_expected": expected,
        "missing_cells": missing,
        "degraded_s0": degraded_s0,
        "data_quality": if degraded_s0 { "S0（缺测率超限，降级）" } else { "正常" },
        "notes": notes,
        "source": source,
        "fetched_at": fetched_at,
    });
    let mut snap = snap;
    if let Some(rt) = realtime {
        if let Some(obj) = snap.as_object_mut() {
            obj.insert("realtime".into(), rt);
        }
    }
    Ok(snap)
}

#[allow(dead_code)]
pub fn snapshot_day(daily: &Value, date_str: &str) -> Option<usize> {
    jarr(daily, "time").iter().position(|t| t.as_str() == Some(date_str))
}

#[allow(dead_code)]
pub fn _unused_add_days_check() -> Result<String, String> {
    add_days("2026-01-01", 1)
}
