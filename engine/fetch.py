"""Open-Meteo 数据拉取与本地缓存（公开真实气象数据，无需 API Key）。

缓存布局（data/raw/）：
- {site}_daily_{start}_{end}.json     日值（积温/春化/四象驱动）
- {site}_hourly_{start}_{end}.json    小时值（评估窗口）
- {site}_clim_{year}_{mmdd}.json      气候窗口（10 年 × 评估日 ±15 天，用于 P75/P90/P97）

离线可跑：缓存命中则不再联网（--offline 强制只用缓存）。
"""

from __future__ import annotations

import datetime as dt
import json
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

from .preprocess import sowing_date_for

ARCHIVE_URL = "https://archive-api.open-meteo.com/v1/archive"
FORECAST_URL = "https://api.open-meteo.com/v1/forecast"

DAILY_VARS = [
    "temperature_2m_max", "temperature_2m_min", "temperature_2m_mean",
    "precipitation_sum", "wind_speed_10m_max", "shortwave_radiation_sum",
]
HOURLY_VARS = [
    "temperature_2m", "relative_humidity_2m", "precipitation", "wind_speed_10m",
    "shortwave_radiation", "diffuse_radiation", "soil_moisture_0_to_7cm", "uv_index",
]
# 实时观测（Open-Meteo `current`）：15 分钟粒度，字段与小时值同名，可直接覆盖评估时刻所在小时槽
CURRENT_VARS = [
    "temperature_2m", "relative_humidity_2m", "precipitation", "wind_speed_10m",
    "shortwave_radiation", "diffuse_radiation", "soil_moisture_0_to_7cm", "uv_index",
]
STALE_AFTER_S = 90 * 60  # 实时观测超过 90 分钟未更新视为过期
CLIM_YEARS = list(range(2016, 2026))
CLIM_HALF_WINDOW = 15
CACHE_VERSION = "v1"


class FetchError(RuntimeError):
    pass


def _raw_dir(profile: dict[str, Any]) -> Path:
    base = Path(profile.get("_path", ".")).resolve().parent.parent
    d = base / "data" / "raw"
    d.mkdir(parents=True, exist_ok=True)
    return d


def _http_json(url: str, params: dict[str, Any], retries: int = 2) -> dict[str, Any]:
    q = urllib.parse.urlencode(params, doseq=True)
    full = f"{url}?{q}"
    last: Exception | None = None
    for attempt in range(retries + 1):
        try:
            req = urllib.request.Request(full, headers={"User-Agent": "xu-qiyang-guangxiang-v0/0.1"})
            with urllib.request.urlopen(req, timeout=40) as resp:
                data = json.loads(resp.read().decode("utf-8"))
            if isinstance(data, dict) and data.get("error"):
                raise FetchError(f"接口返回错误: {data.get('reason')}")
            return data
        except Exception as e:  # noqa: BLE001
            last = e
            if attempt < retries:
                time.sleep(1.5 * (attempt + 1))
    raise FetchError(f"请求失败 {full}: {last}")


def _cache_get(path: Path, offline: bool, force: bool) -> dict[str, Any] | None:
    if force and not offline:
        return None
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else None


def _common_params(site: dict[str, Any]) -> dict[str, Any]:
    return {
        "latitude": site["lat"],
        "longitude": site["lon"],
        "timezone": site.get("timezone", "Asia/Shanghai"),
        "wind_speed_unit": "ms",
    }


def _fetch_daily_range(site: dict[str, Any], start: dt.date, end: dt.date, today: dt.date, raw_dir: Path, force: bool, offline: bool, sources: list[str]) -> dict[str, list[Any]]:
    key = raw_dir / f"{site['id']}_daily_{start.isoformat()}_{end.isoformat()}.json"
    cached = _cache_get(key, offline, force)
    if cached is not None:
        return cached["daily"]
    if offline:
        raise FetchError(f"离线模式缺少缓存: {key.name}")
    params = _common_params(site)
    params.update({"start_date": start.isoformat(), "end_date": end.isoformat(), "daily": ",".join(DAILY_VARS)})
    data = _http_json(ARCHIVE_URL, params)
    sources.append(f"archive-api {start}~{end}")
    key.write_text(json.dumps({"daily": data["daily"], "fetched_at": dt.datetime.now().isoformat(timespec="seconds")}, ensure_ascii=False), encoding="utf-8")
    return data["daily"]


