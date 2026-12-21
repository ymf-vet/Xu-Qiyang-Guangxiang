//! 作物包（profile）加载、校验与参数解析（对应 Python `engine/profiles.py`）。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{json, Value};

use crate::util::{jarr, jf, jget, js, py_sum};

pub const CHANNELS: [&str; 4] = ["L", "C", "M", "T"];

/// 深合并：dict 递归、其余（list / 标量 / null）整体覆盖；继承元数据剔除。
/// 与 Python `engine.profiles._deep_merge` 完全同构。
fn deep_merge(base: &Value, over: &Value) -> Value {
    let mut merged = match base {
        Value::Object(m) => m.clone(),
        _ => serde_json::Map::new(),
    };
    if let Value::Object(om) = over {
        for (k, v) in om {
            if k == "_extends" || k == "_path" || k == "extends" {
                continue;
            }
            if let Some(bv) = merged.get(k) {
                if bv.is_object() && v.is_object() {
                    merged.insert(k.clone(), deep_merge(bv, v));
                    continue;
                }
            }
            merged.insert(k.clone(), v.clone());
        }
    }
    Value::Object(merged)
}

/// 加载作物包，支持继承链（优先级：地块 ≻ 品种 ≻ 物种 ≻ 全局）。
/// `_extends` 为字符串或数组（从全局到具体），父路径相对当前文件目录。
/// 父层是片段，跳过 validate；只有最终组装的完整包才校验。循环继承报错。
fn load_inner(path: &Path, seen: &mut Vec<std::path::PathBuf>, do_validate: bool) -> Result<Value, String> {
    let canon = fs::canonicalize(path).map_err(|e| format!("定位作物包失败 {}: {e}", path.display()))?;
    if seen.contains(&canon) {
        return Err(format!("作物包继承成环: {}", path.display()));
    }
    seen.push(canon);
    let result = (|| -> Result<Value, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("读取作物包失败 {}: {e}", path.display()))?;
        let raw: Value = serde_json::from_str(&text).map_err(|e| format!("作物包 JSON 解析失败: {e}"))?;
        let parents: Vec<String> = match raw.get("_extends") {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect(),
            _ => vec![],
        };
        let mut prof = json!({});
        for par in parents {
            let pp = path.parent().unwrap_or(Path::new(".")).join(par);
            let parent = load_inner(&pp, seen, false)?;
            prof = deep_merge(&prof, &parent);
        }
        Ok(deep_merge(&prof, &raw))
    })();
    seen.pop();
    let prof = result?;
    if do_validate {
        validate(&prof)?;
    }
    Ok(prof)
}

pub fn load(path: &Path) -> Result<Value, String> {
    let mut seen = Vec::new();
    load_inner(path, &mut seen, true)
}

pub fn validate(prof: &Value) -> Result<(), String> {
    for key in ["pack_id", "crop", "site", "stages", "params", "drivers", "gxi", "action_library"] {
        if prof.get(key).is_none() {
            return Err(format!("作物包缺字段: {key}"));
        }
    }
    let params = jarr(prof, "params");
    let mut raw_total = 0.0;
    for p in params {
        let w = jf(p, "weight").ok_or_else(|| format!("参数 {} 缺 weight", js(p, "id")))?;
        if w <= 0.0 {
            return Err(format!("参数 {} 权重必须为正", js(p, "id")));
        }
        if p.get("provenance").is_none() {
            return Err(format!("参数 {} 缺 provenance（不可解释）", js(p, "id")));
        }
        raw_total += w;
    }
    if raw_total <= 0.0 {
        return Err("GXI 参数权重之和必须为正".into());
    }
    if let Some(sw) = prof.get("stage_weights").and_then(|x| x.as_object()) {
        for (sid, row) in sw {
            let s = jf(row, "L").unwrap_or(0.0) + jf(row, "C").unwrap_or(0.0) + jf(row, "M").unwrap_or(0.0) + jf(row, "T").unwrap_or(0.0);
            if (s - 1.0).abs() > 1e-6 {
                return Err(format!("阶段权重 {sid} 之和应为 1，实际 {s}"));
            }
        }
    }
    let gdds: Vec<f64> = jarr(prof, "stages").iter().filter_map(|s| jf(s, "gdd_from")).collect();
    if gdds.windows(2).any(|w| w[0] > w[1]) {
        return Err("物候阶段 gdd_from 必须递增".into());
    }
    Ok(())
}

pub fn stage_for_gdd<'a>(prof: &'a Value, gdd: f64) -> &'a Value {
    let mut cur = &jarr(prof, "stages")[0];
    for st in jarr(prof, "stages") {
        if let Some(from) = jf(st, "gdd_from") {
            if gdd >= from {
                cur = st;
            }
        }
    }
    cur
}

pub fn raw_weight_total(prof: &Value) -> f64 {
    py_sum(jarr(prof, "params").iter().filter_map(|p| jf(p, "weight")))
}

pub fn normalized_weights(prof: &Value) -> BTreeMap<String, f64> {
    let total = raw_weight_total(prof);
    let mut out = BTreeMap::new();
    for p in jarr(prof, "params") {
        let id = js(p, "id").to_string();
        let w = jf(p, "weight").unwrap_or(0.0);
        out.insert(id, w / total);
    }
    out
}

