"""药疗（Φ₂ 内部）：六象辨证 + 君臣佐使需求声明骨架。纯函数，只读 result + params。

来源：徐农分药疗 §2（六象映射）、§3.3（动态方程，本实现取静态辨证）、§5（四模块配伍）、§6（辨象施治）、附录 B（量表）、附录 H（参数集群）。
本实现取"可解释的轻量版"：
  - 由 GXI 参数 / 四象驱动 / 气象快照折算六象（寒/热/虚/实/表/里，各 0..2），给出偏失度 D 与证候；
  - 输出君臣佐使四模块的**需求声明**（只说要什么，不指定产品与剂量——符合 00 立项边界）；
  - 给出配伍提示（与现有参数/四象的联动、禁忌提醒）。
不进入 snapshot/decision 哈希。
"""
from __future__ import annotations

from typing import Any

SIX = ("cold", "heat", "def", "exc", "surf", "inner")
SIX_CN = {"cold": "寒象", "heat": "热象", "def": "虚象", "exc": "实象", "surf": "表象", "inner": "里象"}


def _param(gxi: dict[str, Any], pid: str) -> dict[str, Any] | None:
    for p in gxi.get("params", []) or []:
        if p.get("id") == pid:
            return p
    return None


def _clamp(v: float, lo: float = 0.0, hi: float = 2.0) -> float:
    return max(lo, min(hi, v))


