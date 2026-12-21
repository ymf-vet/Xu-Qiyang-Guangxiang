"""阳宅（Φ₃ 外部 · 设计侧）：农业环境设计「体检」轻量版。纯函数，只读 result + params。

来源：徐农分阳宅 §4（AHI 四维）、附录 K.3（16 个一级参数权重）、K.4（48 个二级指标阈值）、K.5（作物四维权重）、K.2.4（AHI 分级）。

定位（2026-12-19 与用户确认）：
  - **静态体检**，不做日更告警、不进 decide、不进任何哈希；
  - 16 个一级参数里，6 个用现有快照可算（代理）：O1 光效、O3 水分适配、Q1 风速、Q2 CO₂、Q3 VPD、M4 微环境；
    其余 10 个来自「阳宅小单」现场字段（profiles/specialize.json → yangzhai.sites.<site>.scores / 小单字段）；
  - 没录入的指标为 null → 该维度只按已录入的权重归一，并输出证据覆盖率；
  - **覆盖率 < min_full_coverage(0.75) 时给「部分 AHI」，不与 88/78/68/60 分级直接比较**；
  - 输出：AHI、四维分、各指标（值/分/来源/证据）、待录入清单、短板维度、阳宅单建议。
"""
from __future__ import annotations

from typing import Any

DIM_CN = {"S": "空间秩序", "O": "环境适配", "Q": "气场流动", "M": "材质感知"}


def _score_band(x: float, suitable: list[float], crit: list[float], warn: list[float]) -> float:
    """三档阈值 → 0..100 分：适宜带内=100；适宜边界→临界→警戒线性降到 60/0。
    两侧（低/高）分别按各自阈值算，取较差一侧。"""
    lo_s, hi_s = suitable
    lo_c, hi_c = crit
    lo_w, hi_w = warn

    def low_side(x: float, s: float, c: float, w: float) -> float:
        # x >= s → 100；s→c 线性 100→60；c→w 线性 60→0；< w → 0
        if x >= s:
            return 100.0
        if x >= c:
            return 60.0 + 40.0 * (x - c) / max(1e-9, s - c)
        if x >= w:
            return 60.0 * (x - w) / max(1e-9, c - w)
        return 0.0

    def high_side(x: float, s: float, c: float, w: float) -> float:
        if x <= s:
            return 100.0
        if x <= c:
            return 60.0 + 40.0 * (c - x) / max(1e-9, c - s)
        if x <= w:
            return 60.0 * (w - x) / max(1e-9, w - c)
        return 0.0

    return round(min(low_side(x, lo_s, lo_c, lo_w), high_side(x, hi_s, hi_c, hi_w)), 1)


def _band_label(score: float) -> str:
    return "适宜" if score >= 90 else ("临界" if score >= 60 else ("警戒" if score > 0 else "严重超限"))


