"""作物包（plant profile）加载与校验。

作物包 = 一份 JSON：站点、播种规则、物候阶段（GDD 门槛）、GXI 参数表、四象驱动系数、
灾害阈值、动作库与映射。所有数值都带 provenance 字段，便于"可解释、可复算"。
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

CHANNELS = ("L", "C", "M", "T")


class ProfileError(ValueError):
    pass


def _deep_merge(base: dict[str, Any], override: dict[str, Any]) -> dict[str, Any]:
    """深合并：dict 递归、其余（list / 标量 / null）整体覆盖。

    作物包继承用。list（stages / params / action 映射等）必须整体替换而非拼接，
    否则子层无法删除父层条目；dict 递归让子层只覆盖关心的键（如 site.lat）。
    """
    merged = dict(base)
    for k, v in override.items():
        if k in ("_extends", "_path", "extends"):
            continue  # 继承元数据不进入有效作物包
        if k in merged and isinstance(merged[k], dict) and isinstance(v, dict):
            merged[k] = _deep_merge(merged[k], v)
        else:
            merged[k] = v
    return merged


def load_profile(
    path: str | Path,
    _seen: set[str] | None = None,
    *,
    _validate: bool = True,
) -> dict[str, Any]:
    """加载作物包，支持继承链（继承优先级：地块 ≻ 品种 ≻ 物种 ≻ 全局）。

    包内可选 ``_extends``：字符串或列表，按“从全局到具体”顺序声明父包路径
    （相对当前文件所在目录）。加载器依次深合并各父包，再合并自身。
    为避免绝对路径 / 继承元数据进入哈希，``_path`` 与 ``_extends`` 只在最终
    注入一次；``profile_hash`` 会排除 ``_path``。循环继承会抛 ProfileError。
    """
    p = Path(path)
    rp = str(p.resolve())
    seen = set() if _seen is None else _seen
    if rp in seen:
        raise ProfileError(f"作物包继承成环: {p}")
    seen.add(rp)
    try:
        with p.open("r", encoding="utf-8") as f:
            raw = json.load(f)
        ext = raw.get("_extends")
        parents = [ext] if isinstance(ext, str) else list(ext or [])
        prof: dict[str, Any] = {}
        for par in parents:
            pp = p.parent / par
            # 父层（base / 物种）是片段，单独不满足完整包校验，跳过校验；
            # 只有最终组装出的完整包才校验。
            prof = _deep_merge(prof, load_profile(pp, seen, _validate=False))
        prof = _deep_merge(prof, raw)
    finally:
        seen.discard(rp)
    if _validate:
        validate_profile(prof)
        prof["_path"] = str(p)
    return prof


def validate_profile(prof: dict[str, Any]) -> None:
    for key in ("pack_id", "crop", "site", "stages", "params", "drivers", "gxi", "action_library"):
        if key not in prof:
            raise ProfileError(f"作物包缺字段: {key}")

    # 原权重（光相 E.4.3 原表权重，合计不为 1）必须为正，归一化在引擎内完成
    raw_total = sum(p["weight"] for p in prof["params"])
    if raw_total <= 0:
        raise ProfileError("GXI 参数权重之和必须为正")
    for p in prof["params"]:
        if p["weight"] <= 0:
            raise ProfileError(f"参数 {p['id']} 权重必须为正")

    # 阶段权重每行之和为 1
    for sid, row in prof["stage_weights"].items():
        s = row["L"] + row["C"] + row["M"] + row["T"]
        if abs(s - 1.0) > 1e-6:
            raise ProfileError(f"阶段权重 {sid} 之和应为 1，实际 {s}")

    # 阶段 GDD 门槛递增
    gdds = [st["gdd_from"] for st in prof["stages"]]
    if gdds != sorted(gdds):
        raise ProfileError("物候阶段 gdd_from 必须递增")

    # 参数必须带出处（可解释）
    for p in prof["params"]:
        if "provenance" not in p:
            raise ProfileError(f"参数 {p['id']} 缺 provenance（不可解释）")


def stage_for_gdd(prof: dict[str, Any], gdd: float) -> dict[str, Any]:
    """按积温落阶段（GDD 最高的不超过当前值的阶段）。"""
    cur = prof["stages"][0]
    for st in prof["stages"]:
        if gdd >= st["gdd_from"]:
            cur = st
    return cur


def raw_weight_total(prof: dict[str, Any]) -> float:
    return sum(p["weight"] for p in prof["params"])


def normalized_weights(prof: dict[str, Any]) -> dict[str, float]:
    """w̃_i = w_i / Σ w_j（光相 E.4.1 第 2 条：载入时统一归一化）。"""
    total = raw_weight_total(prof)
    return {p["id"]: p["weight"] / total for p in prof["params"]}


def channel_weights(prof: dict[str, Any]) -> dict[str, float]:
    """W_k = Σ_{i∈k} w̃_i（归一化后四维权重）。"""
    nw = normalized_weights(prof)
    w = {k: 0.0 for k in CHANNELS}
    for p in prof["params"]:
        w[p["channel"]] += nw[p["id"]]
    return w


def resolve_param(p: dict[str, Any], stage_code: str) -> tuple[dict[str, Any], str | None]:
    """按物候阶段解析参数的有效范围。

    返回 (有效参数, 排除原因)。排除原因非空表示该参数在本阶段不适用（不参与 GXI）。
    """
    if stage_code in p.get("excluded_stages", []):
        return p, p.get("exclude_note") or "该物候阶段不适用"
    eff = dict(p)
    ov = p.get("stage_overrides", {}).get(stage_code)
    if ov:
        for k in ("lo", "hi", "crit_lo", "crit_hi"):
            if k in ov:
                eff[k] = ov[k]
        eff["_override"] = stage_code
    return eff, None
