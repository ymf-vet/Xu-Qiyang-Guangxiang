"""① 气阳输入：四象驱动算子（风/雨/雷/电）+ 气候分位 + 阈值触发判级。

公式出处：《徐农分气阳》§3.3 四象驱动算子；分位阈值 §I.4.1；源文阈值 §I.4.2（S1）；
复合触发 §3.4。所有公式均为确定性纯函数，每一项都输出分项拆解，便于解释与复算。
"""

from __future__ import annotations

import bisect
import math
from typing import Any

from .preprocess import sat_vapor_pressure_kpa

XIANG = ("wind", "rain", "thunder", "electric")
XIANG_CN = {"wind": "风象", "rain": "雨象", "thunder": "雷象", "electric": "电象"}
XIANG_UNIT = {"wind": "驱动值", "rain": "驱动值", "thunder": "驱动值", "electric": "驱动值"}


def compute_drivers(inp: dict[str, Any], prof: dict[str, Any]) -> dict[str, dict[str, Any]]:
    """四象驱动算子。inp 需含：t_max,t_min,t_mean,rh_mean,rh_max,precip_sum,wind_max,
    soil_moisture_vol_day,par_peak_umol,uv_max,stage_code,lai。
    """
    cfg = prof["drivers"]
    stage = inp["stage_code"]
    lai = inp["lai"]
    out: dict[str, dict[str, Any]] = {}

    # ---------------- 风象 §3.3.1 ----------------
    w = cfg["wind"]
    es = sat_vapor_pressure_kpa(inp["t_mean"])
    ea = es * (inp["rh_mean"] or 0.0) / 100.0
    vpd = max(es - ea, 0.0)
    u = inp["wind_max"] or 0.0
    d_c = (w["ca_ppm"] - w["ci_ppm"]) / 1000.0
    t_trans = w["c_trans"] * u * vpd
    t_gas = w["c_gas"] * u * d_c
    t_mech = -w["c_mech"] * max(u - w["u_crit"], 0.0) ** 2
    out["wind"] = {
        "value": t_trans + t_gas + t_mech,
        "inputs": {"u(m/s)": u, "VPD(kPa)": vpd, "ΔC(‰)": d_c, "u_crit(m/s)": w["u_crit"]},
        "terms": [
            {"name": "蒸腾驱动 c_trans·u·(es−ea)", "value": t_trans},
            {"name": "CO₂ 补充 c_gas·u·(Ca−Ci)", "value": t_gas},
            {"name": "机械损伤 −c_mech·max(u−u_crit,0)²", "value": t_mech},
        ],
    }

    # ---------------- 雨象 §3.3.2 ----------------
    r = cfg["rain"]
    p_h = (inp["precip_sum"] or 0.0) / 24.0  # 日均降水强度 mm/h
    w_soil = inp["soil_moisture_vol_day"] if inp.get("soil_moisture_vol_day") is not None else prof["site"]["soil_fc_vol"]
    w_fc = prof["site"]["soil_fc_vol"]
    phi_rain = (inp["rh_max"] or 0.0) / 100.0
    t_infil = r["c_infil"] * p_h * r["I_soil"]
    t_waterlog = -r["c_waterlog"] * max(w_soil - w_fc, 0.0)
    t_nutri = r["c_nutri"] * p_h * r["N_soil"]
    disease_on = 1.0 if phi_rain > r["theta_rain"] else 0.0
    t_disease = -r["c_disease"] * disease_on * r["P_pathogen"]
    out["rain"] = {
        "value": t_infil + t_waterlog + t_nutri + t_disease,
        "inputs": {
            "P(t)(mm/h)": p_h, "P_day(mm)": inp["precip_sum"] or 0.0,
            "W_soil(m³/m³)": w_soil, "W_fc(m³/m³)": w_fc,
            "RH_max(%)": inp["rh_max"], "θ_rain": r["theta_rain"],
        },
        "terms": [
            {"name": "水分补给 c_infil·P·I_soil", "value": t_infil},
            {"name": "涝渍胁迫 −c_waterlog·max(W_soil−W_fc,0)", "value": t_waterlog},
            {"name": "养分溶解 c_nutri·P·N_soil", "value": t_nutri},
            {"name": "湿度诱发病害 −c_disease·H(Φ_rain−θ_rain)·P_pathogen", "value": t_disease},
        ],
    }

    # ---------------- 雷象 §3.3.3 ----------------
    th = cfg["thunder"]
    crit = th["stage_crit"][stage]
    t_air_hot = inp["t_max"] if inp["t_max"] is not None else 0.0
    t_air_cold = inp["t_min"] if inp["t_min"] is not None else 0.0
    t_heat = -th["c_heat"] * max(t_air_hot - crit["t_heat"], 0.0)
    t_cold = -th["c_cold"] * max(crit["t_low"] - t_air_cold, 0.0)
    t_nfix = th["c_Nfix"] * th["L_lightning"] * th["delta_NOx"]
    out["thunder"] = {
        "value": t_heat + t_cold + t_nfix,
        "inputs": {
            "T_max(℃)": inp["t_max"], "T_min(℃)": inp["t_min"],
            "T_crit(℃)": crit["t_heat"], "T_crit,low(℃)": crit["t_low"],
            "L_lightning": th["L_lightning"],
        },
        "terms": [
            {"name": "热害 −c_heat·H(T−T_crit)·(T−T_crit)", "value": t_heat},
            {"name": "冷害 −c_cold·H(T_crit,low−T)·(T_crit,low−T)", "value": t_cold},
            {"name": "雷暴固氮 c_Nfix·L_lightning·δ_NOx（无闪电数据，按 0）", "value": t_nfix},
        ],
    }

    # ---------------- 电象 §3.3.4 ----------------
    e = cfg["electric"]
    k_lai = e["k_lai"]
    f_lai = 1.0 - math.exp(-k_lai * lai)
    par_peak = inp.get("par_peak_umol")
    if par_peak is None:
        par_peak = (inp.get("par_umol") or 0.0)
    t_photo = e["c_photo"] * (par_peak / 1000.0) * f_lai
    t_gdd = e["c_GDD"] * max((inp["t_mean"] or 0.0) - e["t_base"], 0.0)
    uv = inp.get("uv_max")
    uv_excess = max(uv - e["uv_threshold"], 0.0) if uv is not None else 0.0
    t_uv = -e["c_UV"] * uv_excess
    t_dif = e["c_DIF"] * ((inp["t_max"] or 0.0) - (inp["t_min"] or 0.0))
    out["electric"] = {
        "value": t_photo + t_gdd + t_uv + t_dif,
        "inputs": {
            "PAR_peak(μmol/m²/s)": par_peak, "f_LAI": f_lai, "LAI": lai,
            "T_mean(℃)": inp["t_mean"], "T_base(℃)": e["t_base"],
            "UV_max": uv, "T_day−T_night(℃)": (inp["t_max"] or 0.0) - (inp["t_min"] or 0.0),
        },
        "terms": [
            {"name": "光合驱动 c_photo·PAR·f_LAI", "value": t_photo},
            {"name": "积温累积 c_GDD·max(T_mean−T_base,0)", "value": t_gdd},
            {"name": "紫外损伤 −c_UV·UV_excess", "value": t_uv},
            {"name": "温差品质 c_DIF·(T_day−T_night)", "value": t_dif},
        ],
    }
    return out