def _forecast_cache_fresh(cached: dict[str, Any]) -> bool:
    """预测窗口缓存新鲜度：fetched_at 的日期须为今天（本地日期）；隔日视为过期重拉。

    对应 Rust `fetch::forecast_cache_is_fresh`（2026-12-17 修复：缓存跨日不失效导致次日缺当日日值）。
    """
    fa = str(cached.get("fetched_at") or "")
    return fa[:10] == dt.date.today().isoformat()


def _fetch_forecast_window(site: dict[str, Any], past_days: int, raw_dir: Path, force: bool, offline: bool, sources: list[str], tag: str) -> dict[str, Any]:
    key = raw_dir / f"{site['id']}_forecast_{tag}.json"
    cached = _cache_get(key, offline, force)
    if cached is not None and (offline or _forecast_cache_fresh(cached)):
        return cached
    if offline:
        raise FetchError(f"离线模式缺少缓存: {key.name}")
    params = _common_params(site)
    params.update({
        # forecast_days=2（2026-12-18）：跨时区城市当地日期可能比 UTC 晚 1 天（如惠灵顿 UTC+13），
        # 留出 2 天窗口保证评估日一定落在预报覆盖内；daily 与 hourly 同步。
        "past_days": past_days, "forecast_days": 2,
        "daily": ",".join(DAILY_VARS),
        "hourly": ",".join(HOURLY_VARS),
        "current": ",".join(CURRENT_VARS),
    })
    data = _http_json(FORECAST_URL, params)
    sources.append(f"forecast-api past_days={past_days}")
    key.write_text(json.dumps({"daily": data["daily"], "hourly": data["hourly"], "current": data.get("current"), "fetched_at": dt.datetime.now().isoformat(timespec="seconds")}, ensure_ascii=False), encoding="utf-8")
    return json.loads(key.read_text(encoding="utf-8"))


def _merge_daily(parts: list[dict[str, list[Any]]]) -> dict[str, list[Any]]:
    rows: dict[str, dict[str, Any]] = {}
    for part in parts:
        for i, t in enumerate(part["time"]):
            rows[t] = {k: part[k][i] for k in part if k != "time"}
    times = sorted(rows)
    merged: dict[str, list[Any]] = {"time": times}
    for k in DAILY_VARS:
        merged[k] = [rows[t].get(k) for t in times]
    return merged


def _load_json(path: Path) -> dict[str, Any] | None:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except Exception:  # noqa: BLE001
        return None


def _offline_daily(site: dict[str, Any], sow: dt.date, assess: dt.date, raw_dir: Path) -> dict[str, list[Any]]:
    """离线拼日值：按缓存实际覆盖区间发现文件，不依赖“今天”的日期（2026-12-18 修复）。

    归档缓存按覆盖终点升序合并，预报缓存按 fetched_at 升序合并（新覆盖旧）；
    合并结果必须覆盖 [sow, assess]，否则抛 FetchError。缓存跨日过期不再导致离线评估失败。
    """
    sow_s, assess_s = sow.isoformat(), assess.isoformat()
    archive: list[tuple[str, str, dict[str, list[Any]]]] = []
    for p in sorted(raw_dir.glob(f"{site['id']}_daily_*.json")):
        d = (_load_json(p) or {}).get("daily") or {}
        t = d.get("time") or []
        if t and t[0] <= assess_s and t[-1] >= sow_s:
            archive.append((t[-1], p.name, d))
    archive.sort(key=lambda x: (x[0], x[1]))

    forecast: list[tuple[str, str, dict[str, list[Any]]]] = []
    for p in sorted(raw_dir.glob(f"{site['id']}_forecast_*.json")):
        obj = _load_json(p) or {}
        d = obj.get("daily") or {}
        t = d.get("time") or []
        if t and t[0] <= assess_s and t[-1] >= sow_s:
            forecast.append((str(obj.get("fetched_at") or ""), p.name, d))
    forecast.sort(key=lambda x: (x[0], x[1]))

    parts = [d for _, _, d in archive] + [d for _, _, d in forecast]
    daily = _merge_daily(parts) if parts else {"time": []}
    t = daily.get("time") or []
    if not t or t[0] > sow_s or t[-1] < assess_s:
        cov = f"{t[0]}~{t[-1]}" if t else "无可用缓存"
        raise FetchError(f"离线模式缓存未覆盖 {sow_s}~{assess_s}（现有 {cov}）")
    return daily


