"""② 预处理：缺测率校验（S0 降级）、时间对齐、单位统一、快照构建。

数据来源：Open-Meteo（公开气象数据）。所有单位在此统一：
- 风速 m/s（接口用 wind_speed_unit=ms 直接取 m/s）
- 短波辐射 W/m² → PAR μmol/m²/s（×0.45×4.57）
- 土壤含水 m³/m³ → 田间持水量百分比（÷ 田间持水率 × 100）
- 辐射日总量 MJ/m²（接口 shortwave_radiation_sum 已是 MJ/m²）
"""

from __future__ import annotations

import datetime as dt
import math
from typing import Any

from .profiles import stage_for_gdd

CORE_VARS = (
    "temperature_2m",
    "relative_humidity_2m",
    "precipitation",
    "wind_speed_10m",
    "shortwave_radiation",
    "soil_moisture_0_to_7cm",
)

MISSING_RATE_LIMIT = 0.20  # QYP-L0-G-13：缺测率上限 20%，超限降级为 S0 判定
CO2_AMBIENT_PPM = 420.0
SHORTWAVE_TO_PAR = 0.45 * 4.57  # W/m² → μmol/m²/s（约 2.0565）


def sat_vapor_pressure_kpa(t_c: float) -> float:
    """Tetens 公式：饱和水汽压 e_s(T)，kPa。"""
    return 0.6108 * math.exp(17.27 * t_c / (t_c + 237.3))


def vpd_kpa(t_c: float, rh_pct: float) -> float:
    es = sat_vapor_pressure_kpa(t_c)
    return max(es - es * rh_pct / 100.0, 0.0)


def par_umol_from_shortwave(sw_wm2: float) -> float:
    return max(sw_wm2, 0.0) * SHORTWAVE_TO_PAR


def day_length_hours(lat_deg: float, date: dt.date) -> float:
    """天文日长（含大气折射修正的常用近似）。"""
    doy = date.timetuple().tm_yday
    decl = math.radians(23.44 * math.sin(2 * math.pi * (284 + doy) / 365.0))
    phi = math.radians(lat_deg)
    x = -math.tan(phi) * math.tan(decl)
    x = max(-1.0, min(1.0, x))
    omega0 = math.acos(x)  # 日落时角（弧度）
    return 24.0 * omega0 / math.pi


def soil_moisture_pct(vol: float, fc_vol: float) -> float:
    return max(vol, 0.0) / fc_vol * 100.0


def sowing_date_for(prof: dict[str, Any], assess_date: dt.date) -> dt.date:
    """播种规则：取 assess_date 之前（含）最近的 sowing_md（默认 10-12）。"""
    mm, dd = (int(x) for x in prof.get("sowing_md", "10-12").split("-"))
    cand = dt.date(assess_date.year, mm, dd)
    if cand > assess_date:
        cand = dt.date(assess_date.year - 1, mm, dd)
    return cand


def _hour_index(times: list[str], date_str: str, hour: int) -> int | None:
    target = f"{date_str}T{hour:02d}:00"
    try:
        return times.index(target)
    except ValueError:
        return None


def _daily_index(times: list[str], date_str: str) -> int | None:
    try:
        return times.index(date_str)
    except ValueError:
        return None


