"""宋术（Φ₁ 内部 · 逆向特化）：植物生理消亡五维诊断的轻量版。纯函数，只读 result + params。

来源：徐农分宋术 §2（五维映射）、§3.1–§3.2（致死因子贝叶斯 / 死亡方式判据）、§6.2/§6.4（可逆性与预警-止损）、
     §7（作物致死阈值）、附录 D（11 簇参数集群：C 核心阈值 / D 因子 / M 方式 / T 时序 / I 受害 / L 运行 / K 作物特异）。

轻量版口径（全部可用现有数据算，缺失即留空并标注证据不足）：
  - V(t)：以 GXI 作为生命力指数映射（1 = 舒适、0 = 不可逆），配合 7 天窗口 ΔV 判断趋势；
  - D 致死因子：由四象极端值与越界参数给出候选因子及后验（规则化贝叶斯/似然比，非平权）；
  - M 死亡方式：按时间窗（<72h 急性 / >14d 慢性）、胁迫类型（气象/人为/内源）判；
  - T 时序：趋势重建（下滑起点 / 连续 Alert 天数 / 当前阶段）；
  - I 受害：受害范围由越界参数覆盖度估计（无田间调查数据时标注证据不足）；
  - W 微观：由越界参数的临界比（距 crit 的距离）估计不可逆损伤层次；
  - 可逆性：全力抢救 / 局部止损 / 放弃改种（宋术 §6.2.2），并给 Alert_QiYang 替补判断；
  - 证据链：五维证据计数 + 置信度 C（宋术单 §L），不达标时给"暂定/仅取证"。
不进入 snapshot/decision/audit 哈希。
"""
from __future__ import annotations

from typing import Any

# 五维符号
DIM_CN = {"D": "致死因子", "M": "死亡方式", "T": "时序重建", "I": "受害识别", "W": "损伤微观"}


def _clamp01(v: float) -> float:
    return max(0.0, min(1.0, v))


def _p(gxi: dict[str, Any], pid: str) -> dict[str, Any] | None:
    for p in gxi.get("params", []) or []:
        if p.get("id") == pid:
            return p
    return None


def _over_params(gxi: dict[str, Any]) -> list[dict[str, Any]]:
    return [p for p in gxi.get("params", []) or [] if p.get("status") in ("越界", "偏离")]