def _offline_hourly(site: dict[str, Any], win_start: dt.date, assess: dt.date, raw_dir: Path) -> dict[str, list[Any]]:
    """离线取小时值：优先精确归档文件，其次任意覆盖窗口的归档文件，最后取覆盖窗口且最新的预报缓存。"""
    want0, want1 = f"{win_start.isoformat()}T00:00", f"{assess.isoformat()}T23:00"

    def covers(h: dict[str, list[Any]]) -> bool:
        t = h.get("time") or []
        return bool(t) and t[0] <= want0 and t[-1] >= want1

    exact = raw_dir / f"{site['id']}_hourly_{win_start.isoformat()}_{assess.isoformat()}.json"
    if exact.exists():
        h = (_load_json(exact) or {}).get("hourly") or {}
        if covers(h):
            return h
    for p in sorted(raw_dir.glob(f"{site['id']}_hourly_*.json")):
        h = (_load_json(p) or {}).get("hourly") or {}
        if covers(h):
            return h
    best: tuple[str, dict[str, list[Any]]] | None = None
    for p in sorted(raw_dir.glob(f"{site['id']}_forecast_*.json")):
        obj = _load_json(p) or {}
        h = obj.get("hourly") or {}
        if covers(h):
            key = str(obj.get("fetched_at") or "")
            if best is None or key > best[0]:
                best = (key, h)
    if best is not None:
        return best[1]
    raise FetchError(f"离线模式缺少小时值缓存（需覆盖 {want0}~{want1}）")


def _latest_current(site: dict[str, Any], raw_dir: Path) -> dict[str, Any] | None:
    """离线取最新 current 观测块：优先 `{site}_current.json`，其次 forecast 缓存里 fetched_at 最新的一份。"""
    ck = raw_dir / f"{site['id']}_current.json"
    if ck.exists():
        cur = (_load_json(ck) or {}).get("current")
        if isinstance(cur, dict) and cur.get("time"):
            return cur
    best: tuple[str, dict[str, Any]] | None = None
    for p in sorted(raw_dir.glob(f"{site['id']}_forecast_*.json")):
        obj = _load_json(p) or {}
        cur = obj.get("current")
        if isinstance(cur, dict) and cur.get("time"):
            key = str(obj.get("fetched_at") or "")
            if best is None or key >= best[0]:
                best = (key, cur)
    return best[1] if best else None


def fetch_current(site: dict[str, Any], raw_dir: Path, offline: bool, force: bool, sources: list[str]) -> dict[str, Any] | None:
    """实时观测（Open-Meteo `current`，15 分钟粒度）单独拉取并缓存到 `{site}_current.json`。

    不碰 forecast 日/小时缓存（避免改写 7 天窗口与历史日值）；online 时每次重拉（实时语义），
    offline 时读缓存（供离线复算：同一 current 块 + 同一日值 → 同哈希）。
    """
    ck = raw_dir / f"{site['id']}_current.json"
    if offline or force:
        c = _load_json(ck) if ck.exists() else None
        cur = (c or {}).get("current")
        if isinstance(cur, dict) and cur.get("time"):
            return cur
        if offline:
            return _latest_current(site, raw_dir)
    params = _common_params(site)
    params["current"] = ",".join(CURRENT_VARS)
    data = _http_json(FORECAST_URL, params)
    cur = data.get("current")
    if not isinstance(cur, dict) or not cur.get("time"):
        return _latest_current(site, raw_dir)
    cur = dict(cur)
    # 站点本地时区偏移（Open-Meteo 响应 utc_offset_seconds）：供 lag 计算/跨时区复算
    cur["_utc_offset_s"] = int(data.get("utc_offset_seconds") or 0)
    sources.append("forecast-api current")
    ck.write_text(json.dumps({"current": cur, "fetched_at": dt.datetime.now().isoformat(timespec="seconds")}, ensure_ascii=False), encoding="utf-8")
    return cur