def soil_balance(
    daily: dict[str, list[Any]], prof: dict[str, Any], assess_date: dt.date
) -> tuple[float | None, dict[str, Any]]:
    """土壤水分水平衡模型（FAO-56 日尺度 ET0 + 单层根区水量平衡）；对应 Rust `preprocess::soil_balance`。

    参数在 prof["soil_balance"]（base.json 全局层，S0 初值）。返回 (评估日 vol m³/m³, 摘要)。
    模拟从**播种日**起算（2026-12-18 修复：共用一个 data/raw 时，先于播种日的日值不得计入，
    否则缓存覆盖范围变化会改变 first_day / days_simulated 与 snapshot 哈希）。
    """
    site = prof["site"]
    fc = float(site.get("soil_fc_vol", 0.42))
    cfg = prof.get("soil_balance") or {}
    et0c = cfg.get("et0") or {}
    wc = cfg.get("water") or {}
    rh_pct = float(et0c.get("rh_mean_pct", 60.0))
    u2 = float(et0c.get("u2_ms", 2.0))
    albedo = float(et0c.get("albedo", 0.23))
    gsc = float(et0c.get("g_sc", 0.066))
    rnl_a = float(et0c.get("rnl_a", 0.34))
    rnl_b = float(et0c.get("rnl_b", 0.14))
    init_pct = float(wc.get("init_pct", 70.0))
    wp_frac = float(wc.get("wp_frac", 0.30))
    rd_mm = float(wc.get("root_depth_mm", 150.0))
    kc = float(wc.get("kc", 0.7))
    p_eff = float(wc.get("p_eff", 0.8))
    p_wet_eff = float(wc.get("p_wet_eff", 1.0))

    lat_rad = math.radians(float(site.get("lat", 34.75)))

    def ra_for(day: dt.date) -> float:
        doy = float(day.timetuple().tm_yday)
        dr = 1.0 + 0.033 * math.cos(2.0 * math.pi * doy / 365.0)
        decl = 0.409 * math.sin(2.0 * math.pi * doy / 365.0 - 1.39)
        x = max(-1.0, min(1.0, -math.tan(lat_rad) * math.tan(decl)))
        ws = math.acos(x)
        return (24.0 * 60.0 / math.pi) * 0.0820 * dr * (ws * math.sin(lat_rad) * math.sin(decl) + math.cos(lat_rad) * math.cos(decl) * math.sin(ws))

    times = daily.get("time", [])
    tmax_col = daily.get("temperature_2m_max", [])
    tmin_col = daily.get("temperature_2m_min", [])
    p_col = daily.get("precipitation_sum", [])
    rs_col = daily.get("shortwave_radiation_sum", [])
    idx = None
    for j, t in enumerate(times):
        if t == assess_date.isoformat():
            idx = j
            break
    if idx is None:
        return None, {"status": "no_daily_row", "date": assess_date.isoformat()}
    tx_i = tmax_col[idx] if idx < len(tmax_col) else None
    tn_i = tmin_col[idx] if idx < len(tmin_col) else None
    rs_i = rs_col[idx] if idx < len(rs_col) else None
    if tx_i is None or tn_i is None:
        return None, {"status": "missing_tmax_and_tmin", "date": assess_date.isoformat()}
    if rs_i is None or float(rs_i) <= 0.0:
        return None, {"status": "missing_radiation", "date": assess_date.isoformat()}

    wp = fc * wp_frac
    taw = (fc - wp) * rd_mm  # mm
    dr = (fc - init_pct / 100.0 * fc) * rd_mm
    sow = sowing_date_for(prof, assess_date)
    first_valid = None
    last_valid = None
    for i in range(0, idx + 1):
        try:
            day = dt.date.fromisoformat(times[i])
        except Exception:
            continue
        if day < sow or day > assess_date:
            continue
        tx = tmax_col[i] if i < len(tmax_col) else None
        tn = tmin_col[i] if i < len(tmin_col) else None
        if tx is None or tn is None:
            continue
        tx = float(tx)
        tn = float(tn)
        rsv = rs_col[i] if i < len(rs_col) else None
        rsv = float(rsv) if rsv is not None else 0.0
        if rsv <= 0.0:
            continue
        if first_valid is None:
            first_valid = i
        last_valid = i
        tm = (tx + tn) / 2.0
        es = (0.6108 * math.exp(17.27 * tx / (tx + 237.3)) + 0.6108 * math.exp(17.27 * tn / (tn + 237.3))) / 2.0
        ea = es * rh_pct / 100.0
        es_tm = 0.6108 * math.exp(17.27 * tm / (tm + 237.3))
        slope = 4098.0 * es_tm / (tm + 237.3) ** 2
        rns = (1.0 - albedo) * rsv
        rso_d = (0.75 + 2e-5 * 60.0) * ra_for(day)
        rnl = 4.903e-9 * (((tx + 273.16) ** 4 + (tn + 273.16) ** 4) / 2.0) * (rnl_a - rnl_b * math.sqrt(ea)) * (1.35 * rsv / rso_d - 0.35)
        rn = rns - max(rnl, 0.0)
        et0 = max(0.0, (0.408 * slope * rn + gsc * 900.0 / (tm + 273.3) * u2 * (es - ea)) / (slope + gsc * (1.0 + 0.34 * u2)))
        p_day = p_col[i] if i < len(p_col) and p_col[i] is not None else 0.0
        pe = p_wet_eff * p_day if p_day > 10.0 else p_eff * p_day
        ks = max(0.0, min(1.0, (taw - dr) / taw)) if taw > 0.0 else 0.0
        etc = et0 * kc * ks
        dr = max(0.0, min(taw, dr + etc - pe))
    if first_valid is None:
        return None, {"status": "no_valid_day", "date": assess_date.isoformat()}
    remain = max(taw - dr, 0.0)
    vol = max(fc - dr / rd_mm, 0.0)
    summary = {
        "status": "ok",
        "date": assess_date.isoformat(),
        "method": cfg.get("method", "fao56_single_layer"),
        "model": "fao56_single_layer",
        "taw_mm": taw,
        "dr_mm": dr,
        "water_mm": remain,
        "vol": vol,
        "pct_fc": soil_moisture_pct(vol, fc),
        "days_simulated": (last_valid or 0) - (first_valid or 0) + 1,
        "first_day": times[first_valid] if first_valid is not None else "",
        "last_day": times[last_valid] if last_valid is not None else "",
        "params": {
            "init_pct": init_pct, "wp_frac": wp_frac, "root_depth_mm": rd_mm, "kc": kc,
            "p_eff": p_eff, "p_wet_eff": p_wet_eff, "rh_mean_pct": rh_pct, "u2_ms": u2,
        },
    }
    return vol, summary


