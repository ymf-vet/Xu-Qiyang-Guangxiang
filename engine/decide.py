"""④ 决策输出：Alert 合成与滞回 → 优先级/时限/确认方式 → 动作清单 → 单据（Y-*）。

口径出处：
- Alert = max(Alert_GXI, Alert_D)（光相 §D.3.3）；Alert_GXI 内部再取 max(分档, D_dev, 越界覆盖)
- 滞回：升级即时；降级需连续 n=2 次满足 GXI ≥ 阈值 + 0.02 且无越界（光相 §D.3.3）
- 优先级/时限：气阳 §H.2（0→P3 周期；1→P2 ≤24h；2→P1 ≤6h；3→P0 ≤1h）；
  光相 §D.3.4 对 Alert=2 更严口径为 4h，本引擎取较严值 4h（仍满足气阳 ≤6h）
- 目标值：p_tgt = clip(v, lo + ρr, hi − ρr)，ρ=0.25（光相 §D.4.1）
- 投入品：只生成“需求声明”，不指定产品与剂量（光相 §D.4.2 / 立项边界）
"""

from __future__ import annotations

from typing import Any

from .drivers import XIANG, XIANG_CN
from .songshu_rev import evaluate_reversibility

# 宋术闸门（A1，2026-12-21）：可逆性 → 动作/单据闸门。口径出处：
#   宋术 §6.2.2 预警-止损决策；§6.4.2 Alert_death；附录D SS-C-001..003（V_crit 0.20 / V_rescue 0.35）；
#   药疗 §7.3「局部止损+改种」；华术 §7.3 / F.5.2「不可逆 → 放弃介入，记录归档（A 单）」。
REV_CONTAIN_REASON = "宋术可逆性=局部止损：停止增量投入（宋术 §6.2.2 / 药疗 §7.3）"
REV_STOP_REASON = "宋术可逆性=放弃/改种：无介入，仅记录归档（华术 §7.3 / E.2 A 单）"


def _rev_params() -> dict[str, Any]:
    """宋术可逆性参数（profiles/specialize.json songshu 段；不进 profile_hash）。"""
    try:
        import json
        from pathlib import Path
        p = Path(__file__).resolve().parents[1] / "profiles" / "specialize.json"
        if p.exists():
            return (json.loads(p.read_text(encoding="utf-8")) or {}).get("songshu", {}) or {}
    except Exception:
        pass
    return {}

PRIORITY = {0: "P3", 1: "P2", 2: "P1", 3: "P0"}
RESPONSE_H = {0: None, 1: 24, 2: 4, 3: 1}
EXEC_H = {0: None, 1: 48, 2: 24, 3: 6}
RECEIPT_H = {0: 24, 1: 24, 2: 12, 3: 3}
# 确认方式表（0-3）对齐既有实现（光相 D.3.4 + 气阳 H.2 并集）：Alert 2 人工确认（可预授权）、Alert 3 必须人工确认。
# 2026-12-17 SLA 定稿：Alert 2 时限取更严 4h（气阳 ≤6h vs 光相 4h）；气阳 P0/P1 自动签发仅指气阳单自身签发，光相总单 Alert 3 必须人工确认。
CONFIRM = {0: "自动", 1: "自动", 2: "人工确认（可预授权）", 3: "必须人工确认"}
CONFIRM_STRICT = {"自动": "人工确认（可预授权）", "人工确认（可预授权）": "必须人工确认", "必须人工确认": "必须人工确认"}
STATE_CN = {0: "感知舒适", 1: "轻度偏差", 2: "中度胁迫", 3: "严重胁迫"}
ORDER_TYPES = {"Y-S": "节气单", "Y-F": "预报单", "Y-W": "预警单", "Y-O": "作业单", "Y-E": "应急单", "Y-R": "复盘单"}
SCENE_CN = {"field": "露地", "facility": "设施", "both": "通用"}
SCENES = ("field", "facility", "both")

COMPOUND_ACTIONS = {
    "dry_hot_wind": ["GX-ACT-T01", "GX-ACT-T08", "GX-ACT-C05"],
    "storm_convection": ["GX-ACT-T06", "GX-ACT-C03"],
    "cold_wave_wind": ["GX-ACT-T02", "GX-ACT-M01"],
    "severe_convection_heat": ["GX-ACT-T03", "GX-ACT-T01"],
}


