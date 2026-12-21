"""华术（Φ₂ 外部）：五相介入结构。纯函数，只读 result + params。

来源：徐农分华术 §2（五相映射）、§5（五相介入建模）、§7.2（气阳四象→介入时机约束）、§8（小麦/水稻/番茄/苹果五相权重）。
本实现取"可解释的轻量版"：
  1) 每条动作按其优先级/时限/类型/参数通道映射到一个主导相（虎/鹿/熊/猿/鹤），
     并给出五相权重向量 alpha（优先取物候阶段的作物表，缺失时按动作语义+Alert 推导）；
  2) 用气阳四象做介入窗口门控（风>5m/s 不喷雾、雨前 24h 推叶面、降温预警提前防冻、高温避中午）；
  3) 给出可执行节奏建议（窗口/强度/后续衔接相），不改变动作本身，不影响哈希。
"""
from __future__ import annotations

from typing import Any

PHASES = ("hu", "lu", "xiong", "yuan", "he")
PHASE_CN = {"hu": "虎相·急救", "lu": "鹿相·精准", "xiong": "熊相·持续", "yuan": "猿相·协同", "he": "鹤相·调和"}
# 通道/动作前缀 → 默认主导相（动作库缺省；可由动作的 huashu 字段覆盖）
CHANNEL_PHASE = {"L": "lu", "C": "xiong", "M": "hu", "T": "hu", "IN": "xiong"}


def _alert_phase(alert: int) -> str:
    return {3: "hu", 2: "hu", 1: "lu", 0: "xiong"}.get(int(alert), "xiong")


def _action_phase(a: dict[str, Any], alert: int) -> str:
    """主导相：Alert 3/2 的一线动作进虎相（急救）；其余按动作代码/语义。"""
    code = str(a.get("code", ""))
    kind = a.get("kind", "field")
    prio = a.get("priority", "P3")
    if kind == "input_declaration":
        return "he" if alert <= 1 else "lu"  # 需求声明：温和走调和，急则精准
    if alert >= 2:
        return "hu"
    if code.endswith("T06") or code.endswith("M01") or code.endswith("T01"):
        return "hu" if prio == "P0" else "lu"
    if code.endswith("C03") or code.endswith("C04") or code.endswith("C05"):
        return "xiong"
    if code.endswith("L03") or code.endswith("T07") or code.endswith("T08"):
        return "lu"
    return "xiong"


def _weights(stage_weights: dict[str, Any] | None, stage_name: str, dom_phase: str, alert: int) -> list[float]:
    """五相权重 alpha（和为 1）：优先生物候表；无表时按主导相 + Alert 生成。"""
    if isinstance(stage_weights, dict):
        for k, v in stage_weights.items():
            if k == stage_name or k in (stage_name,):
                pass
        # 表键是阶段名或 stage_code，遍历找匹配
        for key, row in stage_weights.items():
            if isinstance(row, dict) and (key == stage_name or row.get("name") == stage_name):
                vec = [float(row.get(p, 0.0)) for p in PHASES]
                if sum(vec) > 0:
                    s = sum(vec)
                    return [round(x / s, 4) for x in vec]
    base = {"hu": 0.12, "lu": 0.25, "xiong": 0.35, "yuan": 0.15, "he": 0.13}
    if alert >= 3:
        base = {"hu": 0.40, "lu": 0.20, "xiong": 0.20, "yuan": 0.12, "he": 0.08}
    elif alert == 2:
        base = {"hu": 0.30, "lu": 0.28, "xiong": 0.22, "yuan": 0.12, "he": 0.08}
    elif alert == 1:
        base = {"hu": 0.10, "lu": 0.35, "xiong": 0.30, "yuan": 0.13, "he": 0.12}
    # 主导相抬升
    base[dom_phase] = base.get(dom_phase, 0.1) + 0.12
    s = sum(base.values())
    return [round(base[p] / s, 4) for p in PHASES]