def ensure_data(
    profile: dict[str, Any],
    assess_date: dt.date,
    window_days: int = 7,
    force: bool = False,
    offline: bool = False,
    realtime: bool = False,
) -> dict[str, Any]:
    """确保评估所需数据都在本地：返回 daily / hourly / clim_raw / fetched_at / sources。

    realtime=True 时额外返回 `current`（Open-Meteo 15 分钟观测块；离线取缓存里最新一份），
    由 pipeline.run_window 覆盖评估时刻小时槽；缺省 False 时返回结构与旧口径逐字节一致。
    """
    site = profile["site"]
    raw_dir = _raw_dir(profile)
    today = dt.date.today()
    sources: list[str] = []
    sow = sowing_date_for(profile, assess_date)
    win_start = assess_date - dt.timedelta(days=window_days - 1)

    if offline:
        # 离线：按缓存实际覆盖区间发现文件（与“今天”的日期无关；见 _offline_daily / _offline_hourly）
        daily = _offline_daily(site, sow, assess_date, raw_dir)
        hourly = _offline_hourly(site, win_start, assess_date, raw_dir)
    else:
        # ---- 1) 日值：播种日 → 评估日 ----
        daily_parts: list[dict[str, list[Any]]] = []
        if assess_date <= today - dt.timedelta(days=6):
            # 完全走归档
            daily_parts.append(_fetch_daily_range(site, sow, assess_date, today, raw_dir, force, offline, sources))
        else:
            # 评估日靠近今天：远期归档 + 近期预报接口（含回看）
            arch_end = min(assess_date, today - dt.timedelta(days=6))
            if sow <= arch_end:
                daily_parts.append(_fetch_daily_range(site, sow, arch_end, today, raw_dir, force, offline, sources))
            fc_start = max(sow, today - dt.timedelta(days=5))
            past = max(1, (today - fc_start).days)
            tag = f"daily_p{past}"
            fc = _fetch_forecast_window(site, past, raw_dir, force, offline, sources, tag)
            daily_parts.append(fc["daily"])
        daily = _merge_daily(daily_parts)

        # ---- 2) 小时值：评估窗口 ----
        if assess_date <= today - dt.timedelta(days=6):
            hkey = raw_dir / f"{site['id']}_hourly_{win_start.isoformat()}_{assess_date.isoformat()}.json"
            hc = _cache_get(hkey, offline, force)
            if hc is not None:
                hourly = hc["hourly"]
            else:
                params = _common_params(site)
                params.update({"start_date": win_start.isoformat(), "end_date": assess_date.isoformat(), "hourly": ",".join(HOURLY_VARS)})
                data = _http_json(ARCHIVE_URL, params)
                sources.append(f"archive-api hourly {win_start}~{assess_date}")
                hkey.write_text(json.dumps({"hourly": data["hourly"], "fetched_at": dt.datetime.now().isoformat(timespec="seconds")}, ensure_ascii=False), encoding="utf-8")
                hourly = data["hourly"]
        else:
            # 预报接口：回看覆盖到窗口起点（至少 7 天）
            past = max(7, (today - win_start).days)
            fc = _fetch_forecast_window(site, past, raw_dir, force, offline, sources, f"daily{past}" if past > 7 else "daily7")
            hourly = fc["hourly"]

    # ---- 3) 气候窗口（10 年 × ±15 天）----
    mmdd = assess_date.strftime("%m%d")
    clim_raw: list[dict[str, Any]] = []
    for y in CLIM_YEARS:
        ckey = raw_dir / f"{site['id']}_clim_{y}_{mmdd}.json"
        cc = _cache_get(ckey, offline, force)
        if cc is None:
            if offline:
                raise FetchError(f"离线模式缺少气候缓存: {ckey.name}")
            base = dt.date(y, assess_date.month, assess_date.day)
            s = base - dt.timedelta(days=CLIM_HALF_WINDOW)
            e = base + dt.timedelta(days=CLIM_HALF_WINDOW)
            params = _common_params(site)
            params.update({
                "start_date": s.isoformat(), "end_date": e.isoformat(),
                "daily": ",".join(DAILY_VARS), "hourly": ",".join(HOURLY_VARS),
            })
            data = _http_json(ARCHIVE_URL, params)
            sources.append(f"archive-api clim {y} ±{CLIM_HALF_WINDOW}d")
            ckey.write_text(json.dumps({"year": y, "daily": data["daily"], "hourly": data["hourly"], "fetched_at": dt.datetime.now().isoformat(timespec="seconds")}, ensure_ascii=False), encoding="utf-8")
            cc = json.loads(ckey.read_text(encoding="utf-8"))
        clim_raw.append(cc)

    fetched_at = dt.datetime.now().isoformat(timespec="seconds")
    out: dict[str, Any] = {"daily": daily, "hourly": hourly, "clim_raw": clim_raw, "fetched_at": fetched_at, "sources": sources}
    if realtime:
        cur = fetch_current(site, raw_dir, offline, force, sources)
        if cur is not None:
            out["current"] = cur
    return out