def gxi_band_threshold(alert: int, bands: dict[str, float]) -> float:
    """该等级对应的 GXI 下界（用于滞回裕度判断）。"""
    if alert <= 0:
        return bands["gxi_0"]
    if alert == 1:
        return bands["gxi_1"]
    if alert == 2:
        return bands["gxi_2"]
    return 0.0


def hysteresis_step(
    raw_alert: int,
    cur_alert: int,
    gxi: float,
    bands: dict[str, float],
    override_alert: int,
    alert_d: int,
    n: int = 2,
    margin: float = 0.02,
    pending: int = 0,
) -> tuple[int, int]:
    """光相 §D.3.3 滞回：升级即时；降级需连续 n 次 GXI ≥ 目标档阈值 + margin 且无越界。"""
    if raw_alert >= cur_alert:
        return raw_alert, 0
    thr = gxi_band_threshold(raw_alert, bands)
    margin_ok = gxi >= thr + margin
    no_override = override_alert == 0
    d_ok = alert_d <= raw_alert
    if margin_ok and no_override and d_ok:
        pending += 1
        if pending >= n:
            return raw_alert, 0
        return cur_alert, pending
    return cur_alert, 0


def target_value(
    v: float, lo: float | None, hi: float | None, crit_lo: float | None, crit_hi: float | None = None, rho: float = 0.25
) -> float | None:
    """D.4.1：向区间中心收缩 ρ 后的最近点；单侧范围只对有限一侧收缩。"""
    if lo is not None and hi is not None:
        r = 0.5 * (hi - lo)
        a, b = lo + rho * r, hi - rho * r
        return min(max(v, a), b)
    if lo is not None and hi is None:
        r = (lo - crit_lo) if crit_lo is not None else abs(lo)
        a = lo + rho * r
        return max(v, a)
    if lo is None and hi is not None:
        r = (crit_hi - hi) if crit_hi is not None else abs(hi)
        b = hi - rho * r
        return min(v, b)
    return None


def _fmt(v: Any, nd: int = 1) -> str:
    if v is None:
        return "—"
    if isinstance(v, float):
        return f"{v:.{nd}f}"
    return str(v)


def scene_allows(meta: dict[str, Any], site_scene: str) -> bool:
    """动作场景是否适用于地块场景（both 恒适用；site_scene 为 both 时不限）。"""
    if site_scene in ("", "both", None):
        return True
    return meta.get("scene", "both") in ("both", site_scene)