# ---------------------------------------------------------------------------
# 气候分位（P75 / P90 / P97）
# ---------------------------------------------------------------------------

def _quantile(sorted_vals: list[float], p: float) -> float:
    if not sorted_vals:
        return float("nan")
    if len(sorted_vals) == 1:
        return sorted_vals[0]
    pos = (len(sorted_vals) - 1) * p / 100.0
    lo = int(math.floor(pos))
    hi = int(math.ceil(pos))
    if lo == hi:
        return sorted_vals[lo]
    return sorted_vals[lo] + (sorted_vals[hi] - sorted_vals[lo]) * (pos - lo)


def stress_metric(xiang: str, driver_value: float) -> float:
    """用于分位排序的“应激强度”：雷象取 −D（负值越大越应激），其余取驱动值本身。"""
    return -driver_value if xiang == "thunder" else driver_value


def compute_climatology(
    clim_raw: list[dict[str, Any]], prof: dict[str, Any], stage_code: str, lai: float
) -> dict[str, Any]:
    """把逐年的气候窗口原始数据（daily+hourly）折算成四象驱动样本分布。

    同一天气窗口内各年统一按评估日的物候阶段计算（保证与当日同口径）。
    """
    samples: dict[str, list[float]] = {x: [] for x in XIANG}
    for year_raw in clim_raw:
        daily = year_raw["daily"]
        hourly = year_raw["hourly"]
        times = hourly["time"]
        by_date: dict[str, list[int]] = {}
        for i, t in enumerate(times):
            by_date.setdefault(t[:10], []).append(i)
        for di, date_str in enumerate(daily["time"]):
            idxs = by_date.get(date_str, [])
            if not idxs:
                continue

            def col(var: str) -> list[float]:
                c = hourly.get(var, [])
                return [float(c[i]) for i in idxs if i < len(c) and c[i] is not None]

            rh = col("relative_humidity_2m")
            sm = col("soil_moisture_0_to_7cm")
            sw = col("shortwave_radiation")
            uv = col("uv_index")
            if not rh or not sw:
                continue
            inp = {
                "t_max": daily["temperature_2m_max"][di],
                "t_min": daily["temperature_2m_min"][di],
                "t_mean": daily["temperature_2m_mean"][di],
                "rh_mean": sum(rh) / len(rh),
                "rh_max": max(rh),
                "precip_sum": daily["precipitation_sum"][di],
                "wind_max": daily["wind_speed_10m_max"][di],
                "soil_moisture_vol_day": (sum(sm) / len(sm)) if sm else prof["site"]["soil_fc_vol"],
                "par_peak_umol": max(sw) * 0.45 * 4.57,
                "uv_max": max(uv) if uv else None,
                "stage_code": stage_code,
                "lai": lai,
            }
            if any(inp[k] is None for k in ("t_max", "t_min", "t_mean", "precip_sum", "wind_max")):
                continue
            d = compute_drivers(inp, prof)
            for x in XIANG:
                samples[x].append(stress_metric(x, d[x]["value"]))
    return {"samples": samples, "n_days": len(next(iter(samples.values())))}


