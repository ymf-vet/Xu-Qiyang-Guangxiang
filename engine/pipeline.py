"""链路编排：把 ①→②→③→④ 串起来；支持单日评估与多日窗口（滞回/复合持续状态跨日传递）。"""

from __future__ import annotations

import datetime as dt
from typing import Any

from .audit import record_audit
from .decide import decide
from .drivers import XIANG, XIANG_CN, compute_climatology, evaluate_drivers, quantiles_of
from .gxi import evaluate_gxi
from .preprocess import build_snapshot, compute_gdd_and_vern, stage_for_gdd
from .realtime import overlay_current, pick_current, realtime_block


MIN_POS_SAMPLES = 10


def prepare_climatology(profile: dict[str, Any], clim_raw: list[dict[str, Any]], assess_snap: dict[str, Any]) -> dict[str, Any]:
    """气候窗口 → 四象驱动样本 → 正样本排序数组 + P75/P90/P97（按评估日物候阶段同口径计算）。

    对零膨胀的象（如旱季的雨象/雷象）：分位在“有驱动日”（样本 > 0）内计算，
    有驱动日样本 < MIN_POS_SAMPLES 时该象不启用分位判级（只用阈值判级）。
    """
    clim = compute_climatology(clim_raw, profile, assess_snap["stage_code"], assess_snap["lai"])
    samples = clim["samples"]
    qcfg = profile["drivers"]["quantile_alert"]
    sorted_pos: dict[str, list[float]] = {}
    n_pos: dict[str, int] = {}
    quantiles: dict[str, Any] = {}
    for x in XIANG:
        pos = sorted(v for v in samples[x] if v > 0)
        sorted_pos[x] = pos
        n_pos[x] = len(pos)
        if len(pos) >= MIN_POS_SAMPLES:
            q = quantiles_of({x: pos}, qcfg)[x]
            q["basis"] = "positive"
            q["n_pos"] = len(pos)
            q["n_all"] = len(samples[x])
        else:
            q = quantiles_of({x: samples[x]}, qcfg)[x]
            q["basis"] = "all"
            q["n_pos"] = len(pos)
            q["n_all"] = len(samples[x])
        quantiles[x] = q
    return {"sorted_pos": sorted_pos, "n_pos": n_pos, "quantiles": quantiles, "n_days": clim["n_days"]}


def run_day(
    profile: dict[str, Any],
    daily: dict[str, list[Any]],
    hourly: dict[str, list[Any]],
    clim_sorted: dict[str, list[float]],
    date_str: str,
    hour: int,
    state: dict[str, Any] | None = None,
    fetched_at: str = "",
    source: str = "",
    n_pos: dict[str, int] | None = None,
    realtime: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], dict[str, Any]]:
    snap = build_snapshot(daily, hourly, profile, date_str, hour, fetched_at, source, realtime=realtime)
    prev_combo = set(state.get("compound_ids", [])) if state else None
    drv = evaluate_drivers(snap, profile, clim_sorted, prev_compound_ids=prev_combo, n_pos=n_pos, min_pos_samples=MIN_POS_SAMPLES)
    gxi = evaluate_gxi(snap, profile)
    decision, new_state = decide(snap, profile, gxi, drv, state)
    result = {"date": date_str, "hour": hour, "snapshot": snap, "drivers": drv, "gxi": gxi, "decision": decision}
    return result, new_state