def build_actions(
    snap: dict[str, Any],
    prof: dict[str, Any],
    gxi_res: dict[str, Any],
    drv_res: dict[str, Any],
    final_alert: int,
    s0_degraded: bool,
    reversibility: str = "RESCUE",
) -> dict[str, Any]:
    lib = prof["action_library"]
    param_actions = prof["param_actions"]
    rho = prof["gxi"]["rho"]
    site_scene = prof.get("site", {}).get("scene", "both")
    candidates: dict[str, dict[str, Any]] = {}
    order: list[str] = []
    suppressed: list[dict[str, Any]] = []

    def _suppress(code: str, meta: dict[str, Any], reason: str, sub: str | None) -> None:
        if any(s["code"] == code for s in suppressed):
            return
        suppressed.append({
            "code": code, "name": meta["name"], "scene": meta.get("scene", "both"),
            "substitute": sub, "reason": reason,
        })

    def add(code: str, reason: str, target: dict[str, Any] | None = None, severity: float = 0.0) -> None:
        if code not in lib:
            return
        meta = lib[code]
        # 宋术可逆性闸门（A1，2026-12-21）：STOP=放弃/改种 → 无介入（华术 §7.3 / E.2 A 单「无介入，仅记录」）；
        # CONTAIN=局部止损 → 停止增量投入：投入品需求声明（药疗 Φ₂）全部抑制（药疗 §7.3「局部止损+改种」/「放弃药疗」）。
        if reversibility == "STOP":
            _suppress(code, meta, REV_STOP_REASON, None)
            return
        if reversibility == "CONTAIN" and meta.get("kind") == "input_declaration":
            _suppress(code, meta, REV_CONTAIN_REASON, None)
            return
        orig: str | None = None
        note = ""
        if not scene_allows(meta, site_scene):
            sub = meta.get("substitute")
            if sub and sub in lib and scene_allows(lib[sub], site_scene):
                orig = code
                orig_scene = meta.get("scene", "both")
                _suppress(code, meta, reason, sub)
                code = sub
                meta = lib[code]
                note = f"（{SCENE_CN.get(site_scene, site_scene)}替代{SCENE_CN.get(orig_scene, orig_scene)}动作 {orig}「{lib[orig]['name']}」）"
            else:
                _suppress(code, meta, reason, None)
                return
        if code not in candidates:
            candidates[code] = {
                "code": code, "name": meta["name"], "channel": meta["channel"], "target": meta["target"],
                "side_effect": meta["side_effect"], "kind": meta["kind"], "scene": meta.get("scene", "both"),
                "executor": meta["executor"], "guard": meta["guard"], "reasons": [], "targets": [], "severity": 0.0,
            }
            order.append(code)
        c = candidates[code]
        # 同一触发只保留一条原因；带“替代”说明的版本优先
        if note:
            full = reason + note
            replaced = False
            for i, r in enumerate(c["reasons"]):
                if r == reason:
                    c["reasons"][i] = full
                    replaced = True
                    break
                if r.startswith(reason + "（"):
                    replaced = True
                    break
            if not replaced:
                c["reasons"].append(full)
        elif not any(r == reason or r.startswith(reason + "（") for r in c["reasons"]):
            c["reasons"].append(reason)
        if orig and orig not in c.setdefault("substituted_from", []):
            c["substituted_from"].append(orig)
        if target is not None and target not in c["targets"]:
            c["targets"].append(target)
        c["severity"] = max(c["severity"], severity)

    # 1) 参数偏离/越界驱动（2026-12-17 约定：偏离动作门限，0<d<d_min 只进监测提示）
    d_min = float((prof.get("gxi", {}).get("action_gate") or {}).get("d_min", 0.30))
    gentle_devs: list[dict[str, Any]] = []
    for r in gxi_res["params"]:
        if r.get("status") not in ("偏离", "越界"):
            continue
        side = r["side"]
        tgt = target_value(r["value"], r["lo"], r["hi"], r["crit_lo"], r["crit_hi"], rho)
        tinfo = {
            "param": r["id"], "name": r["name"], "value": r["value"], "unit": r["unit"],
            "lo": r["lo"], "hi": r["hi"], "target": tgt,
        }
        rel = "低于" if side == "low" else "高于"
        rng = f"[{_fmt(r['lo'])}, {_fmt(r['hi']) if r['hi'] is not None else '∞'}]"
        reason = f"{r['name']} {_fmt(r['value'])} {r['unit']} {rel}适宜范围 {rng}（h={r['h']:.2f}，d={r['d']:.2f}）"
        d_raw = float(r.get("d_raw", r["d"]))
        beyond = r.get("status") == "越界" or d_raw > 1.0
        if not beyond and float(r["d"]) < d_min:
            gentle_devs.append({
                "param": r["id"], "name": r["name"], "value": r["value"], "unit": r["unit"],
                "side": side, "d": float(r["d"]), "h": float(r["h"]), "reason": reason,
            })
            continue
        codes = param_actions.get(r["id"], {}).get(side, [])
        for code in codes:
            add(code, reason, tinfo, severity=float(r["d"]))

    # 2) 四象预警驱动
    da = prof["driver_actions"]
    for x in XIANG:
        info = drv_res["xiang"][x]
        a = info["alert"]
        if a < 1:
            continue
        reason = f"{XIANG_CN[x]}预警 {a} 级（气候分位 P{info['pct']:.0f}，阈值判级 {info['alert_threshold']}）"
        if info["reason"]:
            reason += f"：{info['reason']}"
        if x == "wind":
            codes = da["wind"].get(str(a), da["wind"].get("1", []))
        elif x == "rain":
            codes = da["rain"].get(str(a), da["rain"].get("1", []))
        elif x == "thunder":
            codes = []
            th = prof["thresholds_by_stage"][snap["stage_code"]]
            cold_on = snap.get("t_min") is not None and snap["t_min"] <= th["t_low"][0]
            heat_on = snap.get("t_mean") is not None and snap["t_mean"] >= th["t_high"][0]
            if not (cold_on or heat_on):
                # 未达阈值但分位触发：看热害/冷害哪一项贡献更大
                heat_v = info["terms"][0]["value"]
                cold_v = info["terms"][1]["value"]
                cold_on, heat_on = cold_v < heat_v, heat_v <= cold_v
            if cold_on:
                codes += da.get("thunder_cold", [])
            if heat_on:
                codes += da.get("thunder_heat", [])
        else:  # electric
            codes = []
            if info["pct"] <= 25:
                codes += da.get("electric_low", [])
            if a >= 2:
                codes += da.get("electric_high", [])
        for code in codes:
            add(code, reason, None, severity=float(a))

    # 3) 复合触发驱动
    for c in drv_res.get("compound_today", []):
        tag = "（持续 2 周期，等级 +1）" if c["id"] in drv_res.get("compound_sustained", []) else ""
        for code in COMPOUND_ACTIONS.get(c["id"], []):
            add(code, f"复合触发：{c['name']}{tag}", None, severity=2.0)

    # 4) 无动作 → 常规监测；Alert 0 追加阶段常规农事
    routine: list[dict[str, Any]] = []
    if not candidates:
        rm = prof["routine_monitor"]
        routine.append({"code": rm["code"], "name": rm["name"], "note": rm["note"]})
    if final_alert == 0:
        for r in prof.get("routine_by_stage", {}).get(snap["stage_code"], []):
            routine.append({"code": "ROUTINE-STAGE", "name": r["name"], "note": r["note"]})

    # 5) 排序、编号、补全优先级/时限
    ordered = sorted(
        (candidates[c] for c in order),
        key=lambda c: (-c["severity"], order.index(c["code"])),
    )
    actions: list[dict[str, Any]] = []
    doc_type = "Y-F" if final_alert == 0 else ("Y-E" if final_alert == 3 else "Y-O")
    for i, c in enumerate(ordered, 1):
        act = dict(c)
        act["seq"] = f"A-{i:02d}"
        act["priority"] = PRIORITY[final_alert]
        act["response_h"] = RESPONSE_H[final_alert]
        act["exec_h"] = EXEC_H[final_alert]
        act["receipt_h"] = RECEIPT_H[final_alert]
        act["confirm"] = CONFIRM[final_alert]
        act["doc_type"] = doc_type
        if act["kind"] == "input_declaration":
            tgt_txt = "；".join(
                f"{t['name']} 目标 {_fmt(t['target'])} {t['unit']}" for t in act["targets"]
            ) or act["target"]
            act["demand"] = f"需求声明：{tgt_txt}（不指定产品与剂量，移交药疗 Φ₂）"
            # 结构化需求声明（2026-12-17，光相 D.4.5 → 药疗 Φ₂ 字段级接口）
            pharm = prof.get("pharma_interface") or {}
            ts = act["targets"] or []
            t0 = ts[0] if ts else {}
            act["demand_schema"] = {
                "demand_id": f"DM-{snap.get('region_code', '000')}-{snap['date'].replace('-', '')}-{act['code']}",
                "target_param": t0.get("param") or act.get("target"),
                "param_name": t0.get("name") or act.get("target"),
                "observed_value": t0.get("value"),
                "target_value": t0.get("target"),
                "unit": t0.get("unit"),
                "side": t0.get("side") or act.get("side"),
                "constraint": {"step_max": pharm.get("step_max"), "phi_h": pharm.get("phi_h"), "mrl": pharm.get("mrl")},
                "requested_by": f"GXD-{snap.get('site_id', '')}-{snap['date'].replace('-', '')}-001",
                "deadline": assess_time if False else snap.get("assess_time"),
                "status": pharm.get("default_status", "OPEN"),
                "route": "药疗 Φ₂（选产品与剂量）/ 华术 Φ₂（介入节律）",
            }
        if act["targets"]:
            act["acceptance"] = "；".join(
                f"{t['name']} 回到目标 {_fmt(t['target'])} {t['unit']} 的收缩区间（ρ={rho}）"
                for t in act["targets"]
            )
        else:
            act["acceptance"] = "按动作库目标与守卫条件复核（见验收单 Y-R）"
        actions.append(act)

    demand = [a for a in actions if a["kind"] == "input_declaration"]
    field = [a for a in actions if a["kind"] != "input_declaration"]
    if s0_degraded:
        actions = []
        demand = []
        field = []
        suppressed = []
        routine = [{"code": "S0-DEGRADED", "name": "数据缺测率超限：仅归档，不签发预警与作业单，先补测/检修", "note": "QYP-L0-G-13"}]

    return {
        "actions": actions, "field_actions": field, "demand_declarations": demand,
        "routine": routine, "suppressed": suppressed, "gentle_devs": gentle_devs,
    }


