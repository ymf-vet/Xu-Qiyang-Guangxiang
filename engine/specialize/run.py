"""特化模块统一入口：build_specialize(result, profile) → dict（挂 result["specialize"]）。

高内聚低耦合约定：
- 每个特化模块是独立纯函数：`build_x(result, params) -> dict`，只读 result + 自己的 params；
- 统一由一个入口汇总，失败互不影响（一个模块抛错只缺该项，带 error 字段，不阻断主链）；
- 输出不进入任何哈希（snapshot/decision/audit），可随时删掉不影响主链可复现性。
"""
from __future__ import annotations

from typing import Any

from .huashu import build_huashu
from .yaoliao import build_yaoliao
from .songshu import build_songshu
from .yangzhai import build_yangzhai

MODULES = ("huashu", "yaoliao", "songshu", "yangzhai")


def _load_params() -> dict[str, Any]:
    """特化参数读独立文件 profiles/specialize.json（不进 profile_hash，避免改 golden 四哈希）。"""
    try:
        from pathlib import Path
        import json
        here = Path(__file__).resolve().parents[2] / "profiles" / "specialize.json"
        if here.exists():
            return json.loads(here.read_text(encoding="utf-8")) or {}
    except Exception:
        pass
    return {}


def build_specialize(result: dict[str, Any], profile: dict[str, Any] | None = None) -> dict[str, Any]:
    params_all = _load_params()
    out: dict[str, Any] = {"modules": list(MODULES)}
    for name, fn in (("huashu", build_huashu), ("yaoliao", build_yaoliao), ("songshu", build_songshu), ("yangzhai", build_yangzhai)):
        try:
            out[name] = fn(result, params_all.get(name, {}) or {})
        except Exception as e:  # 单模块失败不阻断主链
            out[name] = {"module": name, "error": f"{type(e).__name__}: {e}"}
    return out
