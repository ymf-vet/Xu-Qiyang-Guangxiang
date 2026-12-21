//! 实时观测接入（2026-12-18）：Open-Meteo `current`（15 分钟粒度）→ 评估时刻小时槽。
//! 对应 Python `engine/realtime.py`，逐字段同构（浮点按 float 存 JSON，不做格式化）。

use serde_json::{json, Map, Value};

/// current 字段 → 小时值字段（与 HOURLY_VARS 同名）；顺序与 Python CURRENT_FIELDS 一致。
pub const CURRENT_FIELDS: [&str; 8] = [
    "temperature_2m",
    "relative_humidity_2m",
    "precipitation",
    "wind_speed_10m",
    "shortwave_radiation",
    "diffuse_radiation",
    "soil_moisture_0_to_7cm",
    "uv_index",
];
pub const STALE_AFTER_S: i64 = 90 * 60;

/// 从数据里取 current 观测块（无则 None）。
pub fn pick_current(data: &Value) -> Option<&Value> {
    let cur = data.get("current")?;
    if cur.get("time").and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false) {
        Some(cur)
    } else {
        None
    }
}

/// current.time（如 2026-12-18T10:30）→ (评估日 "YYYY-MM-DD", 评估小时 10)。
pub fn obs_slot(current: &Value) -> Option<(String, u32)> {
    let t = current.get("time").and_then(|v| v.as_str()).unwrap_or("");
    if t.len() < 13 {
        return None;
    }
    let (date_s, hh) = t.split_once('T')?;
    let hour: u32 = hh.get(..2).and_then(|x| x.parse().ok())?;
    if crate::util::parse_date(date_s).is_err() {
        return None;
    }
    Some((date_s.to_string(), hour))
}

/// 观测时刻（站点本地时区，`current.time`）→ UTC 秒：减去 current["_utc_offset_s"]
/// （Open-Meteo 响应 utc_offset_seconds）。滞后 = now_utc − obs_utc，跨时区/夏令时也准确。
pub fn obs_age_s(current: &Value, now_utc: &str) -> Option<i64> {
    let obs_local = crate::util::parse_utc_secs(current.get("time").and_then(|v| v.as_str())?)?;
    let off = current.get("_utc_offset_s").and_then(|v| v.as_i64()).unwrap_or(0);
    let now = crate::util::parse_utc_secs(now_utc)?;
    Some(now - (obs_local - off))
}

pub fn is_stale(current: &Value, now_utc: &str, limit_s: i64) -> bool {
    obs_age_s(current, now_utc).map(|a| a > limit_s).unwrap_or(false)
}

/// current.precipitation 是「前一个 interval（默认 15 分钟）」降水量 → 折算 mm/h。
pub fn precip_hourly_mm(current: &Value) -> Option<f64> {
    let v = current.get("precipitation").and_then(|x| x.as_f64())?;
    let iv = current.get("interval").and_then(|x| x.as_f64()).unwrap_or(900.0);
    if iv <= 0.0 {
        return Some(v);
    }
    Some(v * 3600.0 / iv)
}

/// 把 current 观测覆盖进评估时刻小时槽，返回新的 hourly（不改入参）；缺槽按时间序插入一行。
pub fn overlay_current(hourly: &Value, current: &Value) -> Value {
    let Some((date_s, hour)) = obs_slot(current) else {
        return hourly.clone();
    };
    let base_time = format!("{date_s}T{hour:02}:00");
    let times0: Vec<Value> = hourly
        .get("time")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let keys: Vec<String> = hourly
        .as_object()
        .map(|m| m.keys().filter(|k| k.as_str() != "time").cloned().collect())
        .unwrap_or_default();

    let mut cols: Map<String, Value> = Map::new();
    for k in &keys {
        let arr = hourly.get(k).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        cols.insert(k.clone(), Value::Array(arr));
    }

    let mut times: Vec<Value> = times0;
    let mut idx = times.iter().position(|t| t.as_str() == Some(base_time.as_str()));
    if idx.is_none() {
        let mut pos = times.len();
        for (i, t) in times.iter().enumerate() {
            if t.as_str().map(|s| s > base_time.as_str()).unwrap_or(false) {
                pos = i;
                break;
            }
        }
        for (_k, col) in cols.iter_mut() {
            if let Some(arr) = col.as_array_mut() {
                arr.insert(pos, Value::Null);
            }
        }
        times.insert(pos, json!(base_time));
        idx = Some(pos);
    }
    let i = idx.unwrap();
    for f in CURRENT_FIELDS {
        let Some(v) = current.get(f) else { continue };
        if v.is_null() {
            continue;
        }
        let val = if f == "precipitation" {
            match precip_hourly_mm(current) {
                Some(x) => json!(x),
                None => continue,
            }
        } else {
            match v.as_f64() {
                Some(x) => json!(x),
                None => continue,
            }
        };
        let col = cols.entry(f.to_string()).or_insert_with(|| json!(vec![Value::Null; times.len()]));
        if let Some(arr) = col.as_array_mut() {
            while arr.len() <= i {
                arr.push(Value::Null);
            }
            arr[i] = val;
        }
    }
    let mut out = Map::new();
    for (k, v) in cols {
        out.insert(k, v);
    }
    out.insert("time".into(), Value::Array(times));
    Value::Object(out)
}

