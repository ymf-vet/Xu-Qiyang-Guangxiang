#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""bench 连测汇总工具（B5，2026-12-19）：读 bench out/*/summary.tsv → 20 城汇总。

用法：
    python tools/bench_summary.py --dir /opt/qiyang-bench/b20/out                 # markdown 到 stdout
    python tools/bench_summary.py --dir /opt/qiyang-bench/b20/out --md out/x.md   # 写文件
    python tools/bench_summary.py --dir ... --csv out/bench_summary.csv           # 逐城 csv
    python tools/bench_summary.py --dir ... --json                                # JSON

口径：
  - 每轮一个目录 <run_id>/summary.tsv（表头行 + 城市行 + 末尾 ROUND 行）；
  - 逐城：轮次数 / OK 次数 / FAIL 次数 / 成功率 / 平均耗时 / 平均 GXI / 最近 Alert / 最近状态 / 失败原因 Top；
  - 全局：窗口起止（UTC 日期取自 run_id 前缀）、轮数、每轮 ok/fail 趋势、总失败次数；
  - 兼容缺文件/缺列/空目录：不抛异常，输出空表 + 提示。
"""
import argparse
import csv
import json
import os
import sys
from collections import Counter, defaultdict

ALERT_CN = {0: "正常", 1: "偏强", 2: "异常", 3: "极端"}


def _int(x):
    try:
        return int(x)
    except Exception:
        return None


def _float(x):
    try:
        return float(x)
    except Exception:
        return None


def load_rounds(out_dir):
    """→ (rounds, city_rows)。rounds: [{run_id, ok, fail, elapsed_s, partial}]；city_rows: [{run_id, city_id, name, status, exit, dur_s, alert, gxi, note}]"""
    rounds, rows = [], []
    if not os.path.isdir(out_dir):
        return rounds, rows
    for d in sorted(os.listdir(out_dir)):
        st = os.path.join(out_dir, d, "summary.tsv")
        if not os.path.isfile(st):
            continue
        rmeta = {"run_id": d, "ok": 0, "fail": 0, "elapsed_s": 0.0, "partial": False}
        has_round_line = False
        with open(st, "r", encoding="utf-8", errors="replace") as f:
            header = f.readline().rstrip("\n").split("\t")
            for line in f:
                p = line.rstrip("\n").split("\t")
                if p and p[0] == "ROUND":
                    has_round_line = True
                    for kv in p[1:]:
                        if "=" in kv:
                            k, v = kv.split("=", 1)
                            if k == "ok":
                                rmeta["ok"] = _int(v) or 0
                            elif k == "fail":
                                rmeta["fail"] = _int(v) or 0
                            elif k == "elapsed_s":
                                rmeta["elapsed_s"] = _float(v) or 0.0
                            elif k == "partial":
                                rmeta["partial"] = v in ("1", "true", "True")
                    continue
                if not p or p[0] == "city" or len(p) < 3:
                    continue
                if len(p) < 12:
                    p = p + [""] * (12 - len(p))
                rows.append({"run_id": d, "city_id": p[0], "name": p[1], "status": p[2], "exit": p[3],
                             "dur_s": _float(p[4]) or 0.0, "alert": _int(p[5]), "gxi": _float(p[6]), "note": p[11]})
        if not has_round_line:
            # 没有 ROUND 行（旧格式/中断）：按城市行补
            for r in rows:
                if r["run_id"] == d:
                    if r["status"] == "OK":
                        rmeta["ok"] += 1
                    else:
                        rmeta["fail"] += 1
        rounds.append(rmeta)
    return rounds, rows


def summarize(rounds, rows):
    cities = {}
    for r in rows:
        c = cities.setdefault(r["city_id"], {"city_id": r["city_id"], "name": r["name"],
                                             "rounds": 0, "ok": 0, "fail": 0, "dur_sum": 0.0,
                                             "gxi_sum": 0.0, "gxi_n": 0, "alert_last": None,
                                             "alert_cnt": Counter(), "status_last": None, "note_fail": Counter()})
        c["rounds"] += 1
        if r["status"] == "OK":
            c["ok"] += 1
            c["dur_sum"] += r["dur_s"]
            if r["gxi"] is not None:
                c["gxi_sum"] += r["gxi"]
                c["gxi_n"] += 1
            if r["alert"] is not None:
                c["alert_cnt"][r["alert"]] += 1
        else:
            c["fail"] += 1
            if r["note"]:
                c["note_fail"][r["note"]] += 1
        c["alert_last"] = r["alert"] if r["alert"] is not None else c["alert_last"]
        c["status_last"] = r["status"]
    out_cities = []
    for cid in sorted(cities):
        c = cities[cid]
        n_ok = c["ok"] or 0
        out_cities.append({
            "city_id": cid, "name": c["name"], "rounds": c["rounds"], "ok": c["ok"], "fail": c["fail"],
            "success_rate": round(c["ok"] / c["rounds"], 4) if c["rounds"] else 0.0,
            "avg_dur_s": round(c["dur_sum"] / n_ok, 2) if n_ok else None,
            "avg_gxi": round(c["gxi_sum"] / c["gxi_n"], 4) if c["gxi_n"] else None,
            "alert_last": c["alert_last"],
            "alert_dist": {str(k): v for k, v in sorted(c["alert_cnt"].items())},
            "status_last": c["status_last"],
            "fail_notes": dict(c["note_fail"]),
        })
    dates = sorted({r["run_id"][:8] for r in rounds if len(r["run_id"]) >= 8})
    total_ok = sum(r["ok"] for r in rounds)
    total_fail = sum(r["fail"] for r in rounds)
    return {
        "rounds": len(rounds), "window_first_run": rounds[0]["run_id"] if rounds else None,
        "window_last_run": rounds[-1]["run_id"] if rounds else None,
        "dates": dates, "total_ok": total_ok, "total_fail": total_fail,
        "cities": out_cities,
        "round_trend": [{"run_id": r["run_id"], "ok": r["ok"], "fail": r["fail"], "elapsed_s": r["elapsed_s"]} for r in rounds],
    }


def to_markdown(s):
    lines = []
    lines.append("# bench 连测汇总")
    lines.append("")
    if not s["rounds"]:
        lines.append("(没有可读的轮次)")
        return "\n".join(lines)
    lines.append("- 轮次：**%d**（%s → %s）· 日期：%s" % (s["rounds"], s["window_first_run"], s["window_last_run"], ", ".join(s["dates"])))
    lines.append("- 城市×轮次：OK **%d** · FAIL **%d**（成功率 %.2f%%）" % (
        s["total_ok"], s["total_fail"],
        100.0 * s["total_ok"] / max(1, s["total_ok"] + s["total_fail"])))
    lines.append("")
    lines.append("| 城市 | id | 轮次 | OK | FAIL | 成功率 | 平均耗时(s) | 平均GXI | 最近Alert | 最近状态 | 失败原因 |")
    lines.append("|---|---|---:|---:|---:|---:|---:|---:|---|---|---|")
    for c in s["cities"]:
        al = "—" if c["alert_last"] is None else ("%d %s" % (c["alert_last"], ALERT_CN.get(c["alert_last"], "")))
        avg = "—" if c["avg_dur_s"] is None else "%.1f" % c["avg_dur_s"]
        gx = "—" if c["avg_gxi"] is None else "%.3f" % c["avg_gxi"]
        fn = "; ".join("%s×%d" % (k, v) for k, v in c["fail_notes"].items()) or "—"
        lines.append("| %s | %s | %d | %d | %d | %.0f%% | %s | %s | %s | %s | %s |" % (
            c["name"], c["city_id"], c["rounds"], c["ok"], c["fail"], c["success_rate"] * 100, avg, gx, al, c["status_last"] or "—", fn))
    # 失败轮次
    bad = [r for r in s["round_trend"] if r["fail"]]
    lines.append("")
    lines.append("## 失败轮次（fail>0）")
    if not bad:
        lines.append("无：所有轮次均 0 失败。")
    else:
        for r in bad:
            lines.append("- %s：ok=%d fail=%d elapsed=%.1fs" % (r["run_id"], r["ok"], r["fail"], r["elapsed_s"]))
    lines.append("")
    lines.append("> 口径：逐轮读 `out/<run_id>/summary.tsv`；平均耗时/平均 GXI 只统计 OK 轮；Alert 分布见 JSON/CSV `--json` 输出。")
    return "\n".join(lines)


def main(argv=None):
    ap = argparse.ArgumentParser(description="bench 连测汇总（读 out/*/summary.tsv）")
    ap.add_argument("--dir", default="/opt/qiyang-bench/b20/out", help="bench out 目录（含 <run_id>/summary.tsv）")
    ap.add_argument("--md", default="", help="输出 markdown 文件（缺省打印到 stdout）")
    ap.add_argument("--csv", default="", help="输出逐城 csv 文件")
    ap.add_argument("--json", action="store_true", help="输出 JSON（打印到 stdout）")
    a = ap.parse_args(argv)
    rounds, rows = load_rounds(a.dir)
    s = summarize(rounds, rows)
    if a.csv:
        with open(a.csv, "w", encoding="utf-8", newline="") as f:
            w = csv.writer(f)
            w.writerow(["city_id", "name", "rounds", "ok", "fail", "success_rate", "avg_dur_s", "avg_gxi",
                        "alert_last", "alert_dist", "status_last", "fail_notes"])
            for c in s["cities"]:
                w.writerow([c["city_id"], c["name"], c["rounds"], c["ok"], c["fail"], c["success_rate"],
                            c["avg_dur_s"], c["avg_gxi"], c["alert_last"],
                            json.dumps(c["alert_dist"], ensure_ascii=False), c["status_last"],
                            json.dumps(c["fail_notes"], ensure_ascii=False)])
    if a.json:
        print(json.dumps(s, ensure_ascii=False, indent=2))
    else:
        md = to_markdown(s)
        if a.md:
            with open(a.md, "w", encoding="utf-8", newline="\n") as f:
                f.write(md + "\n")
            print("[bench_summary] 写入 %s（%d 轮，%d 城）" % (a.md, s["rounds"], len(s["cities"])))
        else:
            print(md)
    return 0


if __name__ == "__main__":
    sys.exit(main())
