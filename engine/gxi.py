"""③ 光相校准：参数健康分 h_i → 四维通道分 S_k → 物候加权 GXI → 分档与越界覆盖。

公式出处：《徐农分光相》§D.3.1（健康分）、§D.3.2（GXI / D_dev / PWI / 主导通道 / 物候模式）、
§D.3.3（预警等级与滞回）、§E.4.3（小麦参数表）、§E.5（阶段权重）。
"""

from __future__ import annotations

import math
from typing import Any

from .profiles import CHANNELS, normalized_weights, raw_weight_total, resolve_param

LN2 = math.log(2.0)


def param_health(
    v: float, lo: float | None, hi: float | None, crit_lo: float | None, crit_hi: float | None, h_c: float = 0.5
) -> dict[str, Any]:
    """D.3.1：范围外按边界起算的高斯衰减；临界值处 h = h_c。"""
    if lo is not None and v < lo:
        delta = lo - v
        side = "low"
        if hi is not None:
            width = hi - lo
        else:
            width = abs(lo) if lo != 0 else 1.0
        d_side = (lo - crit_lo) if crit_lo is not None else width
        if d_side <= 0:
            d_side = width
    elif hi is not None and v > hi:
        delta = v - hi
        side = "high"
        if lo is not None:
            width = hi - lo
        else:
            width = abs(hi) if hi != 0 else 1.0
        d_side = (crit_hi - hi) if crit_hi is not None else width
        if d_side <= 0:
            d_side = width
    else:
        return {"delta": 0.0, "side": "in", "d_side": None, "sigma": None, "h": 1.0, "d": 0.0}

    sigma = d_side / math.sqrt(2.0 * math.log(1.0 / h_c))
    h = math.exp(-(delta * delta) / (2.0 * sigma * sigma))
    d = delta / d_side
    return {"delta": delta, "side": side, "d_side": d_side, "sigma": sigma, "h": h, "d": d}


def alert_from_gxi(g: float, bands: dict[str, float]) -> int:
    """D.3.3：GXI ≥0.85→0；0.70–0.85→1；0.50–0.70→2；<0.50→3。"""
    if g >= bands["gxi_0"]:
        return 0
    if g >= bands["gxi_1"]:
        return 1
    if g >= bands["gxi_2"]:
        return 2
    return 3


def alert_from_ddev(d: float, dbands: list[float]) -> int:
    """D.3.3：D_dev <0.30→0；0.30–0.60→1；0.60–1.00→2；≥1.00→3。"""
    if d < dbands[0]:
        return 0
    if d < dbands[1]:
        return 1
    if d < dbands[2]:
        return 2
    return 3


