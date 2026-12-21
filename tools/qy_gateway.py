#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""qy-gateway · 执行闭环网关骨架（P0 干跑版，2026-12-20）

对应 06_执行闭环网关方案.md §5 P0：
- 轮询引擎 HTTP API（GET /api/action-states?run_id=N），找已 CONFIRMED 且在白名单内的动作；
- 通过既有状态机推进 SCHEDULED → RUNNING → EXECUTED → VERIFYING → CLOSED，
  用 POST /api/exec 写 ACTUATOR_ON / CMD_ACK / ACTUATOR_OFF / RECEIPT 执行链事件；
- **P0 默认 record-only（干跑）**：ACTUATOR_* 由引擎时钟门控拒绝并转写 RECEIPT（gate.decision=BLOCKED），
  网关只落日志、不碰任何硬件；日志写 JSONL。
- 幂等：每个步骤带稳定 idem_key（gw:run:code:step），重复轮询/重试不会重复写链。
- 不做：不直接访问设备、不保存业务状态（SQLite 事件链是唯一事实源，重启后从 API 重建）。

用法：
    python tools/qy_gateway.py --api http://127.0.0.1:8088 --run-id 1 --once
    python tools/qy_gateway.py --api http://127.0.0.1:8088 --poll 5 --log gateway.jsonl
    # 真机档（P1 才用；P0 不要加）：--mode auto --whitelist GX-ACT-T06,GX-ACT-T08
