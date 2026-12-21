"""命令行入口：拉数（或读缓存）→ 跑四步链路 → 输出 JSON + 单页看板。

用法：
    python -m engine.run                      # 今天（默认 13:00 评估时刻）
    python -m engine.run --date 2026-06-03    # 指定评估日（历史真实数据走归档接口）
    python -m engine.run --offline            # 只用本地缓存（不联网）
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import sys
from pathlib import Path

from .fetch import FetchError, ensure_data
from .pipeline import run_window
from .profiles import load_profile

BASE = Path(__file__).resolve().parent.parent


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="徐农分气阳 × 光相 · 植物版最小闭环引擎（v0）")
    ap.add_argument("--profile", default="profiles/wheat_zhengzhou.json", help="作物包路径")
    ap.add_argument("--date", default="today", help="评估日 YYYY-MM-DD 或 today")
    ap.add_argument("--hour", type=int, default=13, help="评估时刻（小时，默认 13：白天代表时刻）")
    ap.add_argument("--days", type=int, default=7, help="回看窗口天数（默认 7，用于滞回/复合持续）")
    ap.add_argument("--out", default="out", help="输出目录")
    ap.add_argument("--offline", action="store_true", help="离线：只用本地缓存")
    ap.add_argument("--force", action="store_true", help="强制重新拉取")
    ap.add_argument("--realtime", action="store_true", help="实时观测：用 Open-Meteo current（15 分钟）覆盖评估时刻小时槽，评估日/时刻随观测时刻")
    ap.add_argument("--no-dashboard", action="store_true", help="不生成看板 HTML")
    args = ap.parse_args(argv)

    prof_path = Path(args.profile)
    if not prof_path.is_absolute():
        prof_path = BASE / prof_path
    profile = load_profile(prof_path)

    today = dt.date.today()
    assess = today if args.date in ("today", "") else dt.date.fromisoformat(args.date)
    hour = args.hour

    if args.realtime and not args.offline:
        # 实时模式：先拉 current 定评估日/时刻（站点当地时区），再按该日期拉日值/小时值/气候窗口
        # —— 跨时区城市（西雅图/惠灵顿等）的"今天"是当地日期，不能用 UTC/本机日期。
        from .fetch import fetch_current, _raw_dir
        from .realtime import obs_slot
        cur = fetch_current(profile["site"], _raw_dir(profile), False, args.force, [])
        slot = obs_slot(cur) if cur else None
        if slot is None:
            print("[实时模式] 缺少 current 观测块（Open-Meteo 未返回 current），改用评估日/时刻", file=sys.stderr)
        else:
            assess = dt.date.fromisoformat(slot[0])
            hour = slot[1]

    try:
        data = ensure_data(profile, assess, window_days=args.days, force=args.force, offline=args.offline, realtime=args.realtime)
    except FetchError as e:
        print(f"[数据拉取失败] {e}", file=sys.stderr)
        return 2

    if args.realtime and args.offline:
        # 离线实时复算：评估日/时刻取缓存 current 的观测时刻
        from .realtime import obs_slot
        cur = data.get("current")
        slot = obs_slot(cur) if cur else None
        if slot is not None:
            assess = dt.date.fromisoformat(slot[0])
            hour = slot[1]

    result = run_window(profile, data, assess, hour=hour, window_days=args.days, realtime=(True if args.realtime else None))

    out_dir = Path(args.out)
    if not out_dir.is_absolute():
        out_dir = BASE / out_dir
    out_dir.mkdir(parents=True, exist_ok=True)
    stem = f"{profile['site']['id']}_{assess.isoformat()}"
    # 情景回放（2026-12-17）：每个评估日另存一份 runs/<评估日>/（index.html + result.json），供 /runs/<date>/ 回放
    runs_dir = out_dir / "runs" / assess.strftime("%Y-%m-%d")
    try:
        runs_dir.mkdir(parents=True, exist_ok=True)
    except Exception:
        runs_dir = None
    text = json.dumps(result, ensure_ascii=False, indent=2)
    (out_dir / f"result_{stem}.json").write_text(text, encoding="utf-8")
    (out_dir / "result.json").write_text(text, encoding="utf-8")
    if runs_dir is not None:
        (runs_dir / "result.json").write_text(text, encoding="utf-8")

    if not args.no_dashboard:
        from .dashboard import render_dashboard

        html = render_dashboard(result)
        (out_dir / f"dashboard_{stem}.html").write_text(html, encoding="utf-8")
        (out_dir / "dashboard.html").write_text(html, encoding="utf-8")
        if runs_dir is not None:
            (runs_dir / "index.html").write_text(html, encoding="utf-8")

    d = result["decision"]
    g = result["gxi"]
    dr = result["drivers"]
    s = result["snapshot"]
    print(f"== {profile['crop_name']} @ {s['site_name']} | 评估日 {s['date']} {s['hour']:02d}:00 | {s['stage_name']}（GDD {s['gdd_cum']:.0f} ℃·d）")
    print(f"   四象驱动: 风 {dr['xiang']['wind']['value']:.2f} / 雨 {dr['xiang']['rain']['value']:.2f} / 雷 {dr['xiang']['thunder']['value']:.2f} / 电 {dr['xiang']['electric']['value']:.2f}  → 主导 {dr['dominant_cn']}")
    print(f"   光相 GXI: {g['gxi']:.3f}（主导通道 {g['k_star']}，覆盖 {g['coverage']*100:.0f}%） Alert_GXI={g['alert_gxi']} Alert_D={dr['alert_d']}")
    resp = f"{d['response_h']}h" if d["response_h"] is not None else "周期性"
    print(f"   >>> Alert = {d['alert']}（{d['state_cn']}） 优先级 {d['priority']} 响应时限 {resp} 确认方式 {d['confirm']}")
    if d["actions"]:
        for a in d["actions"]:
            print(f"   - [{a['priority']}] {a['code']} {a['name']}（{a['kind']}）← {a['reasons'][0]}")
    for r in d["routine"]:
        print(f"   · {r['name']}")
    for s in d.get("suppressed_actions", []):
        tail = f"→ 替代 {s['substitute']}" if s["substitute"] else "→ 已过滤"
        print(f"   × [场景过滤] {s['code']} {s['name']}（{s['scene']}）{tail}")
    for c in d.get("data_caveats", []):
        cap = f"原始 {c['d_raw']:.2f} → 封顶 {c['d_used']:.1f}" if c["proxy_capped"] else f"d={c['d_used']:.2f}"
        print(f"   ! [代理数据] {c['name']} {c['status']}（{c['data_source']}，{cap}）→ 确认前现场实测复核")
    print("   单据: " + " / ".join(f"{o['order_id']}({o['type_name']})" for o in d["orders"]))
    au = result.get("audit")
    if au:
        print(f"   审计: {au['event_count']} 事件 · 链头 {au['head_hash'][:12]}… · 决策哈希 {au['decision_hash'][:12]}… · 时钟 {au['clock']['quality']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