def evaluate_gxi(snap: dict[str, Any], prof: dict[str, Any]) -> dict[str, Any]:
    stage_code = snap["stage_code"]
    stage = next(s for s in prof["stages"] if s["code"] == stage_code)
    gcfg = prof["gxi"]
    h_c = gcfg["h_c"]
    lam = prof["lambda_phenology"]
    sw = prof["stage_weights"][stage["gx_stage"]]
    pcfg = gcfg.get("proxy", {})
    proxy_d_cap = pcfg.get("d_cap", 1.0)

    explain: list[dict[str, Any]] = []
    excluded: list[dict[str, str]] = []
    unobserved: list[dict[str, str]] = []
    observed: list[dict[str, Any]] = []
    nw = normalized_weights(prof)

    for p in prof["params"]:
        eff, excl_reason = resolve_param(p, stage_code)
        row: dict[str, Any] = {
            "id": p["id"], "channel": p["channel"], "name": p["name"], "unit": p["unit"],
            "weight_raw": p["weight"], "weight": nw[p["id"]],
            "lo": eff["lo"], "hi": eff["hi"], "crit_lo": eff["crit_lo"], "crit_hi": eff["crit_hi"],
            "obs": p.get("obs"), "obs_note": p.get("obs_note", ""),
            "data_source": p.get("data_source", "open-meteo"), "proxy": bool(p.get("proxy", False)),
            "provenance": p.get("provenance", ""),
            "override_stage": eff.get("_override"),
            "value": None, "h": None, "d": None, "delta": None, "side": None, "status": "",
        }
        if excl_reason:
            row["status"] = "不适用"
            row["status_note"] = excl_reason
            excluded.append({"id": p["id"], "name": p["name"], "reason": excl_reason})
            explain.append(row)
            continue
        if not p.get("obs"):
            row["status"] = "未观测"
            row["status_note"] = p.get("obs_note", "无观测来源，未参与加权")
            unobserved.append({"id": p["id"], "name": p["name"], "weight": nw[p["id"]], "reason": p.get("obs_note", "")})
            explain.append(row)
            continue
        v = snap.get(p["obs"])
        if v is None:
            row["status"] = "缺测"
            row["status_note"] = "评估快照中该观测为空"
            explain.append(row)
            continue
        health = param_health(float(v), eff["lo"], eff["hi"], eff["crit_lo"], eff["crit_hi"], h_c)
        row.update({"value": float(v), **health})
        # 代理数据（如 ERA5 表层含水）：越界偏差封顶 d_cap，原始值留 d_raw；
        # 只影响 D_dev / 越界覆盖的 d，不影响 h 与 GXI（GXI 仍由健康分决定）
        if row["proxy"] and row["d"] > proxy_d_cap:
            row["d_raw"] = row["d"]
            row["d"] = proxy_d_cap
            row["proxy_capped"] = True
        wlo, whi = p.get("warn_lo"), p.get("warn_hi")
        beyond_warn = (wlo is not None and float(v) < float(wlo)) or (whi is not None and float(v) > float(whi))
        if health["delta"] == 0:
            row["status"] = "正常"
        elif beyond_warn:
            row["status"] = "越警戒"
        elif health["d"] > 1:
            row["status"] = "越界"
        else:
            row["status"] = "偏离"
        observed.append(row)
        explain.append(row)

    # ---- 权重：在“本阶段适用”的参数上归一（未观测参数计入通道分母，但不进入 GXI 分子） ----
    active_w = sum(r["weight"] for r in explain if r["status"] != "不适用")
    w_act = {k: sum(r["weight"] for r in explain if r["channel"] == k and r["status"] != "不适用") for k in CHANNELS}
    w_k_share = {k: (w_act[k] / active_w if active_w > 0 else 0.0) for k in CHANNELS}

    # 物候混合：α_k = (1−λ)·W'_k + λ·α_k^(s)
    alpha = {k: (1.0 - lam) * w_k_share[k] + lam * sw[k] for k in CHANNELS}
    a_sum = sum(alpha.values())
    alpha = {k: v / a_sum for k, v in alpha.items()}

    # 通道分 S_k 与覆盖度
    channels: dict[str, dict[str, Any]] = {}
    for k in CHANNELS:
        obs_k = [r for r in observed if r["channel"] == k]
        cov_w = sum(r["weight"] for r in obs_k)
        if w_act[k] <= 0 or cov_w <= 0:
            channels[k] = {"S": None, "alpha": alpha[k], "W_stage": w_k_share[k], "alpha_stage": sw[k], "coverage": 0.0, "n_obs": len(obs_k), "n_active": sum(1 for r in explain if r["channel"] == k and r["status"] != "不适用")}
            continue
        s = sum(r["weight"] * r["h"] for r in obs_k) / cov_w  # 通道健康分（仅在可观测参数上平均）
        channels[k] = {
            "S": s,
            "alpha": alpha[k],
            "W_stage": w_k_share[k],
            "alpha_stage": sw[k],
            "coverage": cov_w / w_act[k],
            "n_obs": len(obs_k),
            "n_active": sum(1 for r in explain if r["channel"] == k and r["status"] != "不适用"),
        }

    # 有效权重 w_eff,i = α_k · w̃_i / W_k^act ；在可观测参数上归一 → GXI
    num = 0.0
    den = 0.0
    for r in observed:
        k = r["channel"]
        weff = alpha[k] * r["weight"] / w_act[k]
        r["w_eff"] = weff
        num += weff * r["h"]
        den += weff
    for r in explain:
        if "w_eff" not in r:
            r["w_eff"] = 0.0
    gxi = num / den if den > 0 else 0.0
    coverage = den  # α 权重口径下的观测覆盖率（Σα=1 时即占比）

    # D_dev（加权偏离度，在可观测参数上归一）
    obs_w_sum = sum(r["weight"] for r in observed)
    ddev = math.sqrt(sum(r["weight"] * (r["d"] ** 2) for r in observed) / obs_w_sum) if obs_w_sum > 0 else 0.0

    # PWI（通道分加权几何平均）
    avail = [k for k in CHANNELS if channels[k]["S"] is not None]
    a_avail = sum(alpha[k] for k in avail)
    if avail and all(channels[k]["S"] > 0 for k in avail):
        pwi = math.exp(sum((alpha[k] / a_avail) * math.log(channels[k]["S"]) for k in avail))
    else:
        pwi = 0.0

    # 主导通道：拉低 GXI 最多者 k* = argmax α_k·coverage_k·(1−S_k)（全观测时退化为原文 α_k(1−S_k)）
    losses = {k: alpha[k] * channels[k]["coverage"] * (1.0 - channels[k]["S"]) for k in avail}
    k_star = max(avail, key=lambda k: losses[k]) if avail and max(losses.values()) > 1e-9 else None

    bands = gcfg["bands"]
    a_band = alert_from_gxi(gxi, bands)
    a_ddev = alert_from_ddev(ddev, gcfg["ddev_bands"])
    over_params = [r for r in observed if r["d"] is not None and r["d"] > 1.0]
    has_warn = any(r.get("status") == "越警戒" for r in observed)
    a_override = 3 if has_warn else (2 if over_params else 0)  # 越警戒→3（G 节警戒值列，2026-12-17）；越临界→2
    alert_gxi = max(a_band, a_ddev, a_override)

    return {
        "gxi": gxi,
        "coverage": coverage,
        "raw_weight_total": raw_weight_total(prof),
        "ddev": ddev,
        "pwi": pwi,
        "k_star": k_star,
        "channels": channels,
        "alpha_sum_check": a_sum,
        "lambda": lam,
        "stage_code": stage_code,
        "stage_name": stage["name"],
        "gx_stage": stage["gx_stage"],
        "gx_stage_name": stage["gx_stage_name"],
        "alert_gxi_band": a_band,
        "alert_ddev": a_ddev,
        "alert_override": a_override,
        "alert_gxi": alert_gxi,
        "override_params": [r["id"] for r in over_params],
        "proxy_params": [r["id"] for r in observed if r.get("proxy")],
        "proxy_capped": [r["id"] for r in observed if r.get("proxy_capped")],
        "proxy_d_cap": proxy_d_cap,
        "params": explain,
        "excluded": excluded,
        "unobserved": unobserved,
        "n_observed": len(observed),
        "n_active": sum(1 for r in explain if r["status"] != "不适用"),
    }