def build_songshu(result: dict[str, Any], params: dict[str, Any] | None = None) -> dict[str, Any]:
    snap = result.get("snapshot", {})
    drv = result.get("drivers", {})
    gxi = result.get("gxi", {})
    dec = result.get("decision", {})
    window = result.get("window", []) or []
    params = params or {}

    v_alert = float(params.get("v_alert", 0.50))
    v_crit = float(params.get("v_crit", 0.20))
    acute_h = float(params.get("acute_window_h", 72.0))
    chronic_d = float(params.get("chronic_window_d", 14.0))

    # GXI → 生命力指数 V 的 S0 标定（分段线性；把 GXI 分档边界映射到宋术 V 预警分界 0.70/0.50/0.30 口径）
    # 默认锚点：GXI 1.00→V 1.00, 0.85→0.75, 0.70→0.50, 0.50→0.25（可在 profiles/specialize.json 覆盖）
    gxi_v = gxi.get("gxi")
    gxi_v = float(gxi_v) if isinstance(gxi_v, (int, float)) else 1.0
    anchors = params.get("gxi_to_v") or [[0.50, 0.25], [0.70, 0.50], [0.85, 0.75], [1.00, 1.00]]
    anchors = sorted([(float(a[0]), float(a[1])) for a in anchors])
    V = anchors[0][1]
    if gxi_v <= anchors[0][0]:
        V = anchors[0][1]
    elif gxi_v >= anchors[-1][0]:
        V = anchors[-1][1]
    else:
        for i in range(len(anchors) - 1):
            x0, y0 = anchors[i]
            x1, y1 = anchors[i + 1]
            if x0 <= gxi_v <= x1:
                V = y0 + (y1 - y0) * (gxi_v - x0) / (x1 - x0) if x1 > x0 else y0
                break
    alert = int(dec.get("alert", 0))
    xi = drv.get("xiang", {}) or {}
    over = _over_params(gxi)
    g_alert = gxi.get("alert_gxi", 0)

    # ---- V 趋势（7 天窗口） ----
    vals = [float(w.get("gxi") or 0.0) for w in window if isinstance(w.get("gxi"), (int, float))]
    dv = round(vals[-1] - vals[0], 3) if len(vals) >= 2 else 0.0
    # 连续 high-alert 天数
    streak = 0
    for w in reversed(window):
        if int(w.get("alert", 0)) >= 2:
            streak += 1
        else:
            break
    v_trend = "下降" if dv < -0.02 else ("上升" if dv > 0.02 else "持平")

    # ---- D 致死因子候选（规则化贝叶斯：先验均匀 1/14；证据为四象极端 + 越界参数 + 气象阈值） ----
    cand: list[dict[str, Any]] = []

    def add(code: str, name: str, score: float, evidence: str) -> None:
        if score > 0:
            cand.append({"code": code, "name": name, "posterior": round(_clamp01(score), 3), "evidence": evidence})

    # 极端高温 → 热害（雷象热害项 > 0 或 气温越界/最高温 ≥35）
    th = xi.get("thunder") or {}
    th_terms = {str(t.get("name", ""))[:2]: float(t.get("value") or 0.0) for t in (th.get("terms") or [])}
    heat_sig = 0.0
    if th_terms.get("热害", 0.0) < -0.05:
        heat_sig = min(1.0, abs(th_terms["热害"]) / 0.5)
    t_max = snap.get("t_max")
    if t_max is not None and float(t_max) >= 35.0:
        heat_sig = max(heat_sig, min(1.0, (float(t_max) - 32.0) / 6.0))
    p_t1 = _p(gxi, "WHT-T1") or {}
    if p_t1.get("status") == "越界" and p_t1.get("value") is not None and float(p_t1["value"]) > float(p_t1.get("hi") or 99):
        heat_sig = max(heat_sig, min(1.0, (float(p_t1["value"]) - float(p_t1.get("hi") or 0)) / 10.0))
    if heat_sig > 0:
        add("F-HEAT", "热害", heat_sig, f"最高温 {t_max}℃；雷象热害项 {th_terms.get('热害', 0.0):.2f}")

    # 极端低温 → 冻害（冷害项 / 最低温 ≤0 / 气温低于下限）
    cold_sig = 0.0
    if th_terms.get("冷害", 0.0) < -0.05:
        cold_sig = min(1.0, abs(th_terms["冷害"]) / 0.5)
    t_min = snap.get("t_min")
    if t_min is not None and float(t_min) <= 0.0:
        cold_sig = max(cold_sig, min(1.0, (0.0 - float(t_min)) / 5.0))
    if cold_sig > 0:
        add("F-COLD", "冻害/低温冷害", cold_sig, f"最低温 {t_min}℃；雷象冷害项 {th_terms.get('冷害', 0.0):.2f}")

    # 涝渍 → 土壤含水量 > 上限（或接近 crit_hi），雨象极端
    rain = xi.get("rain") or {}
    rain_terms = {str(t.get("name", ""))[:4]: float(t.get("value") or 0.0) for t in (rain.get("terms") or [])}
    waterlog_sig = 0.0
    p_w = _p(gxi, "WHT-T2") or {}
    if p_w.get("status") == "越界" and p_w.get("value") is not None and p_w.get("hi") is not None and float(p_w["value"]) > float(p_w["hi"]):
        waterlog_sig = min(1.0, (float(p_w["value"]) - float(p_w["hi"])) / max(1.0, float(p_w.get("hi") or 1)) + 0.5)
    if rain_terms.get("涝渍胁迫", 0.0) < -0.05:
        waterlog_sig = max(waterlog_sig, min(1.0, abs(rain_terms["涝渍胁迫"]) / 0.3))
    if waterlog_sig > 0:
        add("F-WATERLOG", "涝渍", waterlog_sig, f"土壤含水量 {p_w.get('value')}%（上限 {p_w.get('hi')}%）；雨象 P{rain.get('pct', 0):.0f}")

    # 干旱 → 土壤含水量 < 下限（或 雨象长年无雨）
    drought_sig = 0.0
    if p_w.get("status") == "越界" and p_w.get("value") is not None and p_w.get("lo") is not None and float(p_w["value"]) < float(p_w["lo"]):
        drought_sig = min(1.0, (float(p_w["lo"]) - float(p_w["value"])) / max(1.0, float(p_w.get("lo") or 1)) + 0.5)
    if drought_sig > 0:
        add("F-DROUGHT", "干旱", drought_sig, f"土壤含水量 {p_w.get('value')}%（下限 {p_w.get('lo')}%）")

    # 光胁迫 → PAR 越界（超上限强光/低于下限弱光）→ 归入"光热胁迫/弱光"
    p_l = _p(gxi, "WHT-L1") or {}
    if p_l.get("status") == "越界" and p_l.get("value") is not None:
        if p_l.get("hi") is not None and float(p_l["value"]) > float(p_l["hi"]):
            sig = min(1.0, (float(p_l["value"]) - float(p_l["hi"])) / max(1.0, float(p_l["hi"])) + 0.3)
            add("F-LIGHT-HI", "强光/高温光抑制", sig, f"PAR {float(p_l['value']):.0f} 高于上限 {p_l['hi']}")
        if p_l.get("lo") is not None and float(p_l["value"]) < float(p_l["lo"]):
            sig = min(1.0, (float(p_l["lo"]) - float(p_l["value"])) / max(1.0, float(p_l["lo"])) + 0.3)
            add("F-LIGHT-LO", "弱光/碳饥饿", sig, f"PAR {float(p_l['value']):.0f} 低于下限 {p_l['lo']}")

    # 药害/肥害：目前无施药记录数据 → 证据不足，不给后验（留接口）
    # 病虫：无病情指数数据 → 同上
    cand.sort(key=lambda c: -c["posterior"])
    top = cand[0] if cand else None
    d_summary = {"candidates": cand[:3], "top": top.get("name") if top else "—",
                 "composite": bool(len(cand) >= 2 and cand[1]["posterior"] >= 0.25),
                 "note": "无病虫/施药记录数据源，候选仅覆盖气象-土壤-光可推断因子；复合判定：第二高后验 ≥0.25"}
    # 证据计数：D 有 >=1 候选即 1 条；>=2 且 composite 再 +1
    n_d = 0 if not cand else (2 if d_summary["composite"] else 1)

    # ---- M 死亡方式 ----
    # 急性（<72h）/ 慢性（>14d）/ 人为（无施药记录 → 证据不足）/ 程序性（物候末期 + V 不低）
    stage = str(snap.get("stage_name", ""))
    if V < v_crit and dv < 0:
        m = {"code": "M-DEATH", "name": "不可逆/死亡判定", "text": f"V={V:.2f} < 临界 {v_crit:.2f} 且 7 天变化 {dv:+.3f} < 0，满足死亡判定条件（宋术 §2 定义2.2）"}
    elif streak >= 3:
        m = {"code": "M-CHRONIC", "name": "慢性胁迫（累积性损伤）", "text": f"连续 {streak} 天 Alert≥2 + 7 天 GXI 变化 {dv:+.3f}，属累积性损伤（>14d 窗）"}
    elif alert >= 3 and streak <= 1 and dv <= -0.02:
        m = {"code": "M-ACUTE", "name": "急性胁迫（突发）", "text": f"Alert 刚升至 3（连续 {streak} 天）且 7 天 GXI 变化 {dv:+.3f}，属 72h 内突发胁迫"}
    elif alert >= 2:
        m = {"code": "M-SUBACUTE", "name": "亚急性/过渡态", "text": f"Alert {alert}，趋势 {v_trend}，尚未确认急性或慢性"}
    else:
        m = {"code": "M-NORMAL", "name": "未达死亡诊断门槛", "text": f"V={V:.2f} ≥ 阈值、Alert {alert}，仅常规监测"}
    n_m = 1 if m["code"] != "M-NORMAL" else 0

    # ---- T 时序 ----
    t_txt = f"7 天 GXI {vals[0]:.2f}→{vals[-1]:.2f}（{dv:+.3f}），连续 Alert≥2 {streak} 天" if vals else "窗口不足"
    t_summary = {"window_x": [round(v, 3) for v in vals], "delta": dv, "trend": v_trend,
                 "alert_streak": streak, "text": t_txt}
    n_t = 1 if len(vals) >= 2 else 0

    # ---- I 受害识别 ----
    # 受害范围：越界参数权重覆盖（越界参数 w_eff 之和 / 活跃参数总权重），无田间调查数据时标注口径
    total_w = sum(float(p.get("w_eff") or 0.0) for p in (gxi.get("params") or []))
    over_w = sum(float(p.get("w_eff") or 0.0) for p in over)
    coverage = round(over_w / total_w, 3) if total_w > 0 else 0.0
    i_summary = {"coverage": coverage, "over_params": [p.get("id") for p in over],
                 "over_names": [p.get("name") for p in over],
                 "note": "无田间调查/遥感数据源：受害范围以越界参数权重覆盖率代理（I 维证据为 1 条，置信度受限）"}
    n_i = 1 if over else 0

    # ---- W 损伤微观 ----
    # 由越界参数的临界比（(value - crit) / (lo/hi - crit) 越接近 1 越不可逆）估计
    w_rows: list[dict[str, Any]] = []
    for p in over:
        v = p.get("value")
        if v is None:
            continue
        lo, hi = p.get("lo"), p.get("hi")
        crit_lo, crit_hi = p.get("crit_lo"), p.get("crit_hi")
        ratio = 0.0
        if crit_hi is not None and hi is not None and float(v) > float(hi) and float(crit_hi) > float(hi):
            ratio = (float(v) - float(hi)) / (float(crit_hi) - float(hi))
        elif crit_lo is not None and lo is not None and float(v) < float(lo) and float(lo) > float(crit_lo):
            ratio = (float(lo) - float(v)) / (float(lo) - float(crit_lo))
        ratio = _clamp01(ratio)
        w_rows.append({"id": p.get("id"), "name": p.get("name"), "ratio": round(ratio, 3),
                       "beyond_crit": bool(ratio >= 1.0)})
    w_max = max([r["ratio"] for r in w_rows], default=0.0)
    w_any_crit = any(r["beyond_crit"] for r in w_rows)
    w_summary = {"params": w_rows, "max_ratio": round(w_max, 3), "any_beyond_crit": w_any_crit,
                 "note": "无解剖/生化检测数据源：以越界参数到临界值(lo/hi→crit)的归一化距离代理微观损伤；≥1 视为达临界"}
    n_w = 1 if w_rows else 0

    # ---- 综合：可逆性（宋术 §6.2.2）+ Alert_death（§6.4.2） ----
    # 2026-12-21：可逆性判定抽到 engine/songshu_rev.py::evaluate_reversibility，decide() 与这里共用同一函数，
    # 保证「decide 闸门用的可逆性」与「看板宋术卡展示的可逆性」永远一致。
    from ..songshu_rev import evaluate_reversibility
    _rev = evaluate_reversibility(gxi, alert, [{"gxi": g} for g in vals], params)
    reversibility, reversibility_cn = _rev["code"], _rev["cn"]
    alert_death = 3 if V < v_crit else (2 if V < v_alert else (1 if V < 0.70 else 0))
    # 证据链完整度（宋术 §6.3.2；最低证据数 [D,M,T,I,W]=[3,2,2,2,2]）
    req = {"D": 3, "M": 2, "T": 2, "I": 2, "W": 2}
    got = {"D": n_d, "M": n_m, "T": n_t, "I": n_i, "W": n_w}
    chain = 1.0
    for k in req:
        chain *= min(1.0, got[k] / req[k])
    # 置信度 C：证据链完整度 × 数据覆盖（活跃参数中已观测比例） × 告警一致性
    obs_ratio = float(gxi.get("coverage") or 0.0)
    C = round(_clamp01(chain * (0.5 + 0.5 * obs_ratio)), 3)
    # 宋术 §L：C>=0.85 标准签发；0.60-0.85 暂定；<0.60 仅取证
    grade = "标准签发" if C >= 0.85 else ("暂定签发" if C >= 0.60 else "仅取证")
    return {
        "module": "songshu", "version": "SS-PC-0.1",
        "V": round(V, 4), "V_trend": v_trend, "delta": round(dv, 4), "alert_death": alert_death,
        "reversibility": reversibility, "reversibility_cn": reversibility_cn,
        "D": d_summary, "M": m, "T": t_summary, "I": i_summary, "W": w_summary,
        "evidence": {"required": req, "got": got, "chain": round(chain, 4), "confidence": round(C, 4), "grade": grade,
                     "coverage": round(obs_ratio, 3)},
        "note": "宋术消亡诊断派生视图：只读评估结果，不进 snapshot/decision 哈希；V(t) 以 GXI 映射；无调查/施药数据，证据链完整度受限。",
    }