/// 写入 snapshot.realtime 的溯源块（确定性，不含接收时刻年龄）。
pub fn realtime_block(current: &Value, source: &str) -> Value {
    let (date_s, hour) = obs_slot(current).unwrap_or((String::new(), 0));
    let fields: Vec<Value> = CURRENT_FIELDS
        .iter()
        .filter(|f| current.get(**f).map(|v| !v.is_null()).unwrap_or(false))
        .map(|f| json!(f))
        .collect();
    json!({
        "source": source,
        "obs_time": current.get("time").and_then(|v| v.as_str()).unwrap_or(""),
        "interval_s": current.get("interval").and_then(|v| v.as_i64()).unwrap_or(900),
        "date": date_s,
        "hour": hour,
        "utc_offset_s": current.get("_utc_offset_s").and_then(|v| v.as_i64()).unwrap_or(0),
        "fields": fields,
        "note": "Open-Meteo current（15 分钟粒度）覆盖评估时刻小时槽；日值/7 天窗口/水平衡不由此覆盖；precipitation 已按 interval 折算为 mm/h",
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    fn sample_current() -> Value {
        json!({
            "time": "2026-12-18T10:30", "interval": 900,
            "temperature_2m": 5.1, "relative_humidity_2m": 95, "precipitation": 0.88,
            "wind_speed_10m": 2.56, "shortwave_radiation": 52.0, "diffuse_radiation": 48.0,
            "soil_moisture_0_to_7cm": 0.441, "uv_index": 0.15
        })
    }

    #[test]
    fn slot_and_precip_and_stale() {
        let c = sample_current();
        assert_eq!(obs_slot(&c), Some(("2026-12-18".to_string(), 10)));
        assert!((precip_hourly_mm(&c).unwrap() - 3.52).abs() < 1e-9);
        assert_eq!(obs_age_s(&c, "2026-12-18T10:45:00Z"), Some(900));
        assert!(!is_stale(&c, "2026-12-18T10:45:00Z", STALE_AFTER_S));
        assert!(is_stale(&c, "2026-12-18T13:00:00Z", STALE_AFTER_S));
        // 带 +8h 偏移（北京时区）：本地 10:30 = UTC 02:30，UTC 03:00 → 1800s
        let mut c8 = c.clone();
        c8["_utc_offset_s"] = json!(28800);
        assert_eq!(obs_age_s(&c8, "2026-12-18T03:00:00Z"), Some(1800));
    }

    #[test]
    fn overlay_replaces_slot_and_keeps_others() {
        let h = json!({
            "time": ["2026-12-18T09:00", "2026-12-18T10:00", "2026-12-18T11:00"],
            "temperature_2m": [4.5, 4.9, 5.3],
            "precipitation": [2.5, 2.5, 3.5]
        });
        let o = overlay_current(&h, &sample_current());
        let t = o["temperature_2m"].as_array().unwrap();
        assert_eq!(t[0], json!(4.5));
        assert_eq!(t[1], json!(5.1));
        assert_eq!(t[2], json!(5.3));
        let p = o["precipitation"].as_array().unwrap();
        assert_eq!(p[0], json!(2.5));
        assert!((p[1].as_f64().unwrap() - 3.52).abs() < 1e-9);
        // 入参未被修改
        assert_eq!(h["temperature_2m"][1], json!(4.9));
    }

    #[test]
    fn overlay_inserts_missing_slot() {
        let h = json!({"time": ["2026-12-18T09:00"], "temperature_2m": [4.5]});
        let o = overlay_current(&h, &sample_current());
        assert_eq!(o["time"], json!(["2026-12-18T09:00", "2026-12-18T10:00"]));
        assert_eq!(o["temperature_2m"][1], json!(5.1));
    }

    #[test]
    fn realtime_block_fields() {
        let b = realtime_block(&sample_current(), "open-meteo-current");
        assert_eq!(b["obs_time"], "2026-12-18T10:30");
        assert_eq!(b["hour"], 10);
        assert_eq!(b["fields"].as_array().unwrap().len(), 8);
    }
}
