//! Open-Meteo 拉数与本地缓存（用 curl，零新增依赖；对应 Python `engine/fetch.py`）。
//!
//! 服务器上的 Python 3.6 跑不了 v0 引擎，Rust 运行时自带拉数：
//!   qy-runtime --fetch --date today --days 7 --cache-dir /var/lib/qy-runtime/raw --bundle-out /var/lib/qy-runtime/bundle.json
//! 缓存文件名与 Python 一致，避免重复请求；clim_raw 为 2016–2025 年评估日 ±15 天窗口。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::clock::now_utc_iso;
use crate::util::{add_days, jget, js};

pub const ARCHIVE_URL: &str = "https://archive-api.open-meteo.com/v1/archive";
pub const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";
pub const DAILY_VARS: &str = "temperature_2m_max,temperature_2m_min,temperature_2m_mean,precipitation_sum,wind_speed_10m_max,shortwave_radiation_sum";
pub const HOURLY_VARS: &str = "temperature_2m,relative_humidity_2m,precipitation,wind_speed_10m,shortwave_radiation,diffuse_radiation,soil_moisture_0_to_7cm,uv_index";
/// 实时观测（Open-Meteo `current`，15 分钟粒度）：字段与小时值同名，覆盖评估时刻小时槽（2026-12-18）。
pub const CURRENT_VARS: &str = "temperature_2m,relative_humidity_2m,precipitation,wind_speed_10m,shortwave_radiation,diffuse_radiation,soil_moisture_0_to_7cm,uv_index";
pub const CLIM_YEARS: [i32; 10] = [2016, 2017, 2018, 2019, 2020, 2021, 2022, 2023, 2024, 2025];
pub const CLIM_HALF_WINDOW: i64 = 15;

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn query(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn common_params(site: &Value) -> Vec<(&'static str, String)> {
    let lat = site.get("lat").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let lon = site.get("lon").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let tz = site.get("timezone").and_then(|v| v.as_str()).unwrap_or("Asia/Shanghai");
    vec![
        ("latitude", lat.to_string()),
        ("longitude", lon.to_string()),
        ("timezone", tz.to_string()),
        ("wind_speed_unit", "ms".to_string()),
    ]
}

/// curl + 重试（对应 Python `_http_json`，失败时 1.5s / 3s 退避）。
fn http_json(url: &str, params: &[(&str, String)]) -> Result<Value, String> {
    let full = format!("{url}?{}", query(params));
    let mut last = String::new();
    for attempt in 0..3 {
        let out = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "40",
                "-A",
                "xu-qiyang-runtime/0.1",
                &full,
            ])
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let text = String::from_utf8_lossy(&o.stdout);
                let v: Value = serde_json::from_str(&text).map_err(|e| format!("JSON 解析失败: {e}"))?;
                if let Some(reason) = v.get("error").and_then(|x| x.as_str()) {
                    return Err(format!("接口返回错误: {reason}"));
                }
                return Ok(v);
            }
            Ok(o) => last = String::from_utf8_lossy(&o.stderr).trim().to_string(),
            Err(e) => last = e.to_string(),
        }
        if attempt < 2 {
            thread::sleep(Duration::from_millis(if attempt == 0 { 1500 } else { 3000 }));
        }
    }
    Err(format!("请求失败 {full}: {last}"))
}