# 二十四节气（近似固定日期；气阳 §4 节气单 Y-S 用；再冷/无库时用日序兜底）
_SOLAR_TERMS = [
    (1, 6, "小寒"), (1, 20, "大寒"), (2, 4, "立春"), (2, 19, "雨水"),
    (3, 5, "惊蛰"), (3, 20, "春分"), (4, 5, "清明"), (4, 20, "谷雨"),
    (5, 6, "立夏"), (5, 21, "小满"), (6, 6, "芒种"), (6, 21, "夏至"),
    (7, 7, "小暑"), (7, 23, "大暑"), (8, 7, "立秋"), (8, 23, "处暑"),
    (9, 8, "白露"), (9, 23, "秋分"), (10, 8, "寒露"), (10, 23, "霜降"),
    (11, 8, "立冬"), (11, 22, "小雪"), (12, 7, "大雪"), (12, 22, "冬至"),
]


def solar_term_for(date_str: str) -> str:
    y, m, d = (int(x) for x in date_str.split("-"))
    cur = "冬至"
    for mm, dd, name in _SOLAR_TERMS:
        if (m, d) >= (mm, dd):
            cur = name
        else:
            break
    return cur


def is_solar_term_day(date_str: str) -> bool:
    """当日是否为节气交接日（近似固定日期表）。"""
    try:
        _, m, d = (int(x) for x in date_str.split("-"))
    except Exception:
        return False
    return any(mm == m and dd == d for mm, dd, _ in _SOLAR_TERMS)


