# -*- coding: utf-8 -*-
"""实时观测接入（2026-12-18）：Open-Meteo `current`（15 分钟粒度）→ 评估时刻小时槽。

设计约束（03 §5）：
- 数据时间仍是「证据」：`current.time` 是观测时刻（当地时区，如 2026-12-18T10:30），
  评估日/评估时刻由它决定，而不是由墙钟猜。
- 只覆盖评估时刻所在小时槽的「小时值」（t_air / rh / precip_h / wind_ms /
  sw / diffuse / uv），日值（T_max/T_min/降水日合计等）与 7 天窗口保持原样；
  水平衡土壤含水（soil_balance）不用 ERA5 表层代理，不被 current 覆盖。
- 快照写入 `realtime` 溯源块（obs_time / date / hour / fields），参与哈希、离线可复算；
  观测滞后（age_s / stale）属于「接收时刻」信息，只写 meta，不进快照哈希。
  未启用实时时快照不出现该键，golden 四哈希不变。
"""

from __future__ import annotations

import datetime as dt
from typing import Any

# current 字段 → 小时值字段（与 HOURLY_VARS 同名）
CURRENT_FIELDS = (
    "temperature_2m", "relative_humidity_2m", "precipitation", "wind_speed_10m",
    "shortwave_radiation", "diffuse_radiation", "soil_moisture_0_to_7cm", "uv_index",
)
STALE_AFTER_S = 90 * 60  # 观测时刻滞后当前时间超过 90 分钟 → stale


def pick_current(data: dict[str, Any] | None) -> dict[str, Any] | None:
    """从 ensure_data 返回的数据里取 current 观测块（无则 None）。"""
    cur = data.get("current") if isinstance(data, dict) else None
    if isinstance(cur, dict) and cur.get("time"):
        return cur
    return None


def obs_slot(current: dict[str, Any]) -> tuple[str, int] | None:
    """current.time（如 2026-12-18T10:30）→ (评估日 YYYY-MM-DD, 评估小时 10)。"""
    t = str(current.get("time") or "")
    if len(t) < 13 or "T" not in t:
        return None
    try:
        date_s, hh = t.split("T", 1)
        hour = int(hh[:2])
        dt.date.fromisoformat(date_s)
    except Exception:  # noqa: BLE001
        return None
    return date_s, hour


def _parse_local(s: str) -> dt.datetime | None:
    try:
        return dt.datetime.fromisoformat(str(s))
    except Exception:  # noqa: BLE001
        return None


def obs_age_s(current: dict[str, Any], now_utc: dt.datetime | None = None) -> int | None:
    """观测时刻到当前 UTC 的滞后秒数。

    观测时刻是站点本地时区（current.time）；用 current["_utc_offset_s"]（Open-Meteo 响应
    utc_offset_seconds）折算到 UTC 再与 now_utc 相减，跨时区/夏令时城市也准确。
    """
    t = _parse_local(str(current.get("time") or ""))
    if t is None:
        return None
    try:
        off = int(current.get("_utc_offset_s") or 0)
    except Exception:  # noqa: BLE001
        off = 0
    obs_utc = t - dt.timedelta(seconds=off)
    ref = now_utc or dt.datetime.utcnow()
    return int((ref - obs_utc).total_seconds())


def is_stale(current: dict[str, Any], now_utc: dt.datetime | None = None, limit_s: int = STALE_AFTER_S) -> bool:
    age = obs_age_s(current, now_utc)
    return age is not None and age > limit_s


def precip_hourly_mm(current: dict[str, Any]) -> float | None:
    """`current.precipitation` 是「前一个 interval（默认 15 分钟）」的降水量，折算为 mm/h。"""
    v = current.get("precipitation")
    if v is None:
        return None
    iv = current.get("interval") or 900
    try:
        return float(v) * 3600.0 / float(iv)
    except Exception:  # noqa: BLE001
        return float(v)


def overlay_current(hourly: dict[str, Any], current: dict[str, Any]) -> dict[str, Any]:
    """把 current 的观测值覆盖进评估时刻所在小时槽，返回新的 hourly（不改入参）。

    槽位缺失时按时间序插入一行（time 用整点 HH:00）；仅覆盖 current 中非空的字段。
    """
    slot = obs_slot(current)
    if slot is None:
        return hourly
    date_s, hour = slot
    base_time = f"{date_s}T{hour:02d}:00"
    times = list(hourly.get("time") or [])
    keys = [k for k in hourly if k != "time" and isinstance(hourly[k], list)]
    out: dict[str, Any] = {k: list(hourly[k]) for k in keys}
    out["time"] = times
    idx = times.index(base_time) if base_time in times else None
    if idx is None:
        pos = len(times)
        for i, t in enumerate(times):
            if str(t) > base_time:
                pos = i
                break
        for k in keys:
            out[k].insert(pos, None)
        times.insert(pos, base_time)
        idx = pos
    for f in CURRENT_FIELDS:
        v = current.get(f)
        if v is None:
            continue
        if f not in out:
            out[f] = [None] * len(times)
        out[f][idx] = precip_hourly_mm(current) if f == "precipitation" else float(v)
    return out


def realtime_block(current: dict[str, Any], source: str = "open-meteo-current") -> dict[str, Any]:
    """写入 snapshot.realtime 的溯源块（确定性：只含观测时刻与字段，不含接收时刻年龄）。"""
    slot = obs_slot(current) or ("", 0)
    fields = [f for f in CURRENT_FIELDS if current.get(f) is not None]
    return {
        "source": source,
        "obs_time": str(current.get("time") or ""),
        "interval_s": int(current.get("interval") or 900),
        "date": slot[0],
        "hour": slot[1],
        "utc_offset_s": int(current.get("_utc_offset_s") or 0),
        "fields": fields,
        "note": "Open-Meteo current（15 分钟粒度）覆盖评估时刻小时槽；日值/7 天窗口/水平衡不由此覆盖；precipitation 已按 interval 折算为 mm/h",
    }