def build_huashu(result: dict[str, Any], params: dict[str, Any] | None = None) -> dict[str, Any]:
    """华术派生视图：每动作的介入结构 + 四象窗口门控 + 节奏建议。

    params（profiles/base.json specialize.huashu，可覆盖）：
      stage_weights: {阶段名: {hu,lu,xiong,yuan,he}}
      gates: {wind_speed_max_spray, rain_24h_mm_defer_leaf, cold_drop_c_advance, heat_c_avoid_noon}
    """
    snap = result.get("snapshot", {})
    drv = result.get("drivers", {})
    dec = result.get("decision", {})
    alert = int(dec.get("alert", 0))
    stage = str(snap.get("stage_name", ""))
    params = params or {}
    gates = params.get("gates", {}) or {}

    # 四象门控输入（全部来自快照/驱动，缺失即不触发）
    wind = snap.get("wind_max") or snap.get("wind_ms") or 0.0
    precip = snap.get("precip_h") or 0.0
    t_max = snap.get("t_max") or snap.get("t_air") or 0.0
    t_min = snap.get("t_min") or snap.get("t_air") or 0.0
    xi = drv.get("xiang", {})
    rain_pct = (xi.get("rain") or {}).get("pct", 0.0) if isinstance(xi.get("rain"), dict) else 0.0
    thunder_alert = (xi.get("thunder") or {}).get("alert", 0) if isinstance(xi.get("thunder"), dict) else 0
    electric_alert = (xi.get("electric") or {}).get("alert", 0) if isinstance(xi.get("electric"), dict) else 0
    g_wind = float(gates.get("wind_speed_max_spray", 5.0))
    g_rain = float(gates.get("rain_24h_mm_defer_leaf", 10.0))
    g_cold = float(gates.get("cold_drop_c_advance", 8.0))
    g_heat = float(gates.get("heat_c_avoid_noon", 32.0))

    gate_events: list[dict[str, Any]] = []
    if wind > g_wind:
        gate_events.append({"code": "HS-G1", "phase": "hu", "rule": f"风速 {wind:.1f} m/s > {g_wind:.0f} m/s：暂停叶面喷雾，改土壤/沟渠介入"})
    if precip >= g_rain or rain_pct >= 75:
        gate_events.append({"code": "HS-G2", "phase": "hu", "rule": f"降水 {precip:.1f} mm/h（雨象 P{rain_pct:.0f}）：推迟叶面施药，提前清沟排水（虎相）"})
    if t_min <= g_cold or thunder_alert >= 1:
        gate_events.append({"code": "HS-G3", "phase": "hu", "rule": f"最低温 {t_min:.1f} ℃ / 雷象预警 {thunder_alert}：提前防冻（虎相前置）"})
    if t_max >= g_heat or electric_alert >= 2:
        gate_events.append({"code": "HS-G4", "phase": "lu", "rule": f"最高温 {t_max:.1f} ℃ / 电象预警 {electric_alert}：避开正午，改清晨/傍晚介入（鹿相）"})

    actions_out: list[dict[str, Any]] = []
    for a in dec.get("actions", []) or []:
        code = str(a.get("code", ""))
        dom = _action_phase(a, alert)
        alpha = _weights(params.get("stage_weights"), stage, dom, alert)
        prio = str(a.get("priority", "P3"))
        resp_h = a.get("response_h")
        exec_h = a.get("exec_h")
        # 节奏：按时限定介入强度/窗口
        if prio == "P0" or (resp_h is not None and resp_h <= 1):
            rhythm = {"window_h": 1, "intensity": "★★★★★", "mode": "急救（<1h 响应，6h 内完成）"}
            follow = "xiong" if dom == "hu" else dom
        elif resp_h is not None and resp_h <= 4:
            rhythm = {"window_h": int(resp_h), "intensity": "★★★★☆", "mode": "精准（4h 响应，当日完成）"}
            follow = "lu"
        else:
            rhythm = {"window_h": 24, "intensity": "★★★☆☆", "mode": "常规（24h 内完成）"}
            follow = "xiong"
        # 路径：按动作类型给默认介入路径（华术 §5）
        if a.get("kind") == "input_declaration":
            path = "需求声明→药疗选品；路径由药疗/华术联合定（叶面/灌根/土施）"
        elif "排水" in str(a.get("name", "")) or "清沟" in str(a.get("name", "")):
            path = "田间沟渠（土壤/根际）"
        elif "冠层" in str(a.get("name", "")) or "遮阳" in str(a.get("name", "")):
            path = "冠层/设施结构"
        else:
            path = "田间作业"
        actions_out.append({
            "seq": a.get("seq"), "code": code, "name": a.get("name", ""),
            "phase": dom, "phase_cn": PHASE_CN.get(dom, dom),
            "alpha": dict(zip(PHASES, alpha)),
            "rhythm": rhythm, "path": path, "follow_phase": follow,
            "follow_phase_cn": PHASE_CN.get(follow, follow),
        })

    # 阶段主导相（权重最大者）
    stage_alpha = _weights(params.get("stage_weights"), stage, _alert_phase(alert), alert)
    dom_stage = PHASES[max(range(5), key=lambda i: stage_alpha[i])]
    return {
        "module": "huashu", "version": "HS-PC-0.1",
        "stage": stage, "alert": alert,
        "dominant_phase": dom_stage, "dominant_phase_cn": PHASE_CN[dom_stage],
        "stage_alpha": dict(zip(PHASES, stage_alpha)),
        "gates": gate_events,
        "actions": actions_out,
        "note": "介入结构派生视图：只读评估结果，不进 snapshot/decision 哈希；需求声明不指定产品与剂量。",
    }