"""
import argparse
import base64
import json
import os
import sys
import time
import urllib.error
import urllib.request

# 首期试点白名单（06 §4）：排水泵 T06 + 喷灌阀 T08。input_declaration 永远不进白名单。
DEFAULT_WHITELIST = ["GX-ACT-T06", "GX-ACT-T08"]


def _auth_header(auth):
    """Basic 认证头（serve.py --auth user:pass 开启时用）；auth 为空返回空 dict。"""
    if not auth:
        return {}
    return {"Authorization": "Basic " + base64.b64encode(auth.encode("utf-8")).decode("ascii")}


def _post(api, path, body, timeout=20, auth=""):
    data = json.dumps(body, ensure_ascii=False).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    headers.update(_auth_header(auth))
    req = urllib.request.Request(api.rstrip("/") + path, data=data,
                                 headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return 200 <= r.status < 300, json.loads(r.read().decode("utf-8") or "{}")
    except urllib.error.HTTPError as e:
        try:
            return False, json.loads(e.read().decode("utf-8") or "{}")
        except Exception:
            return False, {"ok": False, "error": "HTTP %s" % e.code}
    except Exception as e:
        return False, {"ok": False, "error": str(e)}


def _get(api, path, timeout=20, auth=""):
    req = urllib.request.Request(api.rstrip("/") + path, headers=_auth_header(auth), method="GET")
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8") or "{}")


def eligible_actions(states, whitelist):
    """白名单过滤：kind=field 且在 whitelist 内，状态 CONFIRMED。input_declaration 永不进入。"""
    out = []
    wl = set(whitelist or [])
    for a in states:
        if a.get("state") != "CONFIRMED":
            continue
        code = a.get("code") or ""
        if code not in wl:
            continue
        if a.get("kind") == "input_declaration":
            continue
        out.append(a)
    return out


def drive_one(api, run_id, act, mode, log, auth=""):
    """把一条 CONFIRMED 动作按干跑链路推进到底。每步幂等键固定，失败立即停并记日志。"""
    code = act.get("code")
    key = act.get("key") or code
    steps = []

    def logev(step, ok, detail=""):
        ev = {"t": time.strftime("%Y-%m-%dT%H:%M:%S"), "run_id": run_id, "action": key,
              "code": code, "mode": mode, "step": step, "ok": bool(ok), "detail": detail}
        steps.append(ev)
        if log:
            with open(log, "a", encoding="utf-8") as f:
                f.write(json.dumps(ev, ensure_ascii=False) + "\n")

    def advance(state, step):
        ok, res = _post(api, "/api/action", {"run_id": run_id, "action": state, "action_code": code,
                                             "idem_key": "gw:%s:%s:%s" % (run_id, code, step),
                                             "note": "qy-gateway P0 dry-run (%s)" % mode}, auth=auth)
        logev(step, ok, "→ " + state if ok else str(res.get("stderr") or res.get("error") or res)[:300])
        return ok, res

    def exec_ev(etype, step, cmd):
        ok, res = _post(api, "/api/exec", {"run_id": run_id, "type": etype, "cmd": cmd,
                                           "order_id": act.get("order_id") or "",
                                           "idem_key": "gw:%s:%s:%s" % (run_id, code, step),
                                           "mode": mode}, auth=auth)
        logev(step, ok, "%s: %s" % (etype, (res.get("stdout") or res.get("stderr") or res.get("error") or "").strip()[:220]))
        return ok, res

    ok, _ = advance("SCHEDULED", "sched")
    if not ok:
        return False, steps
    ok, _ = advance("RUNNING", "run")
    if not ok:
        return False, steps
    # 干跑：record-only 模式下 ACTUATOR_ON 被时钟门控拒（转 RECEIPT + gate BLOCKED），不驱动任何硬件
    ok, _ = exec_ev("ACTUATOR_ON", "actuator_on", "DRYRUN relay=on action=%s" % code)
    if not ok:
        return False, steps
    ok, _ = exec_ev("CMD_ACK", "cmd_ack", "DRYRUN ack action=%s" % code)
    if not ok:
        return False, steps
    ok, _ = advance("EXECUTED", "executed")
    if not ok:
        return False, steps
    ok, _ = exec_ev("ACTUATOR_OFF", "actuator_off", "DRYRUN relay=off action=%s" % code)
    if not ok:
        return False, steps
    ok, _ = exec_ev("RECEIPT", "receipt", "DRYRUN receipt action=%s duration_s=0" % code)
    if not ok:
        return False, steps
    ok, _ = advance("VERIFYING", "verifying")
    if not ok:
        return False, steps
    ok, _ = advance("CLOSED", "closed")
    return ok, steps


def scan_once(api, run_id, whitelist, mode, log, verbose=True, auth=""):
    """扫一轮：返回本轮处理的 (code, ok) 列表。非白名单的 CONFIRMED 动作只记日志跳过。"""
    j = _get(api, "/api/action-states?run_id=%s" % run_id, auth=auth)
    states = j.get("action_states") or []
    todo = eligible_actions(states, whitelist)
    for a in states:
        if a.get("state") == "CONFIRMED" and a not in todo and verbose:
            print("[gateway] skip %s (%s) 非白名单/非田间动作" % (a.get("code"), a.get("kind")))
    done = []
    for a in todo:
        ok, _ = drive_one(api, run_id, a, mode, log, auth=auth)
        done.append((a.get("code"), ok))
        if verbose:
            print("[gateway] run #%s %s → %s" % (run_id, a.get("code"), "CLOSED" if ok else "STOPPED(见日志)"))
    return done


def main(argv=None):
    ap = argparse.ArgumentParser(description="qy-gateway · 执行闭环网关（P0 干跑版）")
    ap.add_argument("--api", default="http://127.0.0.1:8088", help="引擎 API 地址")
    ap.add_argument("--run-id", default="", help="目标 run；留空=每轮自动取最新 run")
    ap.add_argument("--whitelist", default=",".join(DEFAULT_WHITELIST),
                    help="可下发动作码，逗号分隔（默认 T06,T08）")
    ap.add_argument("--mode", default="record-only", choices=["auto", "record-only"],
                    help="执行模式上限：record-only=干跑（P0 默认）；auto=允许门控放行时才动执行器")
    ap.add_argument("--auth", default=os.environ.get("QY_AUTH", ""),
                    help="可选 Basic 认证 user:pass（serve.py 开启 --auth 时必填；也读 QY_AUTH）")
    ap.add_argument("--once", action="store_true", help="只扫一轮")
    ap.add_argument("--poll", type=float, default=5.0, help="轮询间隔秒（非 --once 时）")
    ap.add_argument("--log", default="", help="JSONL 日志路径（追加）")
    args = ap.parse_args(argv)
    wl = [x.strip() for x in args.whitelist.split(",") if x.strip()]
    if args.once:
        rid = args.run_id
        if not rid:
            runs = _get(args.api, "/api/runs", auth=args.auth).get("runs") or []
            rid = runs[0]["run_id"] if runs else None
        if rid is None:
            print("[gateway] 无可用 run")
            return 1
        scan_once(args.api, rid, wl, args.mode, args.log, auth=args.auth)
        return 0
    while True:
        try:
            rid = args.run_id
            if not rid:
                runs = _get(args.api, "/api/runs", auth=args.auth).get("runs") or []
                rid = runs[0]["run_id"] if runs else None
            if rid is not None:
                scan_once(args.api, rid, wl, args.mode, args.log, verbose=False, auth=args.auth)
        except Exception as e:
            print("[gateway] poll error: %s" % e, file=sys.stderr)
        time.sleep(args.poll)


if __name__ == "__main__":
    sys.exit(main())
