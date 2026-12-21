//! 日期与 JSON 小工具（纯函数，无外部依赖）。

use serde_json::Value;

/// Howard Hinnant 的 days_from_civil：公历日期 → 自 1970-01-01 起的天数。
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

pub fn parse_date(s: &str) -> Result<(i32, u32, u32), String> {
    let parts: Vec<&str> = s.trim().split('-').collect();
    if parts.len() != 3 {
        return Err(format!("日期格式应为 YYYY-MM-DD：{s}"));
    }
    let y: i32 = parts[0].parse().map_err(|_| format!("年份非法：{s}"))?;
    let m: u32 = parts[1].parse().map_err(|_| format!("月份非法：{s}"))?;
    let d: u32 = parts[2].parse().map_err(|_| format!("日非法：{s}"))?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return Err(format!("日期越界：{s}"));
    }
    Ok((y, m, d))
}

pub fn date_to_days(s: &str) -> Result<i64, String> {
    let (y, m, d) = parse_date(s)?;
    Ok(days_from_civil(y, m, d))
}

pub fn days_to_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn add_days(s: &str, delta: i64) -> Result<String, String> {
    Ok(days_to_date(date_to_days(s)? + delta))
}

pub fn day_of_year(s: &str) -> Result<u32, String> {
    let (y, _, _) = parse_date(s)?;
    let days = date_to_days(s)?;
    Ok((days - days_from_civil(y, 1, 1) + 1) as u32)
}

/// 解析 UTC 时间戳为自 epoch 起的秒数，支持 `YYYY-MM-DDTHH:MM:SS[.fff]Z` 与 `YYYY-MM-DD HH:MM[:SS]`。
pub fn parse_utc_secs(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 16 {
        return None;
    }
    let date = &s[..10];
    let days = date_to_days(date).ok()?;
    let rest = &s[10..];
    let rest = rest.trim_start_matches(['T', 't', ' ']);
    let hms: Vec<&str> = rest.trim_end_matches(['Z', 'z']).split(':').collect();
    if hms.len() < 2 {
        return None;
    }
    let h: i64 = hms[0].parse().ok()?;
    let m: i64 = hms[1].parse().ok()?;
    let sec_part = hms.get(2).copied().unwrap_or("0");
    let sec_str = sec_part.split('.').next().unwrap_or("0");
    let sec: i64 = sec_str.parse().ok()?;
    Some(days * 86400 + h * 3600 + m * 60 + sec)
}

/// 格式化 epoch 秒为 `YYYY-MM-DDTHH:MM:SSZ`。
pub fn format_utc_secs(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// UTC 时间戳加 delta 秒；解析失败返回原串。
pub fn add_seconds_to_utc(ts: &str, delta_secs: i64) -> String {
    match parse_utc_secs(ts) {
        Some(s) => format_utc_secs(s + delta_secs),
        None => ts.to_string(),
    }
}

// ---------------------------------------------------------------------------
// JSON 取值助手
// ---------------------------------------------------------------------------

const EMPTY_ARR: &[Value] = &[];

/// 二十四节气（近似固定日期，气阳 §4 节气单 Y-S 用；与 engine/decide.py::solar_term_for 同表）。
pub const SOLAR_TERMS: &[(u32, u32, &str)] = &[
    (1, 6, "小寒"), (1, 20, "大寒"), (2, 4, "立春"), (2, 19, "雨水"),
    (3, 5, "惊蛰"), (3, 20, "春分"), (4, 5, "清明"), (4, 20, "谷雨"),
    (5, 6, "立夏"), (5, 21, "小满"), (6, 6, "芒种"), (6, 21, "夏至"),
    (7, 7, "小暑"), (7, 23, "大暑"), (8, 7, "立秋"), (8, 23, "处暑"),
    (9, 8, "白露"), (9, 23, "秋分"), (10, 8, "寒露"), (10, 23, "霜降"),
    (11, 8, "立冬"), (11, 22, "小雪"), (12, 7, "大雪"), (12, 22, "冬至"),
];

/// 某日所属节气名（取 <= 当日 的最后一个节气交接点；年初之前归"冬至"）。
pub fn solar_term(date: &str) -> String {
    let (_, m, d) = match parse_date(date) {
        Ok(x) => x,
        Err(_) => return "冬至".to_string(),
    };
    let mut cur = "冬至";
    for (mm, dd, name) in SOLAR_TERMS {
        if (m, d) >= (*mm, *dd) {
            cur = name;
        } else {
            break;
        }
    }
    cur.to_string()
}

/// 当日是否为节气交接日（近似固定日期表）。
pub fn is_solar_term_day(date: &str) -> bool {
    match parse_date(date) {
        Ok((_, m, d)) => SOLAR_TERMS.iter().any(|(mm, dd, _)| *mm == m && *dd == d),
        Err(_) => false,
    }
}

pub fn jget<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(&Value::Null)
}

pub fn jf(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

pub fn js<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

pub fn jb(v: &Value, k: &str, default: bool) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(default)
}

pub fn jarr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(EMPTY_ARR)
}

pub fn jstr_arr(v: &Value, k: &str) -> Vec<String> {
    jarr(v, k).iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()
}

pub fn fopt(v: Option<f64>) -> Value {
    match v {
        Some(x) if x.is_finite() => serde_json::json!(x),
        _ => Value::Null,
    }
}

pub fn fmt1(v: f64) -> String {
    format!("{v:.1}")
}

pub fn fmt_or_dash(v: Option<f64>, nd: usize) -> String {
    match v {
        Some(x) => format!("{x:.nd$}"),
        None => "—".to_string(),
    }
}

/// 与 Python 3.12+ 内置 `sum()` 对齐的 Neumaier 补偿求和（最终 +c 一次）。
/// 快照哈希要跨语言逐位一致，浮点求和不能用朴素 fold。
pub fn py_sum<I: IntoIterator<Item = f64>>(iter: I) -> f64 {
    let mut result = 0.0f64;
    let mut c = 0.0f64;
    for x in iter {
        let t = result + x;
        if result.abs() >= x.abs() {
            c += (result - t) + x;
        } else {
            c += (x - t) + result;
        }
        result = t;
    }
    result + c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_roundtrip() {
        assert_eq!(days_to_date(days_from_civil(2026, 12, 16)), "2026-12-16");
        assert_eq!(add_days("2026-12-16", -1).unwrap(), "2026-12-15");
        assert_eq!(add_days("2026-03-01", -1).unwrap(), "2026-02-28");
        assert_eq!(add_days("2024-03-01", -1).unwrap(), "2024-02-29");
        assert_eq!(day_of_year("2026-12-16").unwrap(), 350);
        assert_eq!(date_to_days("1970-01-01").unwrap(), 0);
    }
}