def build_orders(
    snap: dict[str, Any],
    prof: dict[str, Any],
    final_alert: int,
    actions: list[dict[str, Any]],
    s0_degraded: bool,
    assess_time: str,
    is_solar_term: bool = False,
    reversibility: str = "RESCUE",
) -> list[dict[str, Any]]:
    if s0_degraded:
        return []
    region = snap.get("region_code", "000")
    ymd = snap["date"].replace("-", "")
    site = prof["site"]

    def oid(t: str) -> str:
        return f"QY-{t}-{region}-{ymd}-001"

    term = solar_term_for(snap["date"])
    def solar_extra() -> dict[str, Any]:
        return {"solar_term": term, "is_solar_term": is_solar_term,
                "note": "节气单：节气交接基线（Y-S→Y-F→触发→Y-W→派生 Y-O / 升级 Y-E；事后 → Y-R）"}

    base = {
        "target": f"{site['name']}·{prof['crop_name']}示例田块",
        "crop": prof["crop_name"],
        "variety": prof["variety"],
        "stage": f"{snap['stage_name']}（GDD {snap['gdd_cum']:.0f} ℃·d）",
        "param_cluster": f"{prof['pack_id']} / {prof['status'].split('：')[0]}",
        "issued_at": assess_time,
        "alert_level": final_alert,
        "priority": PRIORITY[final_alert],
        "valid_from": assess_time,
        "valid_to": "事件结束 / 下一评估周期",
    }
    codes = [a["code"] for a in actions]

    def make(t: str, parent: str | None, extra: dict[str, Any] | None = None) -> dict[str, Any]:
        o = dict(base)
        o.update({
            "order_id": oid(t), "type": t, "type_name": ORDER_TYPES[t], "parent_id": parent,
            "response_h": RESPONSE_H[final_alert], "confirm": CONFIRM[final_alert],
            "actions": codes if t in ("Y-O", "Y-E") else [],
        })
        if extra:
            o.update(extra)
        return o

    ys = make("Y-S", None, solar_extra()) if is_solar_term else None
    base_orders: list[dict[str, Any]]
    if final_alert == 0:
        base_orders = [make("Y-F", None, {"note": "常规预报单：无预警触发，仅归档并附阶段常规农事"})]
    else:
        yf = make("Y-F", None)
        yw = make("Y-W", yf["order_id"], {"trigger": "Alert ≥ 1：四象分位/阈值或 GXI 越界"})
        if final_alert == 3:
            _trig = "Alert = 3：严重胁迫，紧急处置，同步 Φ₄ 损失评估与宋术登记"
            if reversibility == "CONTAIN":
                # 宋术 §6.2.2 / 药疗 §7.3：局部止损——止损与改种并行，停止增量投入
                _trig += "；宋术：局部止损（停止增量投入，止损与改种并行）"
            elif reversibility == "STOP":
                # 华术 §7.3 / E.2 A 单：不可逆 → 无介入，仅记录归档
                _trig += "；宋术：放弃/改种（无介入，仅记录归档）"
            ye = make("Y-E", yw["order_id"], {"trigger": _trig})
            base_orders = [yf, yw, ye]
        else:
            yo = make("Y-O", yw["order_id"], {"trigger": "由 Y-W 派生：按动作清单执行并回执"})
            base_orders = [yf, yw, yo]
    if ys is not None:
        base_orders.insert(0, ys)
    return base_orders