def compute_gdd_and_vern(
    daily: dict[str, list[Any]], prof: dict[str, Any], assess_date: dt.date
) -> tuple[float, float, dt.date, int]:
    """播种日 → 评估日的积温 GDD 与春化累积（0–10 ℃）。缺测日跳过。"""
    sow = sowing_date_for(prof, assess_date)
    gdd_cfg = prof["gdd"]
    base, vlo, vhi = gdd_cfg["base"], gdd_cfg["vern_lo"], gdd_cfg["vern_hi"]
    # 2026-12-17 参数标定（§7-3）：GDD 上限截断（缺省 31℃，可被作物包 gdd.tmax_cap 覆盖），超 cap 按 cap 计
    cap = float(gdd_cfg.get("tmax_cap", 31.0))
    times = daily["time"]
    gdd = 0.0
    vern = 0.0
    days = 0
    for i, t in enumerate(times):
        d = dt.date.fromisoformat(t)
        if d < sow or d > assess_date:
            continue
        tm = daily["temperature_2m_mean"][i]
        if tm is None:
            continue
        gdd += max(min(tm, cap) - base, 0.0)
        if vlo <= tm <= vhi:
            vern += tm
        days += 1
    return gdd, vern, sow, days


def build_snapshot(
    daily: dict[str, list[Any]],
    hourly: dict[str, list[Any]],
    prof: dict[str, Any],
    date_str: str,
    hour: int,
    fetched_at: str = "",
    source: str = "",
    realtime: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """把原始接口数据整理成单日评估快照。

    realtime：`engine.realtime.realtime_block(...)` 的溯源块（仅评估日快照传入；
    7 天窗口的历史日不传）。传了才写 snapshot["realtime"]，未传则快照与旧口径逐位一致。
    """
    assess = dt.date.fromisoformat(date_str)
    site = prof["site"]
    times = hourly["time"]
    h_idx = _hour_index(times, date_str, hour)

    def hval(var: str) -> float | None:
        if h_idx is None:
            return None
        v = hourly.get(var, [None] * len(times))[h_idx]
        return None if v is None else float(v)

    # 评估日 24 小时缺失统计（核心变量）
    day_rows = [i for i, t in enumerate(times) if t.startswith(date_str + "T")]
    missing = 0
    expected = 24 * len(CORE_VARS)
    for var in CORE_VARS:
        col = hourly.get(var, [])
        for i in day_rows:
            if i >= len(col) or col[i] is None:
                missing += 1
    missing += max(0, 24 - len(day_rows)) * len(CORE_VARS)
    missing_rate = missing / expected if expected else 1.0
    degraded_s0 = missing_rate > MISSING_RATE_LIMIT

    # 日值
    d_idx = _daily_index(daily["time"], date_str)
    if d_idx is None:
        raise ValueError(f"日值数据中找不到 {date_str}")
    d = {k: (None if v[d_idx] is None else float(v[d_idx])) for k, v in daily.items() if k != "time"}

    # 日平均 RH / 日最高 RH / 日均土壤含水 / 峰值辐射（由小时值计算）
    def day_col(var: str) -> list[float]:
        col = hourly.get(var, [])
        return [float(col[i]) for i in day_rows if i < len(col) and col[i] is not None]

    rh_vals = day_col("relative_humidity_2m")
    rh_mean = sum(rh_vals) / len(rh_vals) if rh_vals else None
    rh_max = max(rh_vals) if rh_vals else None
    sm_vals = day_col("soil_moisture_0_to_7cm")
    sm_day = sum(sm_vals) / len(sm_vals) if sm_vals else None
    sw_vals = day_col("shortwave_radiation")
    sw_peak = max(sw_vals) if sw_vals else None
    uv_vals = day_col("uv_index")
    uv_max = max(uv_vals) if uv_vals else None

    t_air = hval("temperature_2m")
    rh = hval("relative_humidity_2m")
    precip_h = hval("precipitation")
    wind_ms = hval("wind_speed_10m")
    sw = hval("shortwave_radiation")
    diffuse = hval("diffuse_radiation")
    uv = hval("uv_index")

    gdd, vern, sow, gdays = compute_gdd_and_vern(daily, prof, assess)
    stage = stage_for_gdd(prof, gdd)
    lai = stage["lai"]
    k_lai = prof["drivers"]["electric"]["k_lai"]
    canopy = 100.0 * (1.0 - math.exp(-k_lai * lai))
    fc = site.get("soil_fc_vol", 0.42)
    sm_cfg = site.get("soil_moisture", {})
    sm_source = sm_cfg.get("source", "era5_0_7cm")
    sm_proxy = bool(sm_cfg.get("proxy", True))
    # 土壤水分换源（03 §10）：site.soil_moisture.source == "soil_balance" 时走水平衡模型；否则沿用 ERA5 代理
    wb_summary = None
    if sm_source == "soil_balance":
        sm_vol, wb_summary = soil_balance(daily, prof, assess)
        sm_day_out = sm_day if sm_day is not None else sm_vol
    else:
        sm_vol = hval("soil_moisture_0_to_7cm")
        sm_day_out = sm_day if sm_day is not None else sm_vol

    notes: list[str] = []
    if t_air is None or rh is None:
        notes.append("评估时刻气温/湿度缺测")
    if uv is None:
        notes.append("UV 指数缺测，电象 UV 项按 0 计")
    if sm_vol is None:
        notes.append("水平衡模型无法计算土壤含水（缺日值温度/辐射）" if sm_source == "soil_balance" else "土壤含水缺测")
    if precip_h is None:
        precip_h = 0.0
    if sw is None:
        sw = 0.0

    snap: dict[str, Any] = {
        "site_id": site["id"],
        "site_name": site["name"],
        "region_code": site.get("region_code", "000"),
        "lat": site["lat"],
        "lon": site["lon"],
        "date": date_str,
        "hour": hour,
        "assess_time": f"{date_str} {hour:02d}:00",
        # 日值
        "t_max": d["temperature_2m_max"],
        "t_min": d["temperature_2m_min"],
        "t_mean": d["temperature_2m_mean"],
        "rh_mean": rh_mean,
        "rh_max": rh_max,
        "precip_sum": d["precipitation_sum"],
        "wind_max": d["wind_speed_10m_max"],
        "radiation_sum_mj": d["shortwave_radiation_sum"],
        "soil_moisture_vol_day": sm_day_out,
        "par_peak_umol": par_umol_from_shortwave(sw_peak) if sw_peak is not None else None,
        "uv_max": uv_max,
        # 评估时刻小时值
        "t_air": t_air,
        "rh": rh,
        "precip_h": precip_h,
        "wind_ms": wind_ms,
        "shortwave_wm2": sw,
        "diffuse_wm2": diffuse,
        "soil_moisture_vol": sm_vol,
        "uv_index": uv,
        # 派生量
        "par_umol": par_umol_from_shortwave(sw),
        "vpd_kpa": vpd_kpa(t_air, rh) if (t_air is not None and rh is not None) else None,
        "day_length_h": day_length_hours(site["lat"], assess),
        "soil_moisture_pct": soil_moisture_pct(sm_vol, fc) if sm_vol is not None else None,
        "soil_moisture_source": sm_source,
        "soil_moisture_proxy": sm_proxy,
        "soil_balance": wb_summary,
        "data_flags": (["SOIL_MOISTURE_PROXY"] if sm_proxy else []),
        "canopy_interception_pct": canopy,
        "co2_ppm": CO2_AMBIENT_PPM,
        "gdd_cum": gdd,
        "vern_cdd": vern,
        "sowing_date": sow.isoformat(),
        "days_since_sowing": gdays,
        "stage_code": stage["code"],
        "stage_name": stage["name"],
        "gx_stage": stage["gx_stage"],
        "gx_stage_name": stage["gx_stage_name"],
        "lai": lai,
        # 数据质量
        "missing_rate": missing_rate,
        "missing_hours_expected": expected,
        "missing_cells": missing,
        "degraded_s0": degraded_s0,
        "data_quality": "S0（缺测率超限，降级）" if degraded_s0 else "正常",
        "notes": notes,
        "source": source,
        "fetched_at": fetched_at,
    }
    if realtime is not None:
        snap["realtime"] = realtime
    return snap