def quantiles_of(samples: dict[str, list[float]], cfg: dict[str, Any]) -> dict[str, dict[str, float]]:
    out = {}
    for x in samples:
        s = sorted(samples[x])
        out[x] = {
            "p50": _quantile(s, 50),
            "p75": _quantile(s, cfg["p75"]),
            "p90": _quantile(s, cfg["p90"]),
            "p97": _quantile(s, cfg["p97"]),
            "n": len(s),
        }
    return out


def percentile_rank(sorted_samples: list[float], value: float) -> float:
    """value 在样本中的分位（0–100，小于 value 的样本占比）。"""
    if not sorted_samples:
        return 0.0
    return 100.0 * bisect.bisect_left(sorted_samples, value) / len(sorted_samples)


def alert_from_quantile(pct: float, cfg: dict[str, Any]) -> int:
    """气阳 §I.4.1：<P75→0；P75–P90→1；P90–P97→2；>P97→3。"""
    if pct < cfg["p75"]:
        return 0
    if pct < cfg["p90"]:
        return 1
    if pct < cfg["p97"]:
        return 2
    return 3


def threshold_alert(
    xiang: str, inp: dict[str, Any], prof: dict[str, Any]
) -> tuple[int, str]:
    """源文阈值（气阳 §I.4.2 S1）：超胁迫→2，超致死→3。返回 (等级, 原因)。"""
    th = prof["thresholds_by_stage"][inp["stage_code"]]
    level, reason = 0, ""
    if xiang == "wind":
        stress, lethal = th["wind"]
        u = inp.get("wind_max") or 0.0
        if u >= lethal:
            level, reason = 3, f"风速 {u:.1f} m/s ≥ 致死阈值 {lethal} m/s"
        elif u >= stress:
            level, reason = 2, f"风速 {u:.1f} m/s ≥ 胁迫阈值 {stress} m/s"
    elif xiang == "rain":
        stress, lethal = th["precip_day"]
        p = inp.get("precip_sum") or 0.0
        if p >= lethal:
            level, reason = 3, f"日降水 {p:.1f} mm ≥ 致死阈值 {lethal} mm"
        elif p >= stress:
            level, reason = 2, f"日降水 {p:.1f} mm ≥ 胁迫阈值 {stress} mm"
    elif xiang == "thunder":
        lo_s, lo_l = th["t_low"]
        hi_s, hi_l = th["t_high"]
        tmin, tmean = inp.get("t_min"), inp.get("t_mean")
        if tmin is not None and tmin <= lo_l:
            level, reason = 3, f"最低气温 {tmin:.1f}℃ ≤ 致死低温 {lo_l}℃"
        elif tmin is not None and tmin <= lo_s:
            level, reason = 2, f"最低气温 {tmin:.1f}℃ ≤ 胁迫低温 {lo_s}℃"
        if tmean is not None and tmean >= hi_l:
            if level < 3:
                level, reason = 3, f"日均温 {tmean:.1f}℃ ≥ 致死高温 {hi_l}℃"
        elif tmean is not None and tmean >= hi_s:
            if level < 2:
                level, reason = 2, f"日均温 {tmean:.1f}℃ ≥ 胁迫高温 {hi_s}℃"
    return level, reason