def decide(
    snap: dict[str, Any],
    prof: dict[str, Any],
    gxi_res: dict[str, Any],
    drv_res: dict[str, Any],
    state: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], dict[str, Any]]:
    """单日决策。state 为滞回/复合持续状态（跨日传递）；返回 (decision, new_state)。"""
    state = dict(state or {})
    gcfg = prof["gxi"]
    hcfg = gcfg["hysteresis"]
    bands = gcfg["bands"]

    alert_override = gxi_res.get("alert_override", 0)
    raw_alert = max(gxi_res["alert_gxi"], drv_res["alert_d"], alert_override)  # 2026-12-17：显式并入 Alert_override，不叠加
    cur_alert = state.get("alert", raw_alert)
    pending = state.get("pending_downgrade", 0)

    if snap.get("degraded_s0"):
        final_alert, pending = 0, 0
        hyst = {"applied": True, "note": "S0 降级：缺测率超限，强制仅归档（不签发预警）", "raw_alert": raw_alert, "state_alert": cur_alert}
    else:
        final_alert, pending = hysteresis_step(
            raw_alert, cur_alert, gxi_res["gxi"], bands, gxi_res["alert_override"], drv_res["alert_d"],
            n=hcfg["n"], margin=hcfg["margin"], pending=pending,
        )
        hyst = {
            "applied": final_alert != raw_alert,
            "note": "升级即时生效" if raw_alert >= cur_alert else ("降级需连续 n=2 次且 GXI≥阈值+0.02、无越界" if final_alert == raw_alert else "降级滞回中：保留上一等级"),
            "raw_alert": raw_alert, "state_alert": cur_alert, "pending_downgrade": pending,
        }

    # 宋术可逆性（A1，2026-12-21）：decide 先读宋术（V / ΔV / W 临界 → RESCUE/CONTAIN/STOP），
    # 作为动作集合与单据的闸门；Alert 等级语义不变（宋术只改动作/单据，不改 alert）。
    _hist = list(state.get("gxi_hist") or [])
    _win = [{"gxi": g} for g in _hist] + [{"gxi": gxi_res.get("gxi")}]
    rev = evaluate_reversibility(gxi_res, final_alert, _win, _rev_params())
    s0_flag = bool(snap.get("degraded_s0"))
    acts = build_actions(snap, prof, gxi_res, drv_res, final_alert, s0_flag, reversibility=rev["code"])
    # 轻微偏离（0<d<d_min）只进 routine 监测提示，不生成农事动作（2026-12-17 约定）
    for g in acts.get("gentle_devs", []):
        acts["routine"].append({
            "code": "PARAM-DEV",
            "name": f"{g['name']} {'偏低' if g['side'] == 'low' else '偏高'}",
            "note": f"{g['reason']}（d={g['d']:.2f} 未达动作门限，仅监测）",
        })
    if not s0_flag and rev["code"] == "STOP":
        # 宋术 §6.2.2 / 华术 §7.3：不可逆 → 放弃介入，仅记录归档（不签发抢救动作）
        acts["routine"].append({
            "code": "SONGSHU-STOP",
            "name": "宋术判定不可逆：放弃抢救，转清园/改种（仅记录归档）",
            "note": f"V={rev['V']:.3f} < V_crit {rev['v_crit']:.2f} 且 7 天 ΔV={rev['delta']:+.3f} < 0（宋术 §2 定义 2.2 死亡判定）",
        })
    orders = build_orders(snap, prof, final_alert, acts["actions"], s0_flag, snap["assess_time"],
                          is_solar_term=is_solar_term_day(snap["date"]), reversibility=rev["code"])

    # ---- 代理数据降级（03 §3 约定 5）：越界偏差已封顶；确认方式升一级 + 强制现场复核 ----
    s0 = bool(snap.get("degraded_s0"))
    proxy_caveats: list[dict[str, Any]] = []
    for r in gxi_res["params"]:
        if r.get("proxy") and (r.get("proxy_capped") or r.get("status") == "越界") and not s0:
            proxy_caveats.append({
                "param": r["id"], "name": r["name"], "value": r["value"], "unit": r["unit"],
                "status": r["status"], "d_raw": r.get("d_raw", r["d"]), "d_used": r["d"],
                "proxy_capped": bool(r.get("proxy_capped")),
                "data_source": r.get("data_source", "era5_0_7cm"),
                "note": r.get("obs_note", ""),
            })
    base_confirm = CONFIRM[final_alert]
    confirm = base_confirm
    if proxy_caveats and prof["gxi"].get("proxy", {}).get("confirm_strict", True):
        confirm = CONFIRM_STRICT[base_confirm]
        if confirm != base_confirm:
            for a in acts["actions"]:
                a["confirm"] = confirm
            for o in orders:
                o["confirm"] = confirm
        acts["routine"].append({
            "code": "DATA-CHECK-SOIL",
            "name": "现场实测复核土壤墒情（代理数据越界，确认前完成）",
            "note": f"数据源 {proxy_caveats[0]['data_source']}（代理）；越界偏差已封顶 d={gxi_res.get('proxy_d_cap', 1.0):.1f}",
        })

    # 复盘单 Y-R（2026-12-17）：前一日为警报（prev_alert ≥ 1）而本日降为 0 → 事件结束，生成复盘单
    prev_alert = int(state.get("alert", final_alert)) if state else final_alert
    yr_extra = None
    yr_parent = None
    if prev_alert >= 1 and final_alert == 0:
        yr_parent = f"QY-Y-W-{snap.get('region_code', '000')}-{snap['date'].replace('-', '')}-001"
        yr_extra = {"trigger": "复盘单：前一日 Alert ≥ 1，本日降为 0（事件结束）→ 复盘回写参数集群（Y-R）",
                    "prev_alert": prev_alert}
    if yr_extra is not None:
        # 用 build_orders 的单据基座复制字段（type=Y-R），order_id 唯一
        base = {}
        if orders:
            base = {k: v for k, v in orders[0].items() if k not in ("order_id", "type", "type_name", "parent_id", "actions", "trigger", "solar_term", "is_solar_term", "note")}
        yr = dict(base)
        yr.update({"order_id": f"QY-Y-R-{snap.get('region_code', '000')}-{snap['date'].replace('-', '')}-001",
                   "type": "Y-R", "type_name": ORDER_TYPES["Y-R"], "parent_id": yr_parent, "actions": [],
                   "response_h": None, "confirm": "自动"})
        yr.update(yr_extra)
        orders = orders + [yr]
    decision = {
        "alert": final_alert,
        "alert_components": {
            "qi_yang": drv_res["alert_d"], "gxi": gxi_res["alert_gxi"], "override": alert_override,
            "raw": raw_alert, "final": final_alert,
            "rule": "Alert = max(Alert_QiYang, Alert_GXI, Alert_override)，跨分量不叠加；滞后仅对 GXI 降级生效",
        },
        "raw_alert": raw_alert,
        "state_cn": STATE_CN[final_alert],
        "priority": PRIORITY[final_alert],
        "response_h": RESPONSE_H[final_alert],
        "exec_h": EXEC_H[final_alert],
        "receipt_h": RECEIPT_H[final_alert],
        "confirm": confirm,
        "confirm_upgraded": confirm != base_confirm,
        "hysteresis": hyst,
        "s0_degraded": s0,
        "reversibility": {"code": rev["code"], "cn": rev["cn"], "V": rev["V"], "delta": rev["delta"], "source": "songshu"},
        "data_caveats": proxy_caveats,
        "proxy_limited": bool(proxy_caveats),
        "actions": acts["actions"],
        "field_actions": acts["field_actions"],
        "demand_declarations": acts["demand_declarations"],
        "routine": acts["routine"],
        "suppressed_actions": acts["suppressed"],
        "orders": orders,
    }
    new_state = {
        "alert": final_alert,
        "pending_downgrade": pending,
        "compound_ids": drv_res.get("compound_ids_today", []),
        "gxi_hist": _hist + [gxi_res.get("gxi")],
    }
    return decision, new_state