def build_yangzhai(result: dict[str, Any], params: dict[str, Any] | None = None) -> dict[str, Any]:
    snap = result.get("snapshot", {})
    gxi = result.get("gxi", {})
    prof = result.get("profile", {})
    params = params or {}
    ind_cfg = params.get("indicators", {}) or {}
    dim_w = params.get("dim_weights", {}) or {}
    crop_weights = params.get("crop_weights", {}) or {}
    grades = params.get("grades", []) or [[88, "卓越级"], [78, "优秀级"], [68, "良好级"], [60, "合格级"], [0, "不合格"]]
    min_cov = float(params.get("min_full_coverage", 0.75))

    site_id = str((prof.get("site") or {}).get("id") or "default")
    sites = params.get("sites", {}) or {}
    site_cfg = sites.get(site_id) or sites.get("default") or {}
    site_scores = site_cfg.get("scores", {}) or {}
    crop = str(prof.get("crop_name") or "")
    cw = crop_weights.get("wheat" if "麦" in crop else ("rice" if "稻" in crop else "default")) or crop_weights.get("default") or {"S": 0.25, "O": 0.25, "Q": 0.25, "M": 0.25}

    # ---- 可代理的 6 个一级参数（取快照/GXI 观测值）----
    proxy_vals: dict[str, tuple[float | None, str]] = {}
    proxy_vals["O1"] = (snap.get("par_umol"), "快照 par_umol（PAR 冠层顶部）")
    proxy_vals["O3"] = (snap.get("soil_moisture_pct"), "快照 soil_moisture_pct（% FC）")
    proxy_vals["Q1"] = (snap.get("wind_ms"), "快照 wind_ms")
    proxy_vals["Q2"] = (snap.get("co2_ppm"), "快照 co2_ppm（大气本底 420）")
    proxy_vals["Q3"] = (snap.get("vpd_kpa"), "快照 vpd_kpa")
    proxy_vals["M4"] = (snap.get("rh_mean"), "快照 rh_mean")

    indicators: dict[str, dict[str, Any]] = {}
    for code, cfg in ind_cfg.items():
        v, src = proxy_vals.get(code, (None, ""))
        if v is None:
            indicators[code] = {"code": code, "name": cfg.get("name", code), "value": None, "score": None, "source": "待录入/缺数据", "band": "待录入"}
            continue
        try:
            fv = float(v)
        except Exception:
            indicators[code] = {"code": code, "name": cfg.get("name", code), "value": None, "score": None, "source": src, "band": "待录入"}
            continue
        sc = _score_band(fv, cfg["suitable"], cfg["crit"], cfg["warn"])
        indicators[code] = {"code": code, "name": cfg.get("name", code), "value": round(fv, 2), "score": sc,
                            "source": src, "band": _band_label(sc), "suitable": cfg["suitable"]}

    # ---- 现场录入的 10 个一级参数（scores：0..100 或 null）----
    site_codes = {"S1": "田块布局对称率", "S2": "种植结构明确度", "S3": "行向-密度均衡", "S4": "四象地形符合度",
                  "M1": "土壤基质适配", "M2": "覆盖材料适配", "M3": "水质品质"}
    for code, nm in site_codes.items():
        sc = site_scores.get(code)
        if sc is None:
            indicators[code] = {"code": code, "name": nm, "value": None, "score": None, "source": "阳宅小单待录入", "band": "待录入"}
        else:
            indicators[code] = {"code": code, "name": nm, "value": None, "score": round(float(sc), 1), "source": "阳宅小单（现场）", "band": _band_label(float(sc))}

    # ---- 四维分（按一级参数权重加权，只取已录入的项归一）----
    dims: dict[str, dict[str, Any]] = {}
    total_w_recorded = 0.0
    total_w_all = 0.0
    for d, ws in dim_w.items():
        got_w = 0.0
        got_s = 0.0
        for code, w in ws.items():
            total_w_all += float(w) * float(cw.get(d, 0.25))
            ind = indicators.get(code) or {}
            if ind.get("score") is not None:
                got_w += float(w)
                got_s += float(w) * float(ind["score"])
        total_w_recorded += got_w * float(cw.get(d, 0.25))
        cov = round(got_w, 3)
        dims[d] = {"score": round(got_s / got_w, 1) if got_w > 0 else None, "coverage": cov,
                   "weight": float(cw.get(d, 0.25)), "name": DIM_CN.get(d, d)}

    # ---- AHI（按作物四维权重；只对已录入维度归一）----
    w_sum = 0.0
    ahi_num = 0.0
    for d in dim_w:
        ds = dims[d]["score"]
        if ds is not None:
            w_sum += float(cw.get(d, 0.25))
            ahi_num += float(cw.get(d, 0.25)) * ds
    coverage = round(total_w_recorded / total_w_all, 3) if total_w_all > 0 else 0.0
    ahi = round(ahi_num / w_sum, 1) if w_sum > 0 else None
    full = coverage >= min_cov
    grade = None
    if ahi is not None:
        for th, name in grades:
            if ahi >= th:
                grade = name
                break
    # 短板维度（已录入里最低）
    scored_dims = {d: dims[d]["score"] for d in dims if dims[d]["score"] is not None}
    short = min(scored_dims, key=lambda d: scored_dims[d]) if scored_dims else None

    # ---- 待录入清单 ----
    todo = [{"code": c, "name": ind["name"]} for c, ind in indicators.items() if ind.get("score") is None]
    # 阳宅单建议（针对短板/超限）
    advice: list[str] = []
    for c, ind in indicators.items():
        if ind.get("score") is not None and ind["score"] < 60:
            if c == "O1":
                advice.append("O1 光合效能偏低（PAR 远低于适宜下限）：核查遮荫/行向/冠层截光，考虑调整行向、间苗或补光")
            elif c == "O3":
                advice.append("O3 水分适配超上限（土壤含水量 %FC 偏高）：核查排水沟、畦面平整与灌排系统，雨前清沟")
            elif c == "Q3":
                _v = ind.get("value")
                _hi = (ind.get("suitable") or [0, 99])[1]
                if _v is not None and float(_v) > float(_hi):
                    advice.append("Q3 VPD 偏高（干热）：增加通风/喷雾降温或灌溉，缓解蒸腾胁迫")
                else:
                    advice.append("Q3 VPD 偏低（湿度过饱和）：加强通风排湿，降低冠层湿度以抑制病害")
            elif c == "M4":
                advice.append("M4 微环境湿度偏高：改善通风/排湿，必要时调整覆盖材料")
            else:
                advice.append(f"{c} {ind['name']} 处于临界/警戒（{ind['score']} 分），列入阳宅单整改")
    if short:
        advice.append(f"短板维度：{DIM_CN.get(short, short)}（{scored_dims[short]} 分）——优先按阳宅小单补录该维度调研项")

    return {
        "module": "yangzhai", "version": "YZ-PC-0.1",
        "site": site_id, "crop": crop,
        "AHI": ahi, "coverage": coverage, "full": full, "grade": grade if full else ("部分 AHI · 不评级" if ahi is not None else None),
        "partial_note": None if full else f"证据覆盖率 {coverage*100:.0f}% < {min_cov*100:.0f}%，当前为部分 AHI，不可与 88/78/68/60 分级直接比较",
        "dims": dims, "short_dim": short, "short_dim_cn": DIM_CN.get(short, short) if short else None,
        "indicators": indicators, "todo": todo, "advice": advice,
        "note": "阳宅体检派生视图：只读评估结果 + 静态小单；不进 snapshot/decision 哈希；6 项气象/土壤代理 + 10 项待现场录入。",
    }
