"""把 Python 引擎的缓存数据打包成 Rust 运行时输入 bundle（daily/hourly/clim_raw/fetched_at/sources）。"""
from __future__ import annotations

import datetime as dt
import json
import sys
from pathlib import Path

BASE = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(BASE))

from engine.fetch import ensure_data
from engine.profiles import load_profile


def main(dates: list[str]) -> None:
    prof = load_profile(BASE / "profiles" / "wheat_zhengzhou.json")
    out_dir = BASE / "rust" / "data"
    out_dir.mkdir(parents=True, exist_ok=True)
    for ds in dates:
        d = dt.date.fromisoformat(ds)
        data = ensure_data(prof, d, window_days=7, offline=True)
        p = out_dir / f"bundle_{ds}.json"
        p.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
        print(ds, f"{p.stat().st_size/1024:.0f} KB")


if __name__ == "__main__":
    main(sys.argv[1:] or ["2026-12-16", "2026-05-17", "2026-06-03"])