pub fn channel_weights(prof: &Value) -> BTreeMap<String, f64> {
    let nw = normalized_weights(prof);
    let mut w: BTreeMap<String, f64> = CHANNELS.iter().map(|k| (k.to_string(), 0.0)).collect();
    for p in jarr(prof, "params") {
        let k = js(p, "channel").to_string();
        let v = nw.get(js(p, "id")).copied().unwrap_or(0.0);
        *w.entry(k).or_insert(0.0) += v;
    }
    w
}

/// 按物候阶段解析参数的有效范围；保留原始 JSON 数值类型（int/float 区分影响文案与哈希）。
#[derive(Debug, Clone)]
pub struct EffParam {
    pub lo: Value,
    pub hi: Value,
    pub crit_lo: Value,
    pub crit_hi: Value,
    pub override_stage: Option<String>,
    pub excluded: Option<String>,
}

impl EffParam {
    pub fn lo_f(&self) -> Option<f64> {
        self.lo.as_f64()
    }
    pub fn hi_f(&self) -> Option<f64> {
        self.hi.as_f64()
    }
    pub fn crit_lo_f(&self) -> Option<f64> {
        self.crit_lo.as_f64()
    }
    pub fn crit_hi_f(&self) -> Option<f64> {
        self.crit_hi.as_f64()
    }
}

fn opt_val(p: &Value, k: &str) -> Value {
    match p.get(k) {
        Some(v) if !v.is_null() => v.clone(),
        _ => Value::Null,
    }
}

pub fn resolve_param(p: &Value, stage_code: &str) -> EffParam {
    let excluded_stages = p.get("excluded_stages").and_then(|x| x.as_array()).cloned().unwrap_or_default();
    if excluded_stages.iter().any(|s| s.as_str() == Some(stage_code)) {
        let note = p.get("exclude_note").and_then(|x| x.as_str()).unwrap_or("该物候阶段不适用").to_string();
        return EffParam {
            lo: opt_val(p, "lo"), hi: opt_val(p, "hi"), crit_lo: opt_val(p, "crit_lo"), crit_hi: opt_val(p, "crit_hi"),
            override_stage: None, excluded: Some(note),
        };
    }
    let mut lo = opt_val(p, "lo");
    let mut hi = opt_val(p, "hi");
    let mut crit_lo = opt_val(p, "crit_lo");
    let mut crit_hi = opt_val(p, "crit_hi");
    let mut override_stage = None;
    if let Some(ov) = p.get("stage_overrides").and_then(|x| x.get(stage_code)) {
        if ov.is_object() {
            if let Some(v) = ov.get("lo") {
                lo = v.clone();
            }
            if let Some(v) = ov.get("hi") {
                hi = v.clone();
            }
            if let Some(v) = ov.get("crit_lo") {
                crit_lo = v.clone();
            }
            if let Some(v) = ov.get("crit_hi") {
                crit_hi = v.clone();
            }
            override_stage = Some(stage_code.to_string());
        }
    }
    EffParam { lo, hi, crit_lo, crit_hi, override_stage, excluded: None }
}

#[allow(dead_code)]
pub fn site_fc_vol(prof: &Value) -> f64 {
    jf(jget(prof, "site"), "soil_fc_vol").unwrap_or(0.42)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inheritance_wheat_and_rice() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../profiles");
        // 小麦走继承链后 profile_hash 与 Python/golden 一致
        let wheat = load(&root.join("wheat_zhengzhou.json")).unwrap();
        assert_eq!(
            crate::audit::profile_hash(&wheat),
            "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470"
        );
        // 水稻走继承链：继承到通用动作库，profile_hash 与 Python 对齐
        let rice = load(&root.join("rice_wuhan.json")).unwrap();
        assert_eq!(js(&rice, "crop_name"), "水稻");
        assert_eq!(jarr(&rice, "params").len(), 11);
        assert!(rice.get("action_library").and_then(|v| v.as_object()).map(|m| m.len()).unwrap_or(0) >= 18);
        assert!((raw_weight_total(&rice) - 1.80).abs() < 1e-9);
        assert_eq!(
            crate::audit::profile_hash(&rice),
            "0466f411438b2ad033d9cce19428d3a67e33837ba19d3a1f3fc3fef9a0c27c26"
        );
        // 四维权重与光相 §E.4.2 一致
        let cw = channel_weights(&rice);
        assert!((cw["L"] - 0.306).abs() < 1e-3);
        assert!((cw["C"] - 0.250).abs() < 1e-3);
        assert!((cw["M"] - 0.139).abs() < 1e-3);
        assert!((cw["T"] - 0.306).abs() < 1e-3);
    }

    #[test]
    fn weights_and_stage() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../profiles/wheat_zhengzhou.json");
        let prof = load(&path).unwrap();
        validate(&prof).unwrap();
        assert!((raw_weight_total(&prof) - 1.58).abs() < 1e-9);
        let cw = channel_weights(&prof);
        assert!((cw["L"] - 0.329).abs() < 1e-3);
        assert!((cw["C"] - 0.228).abs() < 1e-3);
        assert!((cw["M"] - 0.127).abs() < 1e-3);
        assert!((cw["T"] - 0.316).abs() < 1e-3);
        assert_eq!(js(stage_for_gdd(&prof, 702.0), "code"), "WT");
        assert_eq!(js(stage_for_gdd(&prof, 2805.0), "code"), "MT");
    }
}
