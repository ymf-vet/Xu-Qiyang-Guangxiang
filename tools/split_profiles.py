"""一次性工具：把单文件作物包拆成 base.json + 物种层 + 地块层的继承结构。

- base.json    ：跨作物通用的算法常数（gxi 分档/滞回/rho、stage_weights、lambda、
                  drivers 的算法参数 quantile_alert/compound_persistence/compound_bonus/alert_cap）
- wheat.json   ：小麦物种层（crop/stages/params/drivers 系数/thresholds/compound/动作映射等）
- wheat_zhengzhou.json：地块层（pack_id/status/variety/site/sowing_md + _extends）

深合并（dict 递归、list 整体覆盖、元数据剔除）后必须与原始单文件逐字段完全一致，
确保跨语言 golden 四哈希不变。运行后自动做等价性断言。
"""
from __future__ import annotations

import json
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PDIR = ROOT / "profiles"
ORIG = PDIR / "wheat_zhengzhou.json"


def deep_merge(base: dict, override: dict) -> dict:
    merged = dict(base)
    for k, v in override.items():
        if k in ("_extends", "_path", "extends"):
            continue
        if k in merged and isinstance(merged[k], dict) and isinstance(v, dict):
            merged[k] = deep_merge(merged[k], v)
        else:
            merged[k] = v
    return merged


def canon(obj: dict) -> str:
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def main() -> None:
    # 始终从原始备份读取（ORIG 首次运行后已被改成地块层）
    bak = PDIR / "wheat_zhengzhou.orig.json"
    if not bak.exists():
        shutil.copyfile(ORIG, bak)
    prof = json.loads(bak.read_text(encoding="utf-8"))
    orig_canon = canon(prof)

    # ---- base.json：全局算法层 ----
    base = {
        "version": prof["version"],
        "lambda_phenology": prof["lambda_phenology"],
        "stage_weights": prof["stage_weights"],
        "gxi": prof["gxi"],
        "action_library": prof["action_library"],   # 通用动作库，跨作物共享
        "routine_monitor": prof["routine_monitor"],  # 常规监测，跨作物共享
        "drivers": {
            "quantile_alert": prof["drivers"]["quantile_alert"],
            "compound_persistence": prof["drivers"]["compound_persistence"],
            "compound_bonus": prof["drivers"]["compound_bonus"],
            "alert_cap": prof["drivers"]["alert_cap"],
        },
    }

    # ---- wheat.json：物种层（除地块字段外全部）----
    plot_keys = {"pack_id", "status", "variety", "site", "sowing_md"}
    wheat = {
        k: v
        for k, v in prof.items()
        if k not in plot_keys and k not in base and k != "_path"
    }
    # drivers 在 base 里只放了算法参数，物种层需放系数四象（其余算法参数由 base 提供）
    wheat["drivers"] = {
        k: v
        for k, v in prof["drivers"].items()
        if k not in base["drivers"]
    }
    wheat["_extends"] = ["base.json"]

    # ---- wheat_zhengzhou.json：地块层 ----
    plot = {k: prof[k] for k in ["pack_id", "status", "variety", "site", "sowing_md"]}
    plot["_extends"] = ["base.json", "wheat.json"]

    (PDIR / "base.json").write_text(json.dumps(base, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    (PDIR / "wheat.json").write_text(json.dumps(wheat, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    ORIG.write_text(json.dumps(plot, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    # ---- 校验：深合并后与原件完全一致 ----
    b = json.loads((PDIR / "base.json").read_text(encoding="utf-8"))
    w = json.loads((PDIR / "wheat.json").read_text(encoding="utf-8"))
    z = json.loads(ORIG.read_text(encoding="utf-8"))
    merged = deep_merge(deep_merge(b, w), z)
    assert canon(merged) == orig_canon, "继承合并结果与原始包不一致！"
    print("OK: base + wheat + zhengzhou 深合并与原始包逐字段一致（含数值类型与 list 顺序）")
    print("    base keys:", list(b))
    print("    wheat keys:", list(w))
    print("    plot keys:", list(z))
    print("    canon sha256 一致性由 golden 测试复核")


if __name__ == "__main__":
    main()