def build_yaoliao(result: dict[str, Any], params: dict[str, Any] | None = None) -> dict[str, Any]:
    """药疗派生视图：六象状态 + 偏失度 + 证候 + 君臣佐使需求声明。

    params（profiles/base.json specialize.yaoliao，可覆盖）：
      thresholds: {ok, mild, moderate, severe, trigger}
      weights: {CH, DE, EI} 三轴权重
      stage_axis_weights: {阶段名: {CH, DE, EI}}
    """
    snap = result.get("snapshot", {})
    drv = result.get("drivers", {})
    gxi = result.get("gxi", {})
    dec = result.get("decision", {})
    params = params or {}
    th = {"ok": 0.35, "mild": 0.70, "moderate": 1.20, "trigger": 0.50}
    th.update(params.get("thresholds", {}) or {})
    w = {"CH": 0.4, "DE": 0.35, "EI": 0.25}
    w.update(params.get("weights", {}) or {})

    xi = drv.get("xiang", {})
    t_air = snap.get("t_air")
    t_max = snap.get("t_max")
    t_min = snap.get("t_min")
    rh = snap.get("rh_mean")

    # ---- 六象打分（0..2；每象独立，不互补；缺观测则不计分） ----
    heat = 0.0
    if t_max is not None:
        heat = _clamp((float(t_max) - 30.0) / 5.0)  # >=35℃ 记满 2
    cold = 0.0
    if t_min is not None:
        cold = _clamp((5.0 - float(t_min)) / 5.0)   # <=0℃ 记满 2
    defi = 0.0
    p_h = _param(gxi, "WHT-L1") or {}
    if p_h.get("h") is not None:
        defi += _clamp((1.0 - float(p_h["h"])) * 2.0) * 0.5  # 光不足（虚）
    p_w = _param(gxi, "WHT-T2") or {}
    if p_w.get("status") == "越界" and p_w.get("value") is not None and p_w.get("lo") is not None:
        if float(p_w["value"]) < float(p_w["lo"]):
            defi += 1.0  # 水分不足（虚）
    exc = 0.0
    if p_w.get("status") == "越界" and p_w.get("value") is not None and p_w.get("hi") is not None:
        if float(p_w["value"]) > float(p_w["hi"]):
            exc += 1.0  # 涝渍（实）
    rain_alert = int((xi.get("rain") or {}).get("alert", 0))
    exc += min(2.0, rain_alert * 0.8)
    thunder_alert = int((xi.get("thunder") or {}).get("alert", 0))
    exc += min(1.0, thunder_alert * 0.5)
    # 表里：地上/地下偏聚（基于越界参数通道）
    over = [p for p in gxi.get("params", []) or [] if p.get("status") == "越界"]
    if over:
        ch = {p.get("channel") for p in over}
        if "T" in ch and "L" in ch:
            surf, inner = 1.0, 1.0
        elif "L" in ch:
            surf, inner = 1.2, 0.4
        else:
            surf, inner = 0.4, 1.2
    else:
        surf, inner = 0.0, 0.0
    if rh is not None and float(rh) >= 90:
        inner = _clamp(inner + 0.4)

    # 实象还受病虫/杂草类参数影响（当前包无病虫参数，留接口）
    # 表里轴方向：表 - 里（正=表，负=里）
    theta = {
        "CH": round(heat - cold, 3),
        "DE": round(exc - defi, 3),
        "EI": round(surf - inner, 3),
    }
    D = round((w["CH"] * theta["CH"] ** 2 + w["DE"] * theta["DE"] ** 2 + w["EI"] * theta["EI"] ** 2) ** 0.5, 3)
    level = "平衡" if D <= th["ok"] else ("轻度" if D <= th["mild"] else ("中度" if D <= th["moderate"] else "重度"))
    need = D >= th["trigger"]
    # 六象分量（与轴互逆，与附录 B 一致）
    six = {
        "cold": round(max(0.0, -theta["CH"]), 3), "heat": round(max(0.0, theta["CH"]), 3),
        "def": round(max(0.0, -theta["DE"]), 3), "exc": round(max(0.0, theta["DE"]), 3),
        "surf": round(max(0.0, theta["EI"]), 3), "inner": round(max(0.0, -theta["EI"]), 3),
    }
    # 证候命名（取主导两象）
    top = sorted(six.items(), key=lambda kv: -kv[1])[:2]
    syndrome_cn = "".join(SIX_CN[k][0] for k, v in top if v > 0.15) or "和平"
    syndrome = "-".join(k for k, v in top if v > 0.15) or "balanced"

    # ---- 君臣佐使需求声明（只给方向，不给产品/剂量） ----
    modules: list[dict[str, Any]] = []
    if need:
        if six["exc"] >= 0.5:
            modules.append({"role": "君", "target": "实象", "demand": "排涝降渍 / 根际增氧（土壤水分回到适宜区间）"})
        if six["def"] >= 0.5:
            modules.append({"role": "君", "target": "虚象", "demand": "补充冠层截光（PAR 回到适宜区间）与根际水分"})
        if six["cold"] >= 0.5:
            modules.append({"role": "君", "target": "寒象", "demand": "低温缓释 / 防冻保护（保温、减少夜间散热）"})
        if six["heat"] >= 0.5:
            modules.append({"role": "君", "target": "热象", "demand": "降温缓释（遮阳、通风、避开正午）"})
        # 臣：协同增效
        if six["exc"] >= 0.5:
            modules.append({"role": "臣", "target": "实象/里象", "demand": "根际微生态恢复（排水后补菌/通气）"})
        if six["def"] >= 0.5:
            modules.append({"role": "臣", "target": "虚象", "demand": "叶面营养补充（与冠层管理协同）"})
        # 佐：安全保护
        modules.append({"role": "佐", "target": "全象", "demand": "药害/肥害风险缓冲；按 pharma_interface 约束（安全间隔期/残留）"})
        # 使：引导增效
        modules.append({"role": "使", "target": "全象", "demand": "施用助剂与时机选择由华术介入结构约束"})
    # 配伍提示（禁忌/联动）
    hints: list[dict[str, Any]] = []
    if rain_alert >= 2:
        hints.append({"code": "YL-H1", "text": "雨象预警 ≥2：叶面施用窗口受限，优先土壤/沟渠路径；见表里轴偏聚"})
    if t_max is not None and float(t_max) >= 32:
        hints.append({"code": "YL-H2", "text": "高温 ≥32℃：避免正午施用，药害风险升高"})
    if float(snap.get("wind_max") or snap.get("wind_ms") or 0) > 5:
        hints.append({"code": "YL-H3", "text": "风速 >5 m/s：暂停叶面喷雾"})
    return {
        "module": "yaoliao", "version": "XNF-YL-P0.1",
        "six": six, "six_cn": {SIX_CN[k]: six[k] for k in SIX},
        "axes": theta, "D": D, "level": level, "need_prescription": need,
        "syndrome": syndrome, "syndrome_cn": syndrome_cn,
        "modules": modules, "hints": hints,
        "note": "六象辨证派生视图：只读评估结果，不进 snapshot/decision 哈希；投入品只给需求声明，不指定产品与剂量。",
    }