def compound_today(
    pct: dict[str, float], inp: dict[str, Any], prof: dict[str, Any]
) -> list[dict[str, str]]:
    """§3.4 复合触发（小麦版适配）。"""
    cfg = prof["compound"]
    th = prof["thresholds_by_stage"][inp["stage_code"]]
    found: list[dict[str, str]] = []
    c = cfg["dry_hot_wind"]
    if pct["electric"] >= c["electric_pct"] and pct["rain"] <= c["rain_pct"] and (inp.get("t_max") or 0) >= c["t_max"]:
        found.append({"id": "dry_hot_wind", "name": c["name"]})
    c = cfg["storm_convection"]
    if pct["rain"] >= c["rain_pct"] and pct["thunder"] >= c["thunder_pct"]:
        found.append({"id": "storm_convection", "name": c["name"]})
    c = cfg["cold_wave_wind"]
    if pct["wind"] >= c["wind_pct"] and inp.get("t_min") is not None and inp["t_min"] <= th["t_low"][0]:
        found.append({"id": "cold_wave_wind", "name": c["name"]})
    c = cfg["severe_convection_heat"]
    if pct["thunder"] >= c["thunder_pct"] and pct["electric"] >= c["electric_pct"]:
        found.append({"id": "severe_convection_heat", "name": c["name"]})
    return found


def evaluate_drivers(
    snap: dict[str, Any],
    prof: dict[str, Any],
    clim_sorted: dict[str, list[float]] | None = None,
    prev_compound_ids: set[str] | None = None,
    n_pos: dict[str, int] | None = None,
    min_pos_samples: int = 10,
) -> dict[str, Any]:
    """完整驱动层评估：四象驱动值 + 分位 + 分位判级 + 阈值判级 + 复合触发（含持续 2 周期）。

    分位口径：对零膨胀的象（旱季雨象/雷象），分位在“有驱动日”（样本 > 0）内计算；
    无驱动日分位记 0；有驱动日样本 < min_pos_samples 时该象不启用分位判级，只用阈值判级。
    """
    dcfg = prof["drivers"]
    qcfg = dcfg["quantile_alert"]
    drivers = compute_drivers(snap, prof)

    per: dict[str, Any] = {}
    pct_map: dict[str, float] = {}
    for x in XIANG:
        val = drivers[x]["value"]
        metric = stress_metric(x, val)
        pct = 0.0
        quantile_enabled = False
        if clim_sorted and clim_sorted.get(x):
            np_ = (n_pos or {}).get(x, len(clim_sorted[x]))
            if metric > 0 and np_ >= min_pos_samples:
                pct = percentile_rank(clim_sorted[x], metric)
                quantile_enabled = True
        pct_map[x] = pct
        aq = alert_from_quantile(pct, qcfg) if quantile_enabled else 0
        at, reason = threshold_alert(x, snap, prof)
        per[x] = {
            "value": val,
            "metric": metric,
            "pct": pct,
            "quantile_enabled": quantile_enabled,
            "alert_quantile": aq,
            "alert_threshold": at,
            "alert": max(aq, at),
            "reason": reason,
            "terms": drivers[x]["terms"],
            "inputs": drivers[x]["inputs"],
        }

    base = max(p["alert"] for p in per.values())
    combo = compound_today(pct_map, snap, prof)
    combo_ids = {c["id"] for c in combo}
    sustained = sorted(combo_ids & (prev_compound_ids or set()))
    bonus = dcfg.get("compound_bonus", 1) if sustained else 0
    alert_d = min(dcfg.get("alert_cap", 3), base + bonus)

    # 主导象：有预警者优先（等级→分位）；全为 0 级时看绝对驱动强度
    def dom_key(x: str) -> tuple[float, float, float]:
        p = per[x]
        if p["alert"] > 0:
            return (p["alert"], p["pct"], abs(p["metric"]))
        return (0.0, 0.0, abs(p["metric"]))

    dominant = max(XIANG, key=dom_key)
    return {
        "xiang": per,
        "dominant": dominant,
        "dominant_cn": XIANG_CN[dominant],
        "alert_base": base,
        "compound_today": combo,
        "compound_ids_today": sorted(combo_ids),
        "compound_sustained": sustained,
        "compound_bonus": bonus,
        "alert_qi_yang": alert_d,  # 2026-12-17 改名（原 alert_d；保留旧键 alias）
        "alert_d": alert_d,
        "climatology_n": len(clim_sorted["wind"]) if clim_sorted and clim_sorted.get("wind") else 0,
    }