fn read_cache(path: &Path, force: bool) -> Option<Value> {
    if force {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_cache(path: &Path, v: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(path, serde_json::to_string(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn daily_range(
    site: &Value,
    cache: &Path,
    start: &str,
    end: &str,
    force: bool,
    sources: &mut Vec<String>,
) -> Result<Value, String> {
    let key = cache.join(format!("{}_daily_{}_{}.json", js(site, "id"), start, end));
    if let Some(c) = read_cache(&key, force) {
        if let Some(d) = c.get("daily") {
            return Ok(d.clone());
        }
    }
    let mut p = common_params(site);
    p.push(("start_date", start.to_string()));
    p.push(("end_date", end.to_string()));
    p.push(("daily", DAILY_VARS.to_string()));
    let data = http_json(ARCHIVE_URL, &p)?;
    let daily = data.get("daily").cloned().ok_or_else(|| "接口缺 daily".to_string())?;
    write_cache(
        &key,
        &json!({"daily": daily, "fetched_at": now_utc_iso()}),
    )?;
    sources.push(format!("archive-api {start}~{end}"));
    Ok(daily)
}

/// 预测窗口缓存有效性（2026-12-17 修）：fetched_at 与 UTC 当日一致才算新鲜；隔日/缺失 → 过期重拉。
fn forecast_cache_is_fresh(cached: &Value) -> bool {
    cached
        .get("fetched_at")
        .and_then(|v| v.as_str())
        .map(|t| t.get(..10) == Some(crate::clock::today_utc().as_str()))
        .unwrap_or(false)
}

fn forecast_window(
    site: &Value,
    cache: &Path,
    past_days: i64,
    tag: &str,
    force: bool,
    sources: &mut Vec<String>,
) -> Result<Value, String> {
    let key = cache.join(format!("{}_forecast_{}.json", js(site, "id"), tag));
    // 预测窗口缓存新鲜度（2026-12-17 修）：缓存文件的 fetched_at 若早于 UTC 当日，则视为过期重拉。
    // 此前 forecast 缓存永不失效 → 次日 00:00 定时任务拉到"昨天的 forecast"导致当日日值缺失（12-17 生产故障）。
    if let Some(c) = read_cache(&key, force) {
        if forecast_cache_is_fresh(&c) || force {
            return Ok(c);
        }
    }
    let mut p = common_params(site);
    p.push(("past_days", past_days.to_string()));
    // forecast_days=2（2026-12-18）：跨时区城市当地日期可能比 UTC 晚 1 天（如惠灵顿 UTC+13），
    // 留出 2 天窗口保证评估日一定落在预报覆盖内；daily 与 hourly 同步。
    p.push(("forecast_days", "2".to_string()));
    p.push(("daily", DAILY_VARS.to_string()));
    p.push(("hourly", HOURLY_VARS.to_string()));
    p.push(("current", CURRENT_VARS.to_string()));
    let data = http_json(FORECAST_URL, &p)?;
    let out = json!({
        "daily": data.get("daily").cloned().unwrap_or(json!({})),
        "hourly": data.get("hourly").cloned().unwrap_or(json!({})),
        "current": data.get("current").cloned().unwrap_or(Value::Null),
        "fetched_at": now_utc_iso(),
    });
    write_cache(&key, &out)?;
    sources.push(format!("forecast-api past_days={past_days}"));
    Ok(out)
}

fn merge_daily(parts: &[Value]) -> Value {
    let mut rows: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for part in parts {
        let times = part.get("time").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        for (i, t) in times.iter().enumerate() {
            let ds = match t.as_str() {
                Some(x) => x.to_string(),
                None => continue,
            };
            let mut row = Map::new();
            for (k, col) in part.as_object().unwrap() {
                if k == "time" {
                    continue;
                }
                row.insert(k.clone(), col.get(i).cloned().unwrap_or(Value::Null));
            }
            rows.insert(ds, row);
        }
    }
    let times: Vec<String> = rows.keys().cloned().collect();
    let mut out = Map::new();
    out.insert("time".into(), json!(times));
    for var in DAILY_VARS.split(',') {
        out.insert(
            var.to_string(),
            json!(times
                .iter()
                .map(|t| rows.get(t).and_then(|r| r.get(var)).cloned().unwrap_or(Value::Null))
                .collect::<Vec<_>>()),
        );
    }
    Value::Object(out)
}

// ---- 水位线增量拉取 --------------------------------------------------------
// 语义：历史行一旦进入水位线即冻结（不被 API backfill 修正覆盖），后续只吸收晚于
// 指针的新行；评估输出从水位线累积层裁剪，保证同一评估日的历史快照逐位稳定。
// 水位线文件：<cache_dir>/watermark.json（或 --watermark-file 指定）。

/// 空的初始水位线状态。
fn empty_watermark() -> Value {
    json!({
        "version": 1,
        "daily_rows": {},
        "hourly_rows": {},
        "daily_last": "",
        "hourly_last": "",
        "updated_at": "",
    })
}

fn load_watermark(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(|v| v.get("version").and_then(|x| x.as_i64()) == Some(1))
        .unwrap_or_else(empty_watermark)
}

fn save_watermark(path: &Path, wm: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(path, serde_json::to_string(wm).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// 列式（API 的 daily/hourly 结构）→ 行式 map（time → {var: value}）。
fn cols_to_rows(obj: &Value) -> BTreeMap<String, Map<String, Value>> {
    let mut rows = BTreeMap::new();
    let times = obj.get("time").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let empty = Map::new();
    let cols = obj.as_object().unwrap_or(&empty);
    for (i, t) in times.iter().enumerate() {
        let key = match t.as_str() {
            Some(x) => x.to_string(),
            None => continue,
        };
        let mut row = Map::new();
        for (k, col) in cols {
            if k == "time" {
                continue;
            }
            row.insert(k.clone(), col.get(i).cloned().unwrap_or(Value::Null));
        }
        rows.insert(key, row);
    }
    rows
}

/// 行式 map → 列式（按指定变量顺序），供 bundle 的 daily/hourly 使用。
fn rows_to_cols(rows: &BTreeMap<String, Map<String, Value>>, vars: &[&str]) -> Value {
    let times: Vec<String> = rows.keys().cloned().collect();
    let mut out = Map::new();
    out.insert("time".into(), json!(times));
    for var in vars {
        out.insert(
            var.to_string(),
            json!(times
                .iter()
                .map(|t| rows.get(t).and_then(|r| r.get(*var)).cloned().unwrap_or(Value::Null))
                .collect::<Vec<_>>()),
        );
    }
    Value::Object(out)
}

/// 把本次拉取的 daily/hourly 合并进水位线累积层：冻结旧行、只吸收晚于指针的新行。
fn wm_absorb(wm: &mut Value, daily: &Value, hourly: &Value) {
    let mut drows: BTreeMap<String, Map<String, Value>> =
        serde_json::from_value(wm["daily_rows"].clone()).unwrap_or_default();
    let mut hrows: BTreeMap<String, Map<String, Value>> =
        serde_json::from_value(wm["hourly_rows"].clone()).unwrap_or_default();
    let d_last = wm["daily_last"].as_str().unwrap_or("").to_string();
    let h_last = wm["hourly_last"].as_str().unwrap_or("").to_string();

    for (k, row) in cols_to_rows(daily) {
        if d_last.is_empty() || k.as_str() > d_last.as_str() {
            drows.insert(k, row); // 新行吸收；旧行（<= 指针）冻结不动
        }
    }
    for (k, row) in cols_to_rows(hourly) {
        if h_last.is_empty() || k.as_str() > h_last.as_str() {
            hrows.insert(k, row);
        }
    }

    let d_new = drows.keys().max().cloned().unwrap_or(d_last);
    let h_new = hrows.keys().max().cloned().unwrap_or(h_last);
    wm["daily_rows"] = serde_json::to_value(&drows).unwrap_or(json!({}));
    wm["hourly_rows"] = serde_json::to_value(&hrows).unwrap_or(json!({}));
    wm["daily_last"] = json!(d_new);
    wm["hourly_last"] = json!(h_new);
    wm["updated_at"] = json!(now_utc_iso());
}

/// 拉取评估所需数据并组装与 `tools/make_bundle.py` 相同结构的 bundle。
///
/// wm_path = Some(path) 时启用水位线增量：
/// - daily 归档请求起点推进到水位线指针的次日（首次为播种日），只拉新行；
/// - 历史行从水位线累积层读取并冻结；
/// - 输出 daily/hourly 从累积层裁剪到评估窗口，保证历史快照口径稳定。
pub fn fetch_bundle(
    profile: &Value,
    assess_date: &str,
    window_days: usize,
    cache_dir: &Path,
    force: bool,
    wm_path: Option<&Path>,
) -> Result<Value, String> {
    fs::create_dir_all(cache_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
    let site = jget(profile, "site");
    let mut sources: Vec<String> = Vec::new();
    let today = crate::clock::today_utc();
    let wm = match wm_path {
        Some(p) => load_watermark(p),
        None => empty_watermark(),
    };
    let wm_active = wm_path.is_some();

    // 播种日：取评估日之前（含）最近的 sowing_md
    let md = js(profile, "sowing_md");
    let md = if md.is_empty() { "10-12" } else { md };
    let parts: Vec<&str> = md.split('-').collect();
    let mm: u32 = parts[0].parse().map_err(|_| "sowing_md 非法".to_string())?;
    let dd: u32 = parts[1].parse().map_err(|_| "sowing_md 非法".to_string())?;
    let year: i32 = assess_date[..4].parse().map_err(|_| "评估日非法".to_string())?;
    let mut sow = format!("{year:04}-{mm:02}-{dd:02}");
    if sow.as_str() > assess_date {
        sow = format!("{:04}-{mm:02}-{dd:02}", year - 1);
    }
    let win_start = crate::util::add_days(assess_date, -((window_days as i64) - 1))?;
    let today_minus6 = add_days(&today, -6)?;

    // 水位线增量：日值归档起点推进到指针次日，历史行由水位线累积层提供。
    // 首次（无水位线）从播种日全量拉取。
    let wm_daily_last = wm.get("daily_last").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let daily_start = if wm_active && !wm_daily_last.is_empty() && wm_daily_last.as_str() >= sow.as_str() {
        let next = add_days(&wm_daily_last, 1)?;
        if next.as_str() <= assess_date {
            next
        } else {
            // 指针已越过评估日（回测历史日）：本窗口日值全部来自水位线冻结层
            assess_date.to_string()
        }
    } else {
        sow.clone()
    };

    // 1) 日值
    let mut daily_parts: Vec<Value> = Vec::new();
    if assess_date <= today_minus6.as_str() {
        daily_parts.push(daily_range(site, cache_dir, &daily_start, assess_date, force, &mut sources)?);
    } else {
        let arch_end = if assess_date < today_minus6.as_str() {
            assess_date.to_string()
        } else {
            today_minus6.clone()
        };
        if daily_start.as_str() <= arch_end.as_str() {
            daily_parts.push(daily_range(site, cache_dir, &daily_start, &arch_end, force, &mut sources)?);
        }
        let fc_start = if sow.as_str() > add_days(&today, -5)?.as_str() {
            sow.clone()
        } else {
            add_days(&today, -5)?
        };
        let (y1, m1, d1) = crate::util::parse_date(&fc_start)?;
        let (y2, m2, d2) = crate::util::parse_date(&today)?;
        let past = std::cmp::max(
            1,
            crate::util::days_from_civil(y2, m2, d2) - crate::util::days_from_civil(y1, m1, d1),
        );
        let tag = format!("daily_p{past}");
        let fc = forecast_window(site, cache_dir, past, &tag, force, &mut sources)?;
        daily_parts.push(fc.get("daily").cloned().unwrap_or(Value::Null));
    }
    let daily: Value = merge_daily(&daily_parts);

    // 2) 小时值（评估窗口）
    let hourly: Value;
    if assess_date <= today_minus6.as_str() {
        let key = cache_dir.join(format!(
            "{}_hourly_{}_{}.json",
            js(site, "id"),
            win_start,
            assess_date
        ));
        if let Some(c) = read_cache(&key, force) {
            hourly = c.get("hourly").cloned().unwrap_or(json!({}));
        } else {
            let mut p = common_params(site);
            p.push(("start_date", win_start.clone()));
            p.push(("end_date", assess_date.to_string()));
            p.push(("hourly", HOURLY_VARS.to_string()));
            let data = http_json(ARCHIVE_URL, &p)?;
            let hv = data.get("hourly").cloned().ok_or_else(|| "接口缺 hourly".to_string())?;
            write_cache(&key, &json!({"hourly": hv, "fetched_at": now_utc_iso()}))?;
            sources.push(format!("archive-api hourly {win_start}~{assess_date}"));
            hourly = hv;
        }
    } else {
        let past = std::cmp::max(7, {
            let (y1, m1, d1) = crate::util::parse_date(&win_start)?;
            let (y2, m2, d2) = crate::util::parse_date(&today)?;
            crate::util::days_from_civil(y2, m2, d2) - crate::util::days_from_civil(y1, m1, d1)
        });
        let tag = if past > 7 {
            format!("daily{past}")
        } else {
            "daily7".to_string()
        };
        let fc = forecast_window(site, cache_dir, past, &tag, force, &mut sources)?;
        hourly = fc.get("hourly").cloned().unwrap_or(json!({}));
    }

    // 3) 气候窗口（10 年 × ±15 天）
    let mmdd = &assess_date[5..];
    let mut clim_raw: Vec<Value> = Vec::new();
    for y in CLIM_YEARS {
        let key = cache_dir.join(format!("{}_clim_{}_{}.json", js(site, "id"), y, mmdd));
        let cached = read_cache(&key, force);
        let entry = match cached {
            Some(c) => c,
            None => {
                let base = format!("{y:04}-{mmdd}");
                let s = add_days(&base, -CLIM_HALF_WINDOW)?;
                let e = add_days(&base, CLIM_HALF_WINDOW)?;
                let mut p = common_params(site);
                p.push(("start_date", s));
                p.push(("end_date", e));
                p.push(("daily", DAILY_VARS.to_string()));
                p.push(("hourly", HOURLY_VARS.to_string()));
                let data = http_json(ARCHIVE_URL, &p)?;
                let out = json!({
                    "year": y,
                    "daily": data.get("daily").cloned().unwrap_or(json!({})),
                    "hourly": data.get("hourly").cloned().unwrap_or(json!({})),
                    "fetched_at": now_utc_iso(),
                });
                write_cache(&key, &out)?;
                sources.push(format!("archive-api clim {y} ±{CLIM_HALF_WINDOW}d"));
                out
            }
        };
        clim_raw.push(entry);
    }

    // 4) 水位线增量合并：本次拉取的行写入累积层（旧行冻结），再从累积层重建
    //    daily/hourly 列式数据，保证同一评估日的历史快照逐位稳定、口径不漂移。
    let (final_daily, final_hourly) = if wm_active {
        let mut wm = wm;
        wm_absorb(&mut wm, &daily, &hourly);
        if let Some(p) = wm_path {
            save_watermark(p, &wm)?;
        }
        let drows: BTreeMap<String, Map<String, Value>> =
            serde_json::from_value(wm["daily_rows"].clone()).unwrap_or_default();
        let hrows: BTreeMap<String, Map<String, Value>> =
            serde_json::from_value(wm["hourly_rows"].clone()).unwrap_or_default();
        let dvars: Vec<&str> = DAILY_VARS.split(',').collect();
        let hvars: Vec<&str> = HOURLY_VARS.split(',').collect();
        sources.push(format!(
            "watermark incremental (daily>{}, hourly>{})",
            wm["daily_last"].as_str().unwrap_or(""),
            wm["hourly_last"].as_str().unwrap_or("")
        ));
        (rows_to_cols(&drows, &dvars), rows_to_cols(&hrows, &hvars))
    } else {
        (daily, hourly)
    };

    Ok(json!({
        "daily": final_daily,
        "hourly": final_hourly,
        "clim_raw": clim_raw,
        "fetched_at": now_utc_iso(),
        "sources": sources,
    }))
}

/// 实时观测单独拉取（2026-12-18）：缓存到 `{site}_current.json`，不碰 forecast 日/小时缓存。
/// online：每次重拉（实时语义）；offline：读缓存（同 current 块 + 同日值 → 同哈希，供离线复算）。
pub fn fetch_current(
    site: &Value,
    cache: &Path,
    offline: bool,
    force: bool,
    sources: &mut Vec<String>,
) -> Option<Value> {
    let key = cache.join(format!("{}_current.json", js(site, "id")));
    if offline || force {
        if let Some(c) = read_cache(&key, false) {
            let cur = c.get("current").cloned().unwrap_or(Value::Null);
            if cur.get("time").and_then(|v| v.as_str()).map(|x| !x.is_empty()).unwrap_or(false) {
                return Some(cur);
            }
        }
        if offline {
            return None;
        }
    }
    let mut p = common_params(site);
    p.push(("current", CURRENT_VARS.to_string()));
    let data = match http_json(FORECAST_URL, &p) {
        Ok(d) => d,
        Err(_) => return None,
    };
    let mut cur = data.get("current").cloned().unwrap_or(Value::Null);
    if cur.get("time").and_then(|v| v.as_str()).map(|x| x.is_empty()).unwrap_or(true) {
        return None;
    }
    if let Some(o) = cur.as_object_mut() {
        o.insert("_utc_offset_s".into(), json!(data.get("utc_offset_seconds").and_then(|v| v.as_i64()).unwrap_or(0)));
    }
    let _ = fs::create_dir_all(cache);
    let _ = write_cache(&key, &json!({"current": cur, "fetched_at": now_utc_iso()}));
    sources.push("forecast-api current".to_string());
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forecast_cache_freshness_by_fetched_at() {
        let today = crate::clock::today_utc();
        let stale = json!({"fetched_at": "2020-01-01T00:00:00Z"});
        let fresh = json!({"fetched_at": format!("{today}T08:00:00Z")});
        let no_ts = json!({});
        assert!(!forecast_cache_is_fresh(&stale));
        assert!(forecast_cache_is_fresh(&fresh));
        assert!(!forecast_cache_is_fresh(&no_ts));
    }

    #[test]
    fn query_encoding() {
        let p = vec![
            ("latitude", "34.75".to_string()),
            ("timezone", "Asia/Shanghai".to_string()),
            ("daily", "a,b".to_string()),
        ];
        assert_eq!(query(&p), "latitude=34.75&timezone=Asia%2FShanghai&daily=a%2Cb");
    }

    fn cols(times: &[&str], vals: &[f64]) -> Value {
        json!({"time": times, "temperature_2m_max": vals})
    }

    #[test]
    fn watermark_freezes_history_and_absorbs_new() {
        let mut wm = empty_watermark();
        // 首拉：吸收 3 天
        let d1 = cols(&["2026-06-01", "2026-06-02", "2026-06-03"], &[10.0, 11.0, 12.0]);
        wm_absorb(&mut wm, &d1, &json!({}));
        assert_eq!(wm["daily_last"], "2026-06-03");
        // backfill：第 2 天被修正为 99，但旧行冻结不动；新增第 4 天
        let d2 = cols(&["2026-06-02", "2026-06-04"], &[99.0, 13.0]);
        wm_absorb(&mut wm, &d2, &json!({}));
        assert_eq!(wm["daily_last"], "2026-06-04");
        let rows: BTreeMap<String, Map<String, Value>> =
            serde_json::from_value(wm["daily_rows"].clone()).unwrap();
        assert_eq!(rows["2026-06-02"]["temperature_2m_max"], 11.0); // 冻结，未被 backfill 覆盖
        assert_eq!(rows["2026-06-04"]["temperature_2m_max"], 13.0); // 新行吸收
        assert_eq!(rows.len(), 4);
        // 重建列式，顺序按时间
        let rebuilt = rows_to_cols(&rows, &["temperature_2m_max"]);
        assert_eq!(rebuilt["time"][1], "2026-06-02");
        assert_eq!(rebuilt["temperature_2m_max"][3], 13.0);
    }

    #[test]
    fn watermark_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("qy_wm_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("watermark.json");
        // 不存在时加载为空
        let mut wm = load_watermark(&path);
        assert_eq!(wm["daily_last"], "");
        wm_absorb(&mut wm, &cols(&["2026-07-01"], &[30.0]), &json!({}));
        save_watermark(&path, &wm).unwrap();
        // 重新加载保留指针与冻结行
        let wm2 = load_watermark(&path);
        assert_eq!(wm2["daily_last"], "2026-07-01");
        let rows: BTreeMap<String, Map<String, Value>> =
            serde_json::from_value(wm2["daily_rows"].clone()).unwrap();
        assert_eq!(rows["2026-07-01"]["temperature_2m_max"], 30.0);
        // 损坏文件回退为空水位线
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(load_watermark(&path)["daily_last"], "");
        std::fs::remove_dir_all(&dir).ok();
    }
}