def run_window(
    profile: dict[str, Any],
    data: dict[str, Any],
    assess_date: dt.date,
    hour: int = 13,
    window_days: int = 7,
    realtime: bool | None = None,
) -> dict[str, Any]:
    """多日窗口评估。realtime=True 时把 data["current"] 覆盖进评估时刻小时槽（缺省：data 带 current 即启用）。

    realtime=False 强制不覆盖（golden/离线复算走纯历史小时值）。覆盖只作用于小时槽，
    日值 / 7 天窗口 / 水平衡保持原样；对外层影响仅 snapshot["realtime"] + 小时槽观测值。
    """
    daily = data["daily"]
    hourly = data["hourly"]
    if realtime is None:
        realtime = "current" in data and isinstance(data.get("current"), dict) and bool(data["current"].get("time"))
    rt_block: dict[str, Any] | None = None
    if realtime:
        cur = pick_current(data)
        if cur is not None:
            hourly = overlay_current(hourly, cur)
            rt_block = realtime_block(cur)

    # 先用评估日的快照确定物候阶段，再算气候分位（同口径）
    assess_str = assess_date.isoformat()
    assess_snap = build_snapshot(daily, hourly, profile, assess_str, hour, data.get("fetched_at", ""), "Open-Meteo", realtime=rt_block)
    clim = prepare_climatology(profile, data["clim_raw"], assess_snap)

    state: dict[str, Any] = {}
    window: list[dict[str, Any]] = []
    last_result: dict[str, Any] | None = None
    for offset in range(window_days - 1, -1, -1):
        d = assess_date - dt.timedelta(days=offset)
        ds = d.isoformat()
        res, state = run_day(
            profile, daily, hourly, clim["sorted_pos"], ds, hour, state=state,
            fetched_at=data.get("fetched_at", ""), source="Open-Meteo（公开气象数据）",
            n_pos=clim["n_pos"],
            realtime=rt_block if (rt_block is not None and ds == assess_str) else None,
        )
        window.append({
            "date": ds,
            "gxi": res["gxi"]["gxi"],
            "alert": res["decision"]["alert"],
            "raw_alert": res["decision"]["raw_alert"],
            "alert_gxi": res["gxi"]["alert_gxi"],
            "alert_qi_yang": res["drivers"]["alert_d"],  # 2026-12-17 改名（保留 alert_d 旧键 alias）
            "alert_d": res["drivers"]["alert_d"],
            "dominant": res["drivers"]["dominant"],
            "stage": res["snapshot"]["stage_name"],
            # 2026-12-18：逐日四象分位摘要（热力图用；window 不进快照/决策哈希，不影响 golden）
            "xiang": {
                x: {
                    "pct": res["drivers"]["xiang"][x]["pct"],
                    "alert": res["drivers"]["xiang"][x]["alert"],
                    "quantile_enabled": res["drivers"]["xiang"][x]["quantile_enabled"],
                }
                for x in ("wind", "rain", "thunder", "electric")
            },
        })
        last_result = res

    assert last_result is not None
    result = dict(last_result)
    result["window"] = window
    result["climatology"] = {"quantiles": clim["quantiles"], "n_days": clim["n_days"], "years": "2016–2025", "half_window_days": 15}
    result["profile"] = {
        "pack_id": profile["pack_id"],
        "version": profile["version"],
        "status": profile["status"],
        "crop_name": profile["crop_name"],
        "variety": profile["variety"],
        "site": profile["site"],
        "sowing_md": profile["sowing_md"],
        "rho": profile["gxi"]["rho"],
        "persistence": profile["drivers"]["compound_persistence"],
    }
    result["meta"] = {
        "engine": "xu-qiyang-guangxiang v0.1.0",
        "generated_at": dt.datetime.now().isoformat(timespec="seconds"),
        "fetched_at": data.get("fetched_at", ""),
        "sources": data.get("sources", []),
        "source_name": "Open-Meteo（公开气象数据）",
        "window_days": window_days,
        "assess_hour": hour,
        "realtime": bool(rt_block is not None),
    }
    if rt_block is not None:
        from .realtime import obs_age_s, is_stale
        cur0 = pick_current(data) or {}
        result["meta"]["realtime"] = {
            "obs_time": rt_block["obs_time"],
            "age_s": obs_age_s(cur0),
            "stale": is_stale(cur0),
            "note": "观测滞后为接收时刻信息，不进快照哈希",
        }
    result["audit"] = record_audit(result, profile)
    # 2026-12-18：特化模块派生视图（华术/药疗）；不进 snapshot/decision/audit 哈希，失败不影响主链
    try:
        from .specialize import build_specialize
        result["specialize"] = build_specialize(result, profile)
    except Exception:
        pass
    return result
