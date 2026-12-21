"""宋术可逆性（V / ΔV / 损伤临界 → 全力抢救 / 局部止损 / 放弃改种）。

2026-12-21（A1 全量接入）：从 `engine/specialize/songshu.py` 抽出，供两处共用：
  - `engine/decide.py` 的 `decide()` 在 `build_actions()` 之前调用（宋术成为 decide 的输入，进 decision_hash）；
  - `engine/specialize/songshu.py` 的 `build_songshu()` 复用同一函数（派生视图与 decide 永远一致）。

口径（徐农分宋术 §6.2.2 / §6.4.2 / 附录D SS-C-001..005）：
  - V(t)：以 GXI 分段线性标定映射（锚点见 profiles/specialize.json songshu.gxi_to_v）；
  - ΔV：7 天窗口首尾 GXI 之差；
  - W 损伤微观：越界参数到临界值的归一化距离 ≥ 1 视为达临界；
  - STOP 放弃/改种：V < V_crit(0.20) 且 ΔV < 0（宋术 §2 定义 2.2 死亡判定条件）；
  - CONTAIN 局部止损：V < V_rescue(0.35) 或（W 达临界 且 Alert ≥ 3）；
  - 否则 RESCUE 全力抢救。

纯函数：不读时钟、不碰 IO；Rust `rust/src/songshu_rev.rs` 同式同序。
"""
from __future__ import annotations

from typing import Any

REV_CN = {"RESCUE": "全力抢救", "CONTAIN": "局部止损", "STOP": "放弃/改种"}


def _clamp01(v: float) -> float:
    return max(0.0, min(1.0, v))


def _round_half_away(v: float, nd: int) -> float:
    """四舍五入（half away from zero），与 Rust f64::round() 对齐；Python 内置 round 是银行家舍入。"""
    import math
    m = 10 ** nd
    return (math.floor(v * m + 0.5) if v >= 0 else -math.floor(-v * m + 0.5)) / m


def gxi_to_v(gxi_v: float, params: dict[str, Any] | None = None) -> float:
    """GXI → 生命力指数 V（分段线性；默认锚点 0.50→0.25, 0.70→0.50, 0.85→0.75, 1.00→1.00）。"""
    params = params or {}
    anchors = params.get("gxi_to_v") or [[0.50, 0.25], [0.70, 0.50], [0.85, 0.75], [1.00, 1.00]]
    anchors = sorted([(float(a[0]), float(a[1])) for a in anchors])
    if gxi_v <= anchors[0][0]:
        return anchors[0][1]
    if gxi_v >= anchors[-1][0]:
        return anchors[-1][1]
    for i in range(len(anchors) - 1):
        x0, y0 = anchors[i]
        x1, y1 = anchors[i + 1]
        if x0 <= gxi_v <= x1:
            return y0 + (y1 - y0) * (gxi_v - x0) / (x1 - x0) if x1 > x0 else y0
    return anchors[0][1]


def w_any_critical(gxi: dict[str, Any]) -> bool:
    """W 损伤微观：任一越界/偏离参数到临界值的归一化距离 ≥ 1（达临界）。"""
    for p in gxi.get("params", []) or []:
        if p.get("status") not in ("越界", "偏离"):
            continue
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
        if _clamp01(ratio) >= 1.0:
            return True
    return False


def evaluate_reversibility(
    gxi: dict[str, Any],
    alert: int,
    window: list[dict[str, Any]] | None = None,
    params: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """宋术可逆性判定（纯函数）。

    入参：
      gxi    — 评估结果的 gxi 段（gxi / params）
      alert  — 当前 Alert 等级（0–3）
      window — 7 天窗口 [{gxi, alert, ...}]（decide 内传入已走完的日窗口；build_songshu 传 result["window"]）
      params — profiles/specialize.json 的 songshu 段（v_rescue / v_crit / gxi_to_v）
    返回：{code, cn, V, delta, v_trend, w_any_crit, v_rescue, v_crit}
    """
    params = params or {}
    v_rescue = float(params.get("v_rescue", 0.35))
    v_crit = float(params.get("v_crit", 0.20))
    gxi_v = gxi.get("gxi")
    gxi_v = float(gxi_v) if isinstance(gxi_v, (int, float)) else 1.0
    V = gxi_to_v(gxi_v, params)
    vals = [float(w.get("gxi") or 0.0) for w in (window or []) if isinstance(w.get("gxi"), (int, float))]
    dv = _round_half_away(vals[-1] - vals[0], 3) if len(vals) >= 2 else 0.0
    w_crit = w_any_critical(gxi)
    if V < v_crit and dv < 0:
        code = "STOP"
    elif V < v_rescue or (w_crit and int(alert) >= 3):
        code = "CONTAIN"
    else:
        code = "RESCUE"
    return {
        "code": code, "cn": REV_CN[code],
        "V": _round_half_away(V, 4), "delta": dv,
        "v_trend": "下降" if dv < -0.02 else ("上升" if dv > 0.02 else "持平"),
        "w_any_crit": w_crit, "v_rescue": v_rescue, "v_crit": v_crit,
    }
