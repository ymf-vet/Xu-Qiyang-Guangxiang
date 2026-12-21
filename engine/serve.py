# -*- coding: utf-8 -*-
"""看板 HTTP + API 服务（2026-12-17）：静态看板 + 情景回放 + 动作回执 + SSE 实时流。

只依赖 Python 标准库，兼容 Python 3.6+（旧环境为 3.6.8：不用 PEP604 类型注解 / from __future__；ThreadingHTTPServer 在 3.7 才有，这里用 ThreadingMixIn+HTTPServer 自建）：
- GET /                    → 最新 dashboard（out/index.html；无则 dashboard.html）
- GET /runs/<date>/...     → 按评估日回放（out/runs/<date>/index.html）
- GET /api/runs            → 历史 run 列表（SQLite runs 表；无库则扫 out/runs/）
- GET /api/run/<id|date>   → 某 run 的 result.json
- GET /api/action-states?run_id=N  → 某 run 的动作状态（decision.actions 全量 + events 重放，含 DRAFT）
- GET /api/receipts        → 执行回执（CMD_ACK/ACTUATOR_ON/ACTUATOR_OFF/RECEIPT + 状态机事件）
- POST /api/action         → 推进动作状态（CONFIRMED/EXECUTED/CLOSED/EXPIRED）→ 调 qy-runtime --action-state
- POST /api/exec           → 追加执行链事件（ACTUATOR_ON/OFF、CMD_ACK、RECEIPT…）→ 调 qy-runtime --exec（门控+幂等）
- GET /api/stream          → SSE：轮询 events 表推送新事件（Server-Sent Events）
- GET /api/health          → 健康检查

用法：
    python -m engine.serve --out out --db /var/lib/qiyang-runtime/qy.sqlite --runtime /opt/qiyang-runtime/bin/qy-runtime --port 8088
"""

import argparse
import json
import os
import sqlite3
import subprocess
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from socketserver import ThreadingMixIn


class ThreadingHTTPServer(ThreadingMixIn, HTTPServer):
    daemon_threads = True

from pathlib import Path
from urllib.parse import parse_qs, urlparse

STATE = {"out": None, "db": None, "runtime": None, "key": None, "auth": "", "webhook": None}


def _json_bytes(obj):
    return json.dumps(obj, ensure_ascii=False).encode("utf-8")


def _db_connect():
    db = STATE.get("db")
    if not db or not os.path.exists(db):
        return None
    try:
        conn = sqlite3.connect("file:%s?mode=ro" % db, uri=True, timeout=3)
        conn.row_factory = sqlite3.Row
        return conn
    except Exception:
        return None


def runs_list(limit=100):
    """历史 run 列表：优先 SQLite runs 表；无库则扫 out/runs/<date>/。"""
    out = []
    conn = _db_connect()
    if conn is not None:
        try:
            cur = conn.execute(
                "SELECT id, assess_date, hour, alert, raw_alert, gxi, alert_gxi, alert_d, confirm, "
                "event_count, created_at, head_hash FROM runs ORDER BY id DESC LIMIT ?", (limit,))
            for r in cur.fetchall():
                out.append({
                    "run_id": r["id"], "assess_date": r["assess_date"], "hour": r["hour"],
                    "alert": r["alert"], "gxi": r["gxi"], "alert_gxi": r["alert_gxi"],
                    "alert_qi_yang": r["alert_d"], "confirm": r["confirm"],
                    "event_count": r["event_count"], "created_at": r["created_at"],
                    "head_hash": r["head_hash"],
                })
            conn.close()
            if out:
                return out
        except Exception:
            try:
                conn.close()
            except Exception:
                pass
    out_dir = STATE.get("out")
    if out_dir:
        rd = Path(out_dir) / "runs"
        if rd.exists():
            for d in sorted(rd.iterdir(), reverse=True)[:limit]:
                res = d / "result.json"
                if not res.exists():
                    continue
                try:
                    x = json.loads(res.read_text(encoding="utf-8"))
                    c = x.get("decision", {})
                    out.append({
                        "run_id": d.name, "assess_date": d.name, "hour": x.get("hour"),
                        "alert": c.get("alert"), "gxi": (x.get("gxi") or {}).get("gxi"),
                        "alert_gxi": (x.get("gxi") or {}).get("alert_gxi"),
                        "alert_qi_yang": (x.get("drivers") or {}).get("alert_qi_yang"),
                        "confirm": c.get("confirm"),
                        "event_count": ((x.get("audit") or {}).get("event_count")),
                        "created_at": (x.get("meta") or {}).get("generated_at"),
                        "head_hash": (x.get("audit") or {}).get("head_hash"),
                    })
                except Exception:
                    continue
    return out


def run_result(run_id):
    """某 run 的 result.json：SQLite result_json 优先；否则 out/runs/<date>/result.json。"""
    conn = _db_connect()
    if conn is not None:
        try:
            try:
                rid = int(run_id)
            except Exception:
                rid = -1
            if rid >= 0:
                row = conn.execute("SELECT result_json FROM runs WHERE id=?", (rid,)).fetchone()
                if row is not None:
                    conn.close()
                    return json.loads(row["result_json"])
            row = conn.execute("SELECT result_json FROM runs WHERE assess_date=? ORDER BY id DESC LIMIT 1", (run_id,)).fetchone()
            conn.close()
            if row is not None:
                return json.loads(row["result_json"])
        except Exception:
            try:
                conn.close()
            except Exception:
                pass
    out_dir = STATE.get("out")
    if out_dir:
        p = Path(out_dir) / "runs" / str(run_id) / "result.json"
        if p.exists():
            return json.loads(p.read_text(encoding="utf-8"))
    return None


def receipts(limit=50):
    """执行回执：events 表里执行链/状态机事件。"""
    conn = _db_connect()
    if conn is None:
        return []
    try:
        cur = conn.execute(
            "SELECT e.run_id, e.seq, e.event_id, e.type, e.t_utc, e.payload_json, r.assess_date "
            "FROM events e JOIN runs r ON r.id = e.run_id "
            "WHERE e.type IN ('CMD_ISSUED','CMD_ACK','ACTUATOR_ON','ACTUATOR_OFF','RECEIPT',"
            "'CMD_CONFIRMED','ACTION_SCHEDULED','ACTION_RUNNING','ACTION_EXECUTED','ACTION_VERIFYING',"
            "'ACTION_CLOSED','CMD_EXPIRED','ACTION_ESCALATED','ACTION_ABORTED','ACTION_ROLLED_BACK') "
            "ORDER BY e.run_id DESC, e.seq DESC LIMIT ?", (limit,))
        out = []
        for r in cur.fetchall():
            payload = {}
            try:
                payload = json.loads(r["payload_json"] or "{}")
            except Exception:
                pass
            out.append({
                "run_id": r["run_id"], "assess_date": r["assess_date"], "seq": r["seq"],
                "event_id": r["event_id"], "type": r["type"], "t_utc": r["t_utc"],
                "action_key": payload.get("action_key") or payload.get("order_id") or payload.get("code") or "",
                "payload": payload,
            })
        conn.close()
        return out
    except Exception:
        try:
            conn.close()
        except Exception:
            pass
        return []


def action_states(run_id):
    """某 run 的动作状态（2026-12-20 修：P0 网关需要完整动作清单，含仍为 DRAFT 的动作）：
    以 result.decision.actions（含 kind/executor/confirm/response_h）为基础，叠加 events 表状态机事件重放。"""
    res = run_result(run_id)
    conn = _db_connect()
    states = {}
    order_by_type = {}
    if res is not None:
        dec = res.get("decision") or {}
        for o in dec.get("orders") or []:
            order_by_type[o.get("type")] = o.get("order_id") or ""
        for a in dec.get("actions") or []:
            oid = order_by_type.get(a.get("doc_type")) or ""
            code = a.get("code") or ""
            key = ("%s/%s" % (oid, code)) if oid else code
            states[key] = {
                "key": key, "order_id": oid or None, "code": code, "name": a.get("name"),
                "kind": a.get("kind"), "executor": a.get("executor"), "priority": a.get("priority"),
                "doc_type": a.get("doc_type"), "confirm": a.get("confirm"),
                "response_h": a.get("response_h") if a.get("response_h") is not None else 24,
                "state": "DRAFT", "latest_event_id": None, "latest_seq": 0,
            }
        chain = (res.get("chain") or {}).get("action_states")
        for c in chain or []:
            k = c.get("key")
            if k in states:
                states[k].update({kk: c.get(kk) for kk in
                                  ("state", "latest_event_id", "latest_seq", "deadline_utc") if kk in c})
    if conn is not None:
        try:
            cur = conn.execute(
                "SELECT type, payload_json, event_id, seq FROM events WHERE run_id=? ORDER BY seq",
                (int(run_id),))
            _MAP = {"CMD_CONFIRMED": "CONFIRMED", "ACTION_SCHEDULED": "SCHEDULED", "ACTION_RUNNING": "RUNNING",
                    "ACTION_EXECUTED": "EXECUTED", "ACTION_VERIFYING": "VERIFYING", "ACTION_CLOSED": "CLOSED",
                    "CMD_EXPIRED": "EXPIRED", "ACTION_ESCALATED": "ESCALATED", "ACTION_ABORTED": "ABORTED",
                    "ACTION_ROLLED_BACK": "ROLLED_BACK"}
            for r in cur.fetchall():
                ty = r["type"]
                if ty not in _MAP:
                    continue
                try:
                    p = json.loads(r["payload_json"] or "{}")
                except Exception:
                    p = {}
                key = p.get("action_key")
                if not key:
                    continue
                to = _MAP[ty]
                e = states.setdefault(key, {"key": key, "code": p.get("code"), "name": p.get("name"),
                                            "state": "DRAFT", "kind": None, "executor": None,
                                            "confirm": p.get("confirm"), "response_h": p.get("response_h")})
                e["state"] = to
                e["latest_event_id"] = r["event_id"]
                e["latest_seq"] = r["seq"]
            conn.close()
        except Exception:
            try:
                conn.close()
            except Exception:
                pass
    return {"run_id": run_id, "action_states": list(states.values()), "source": "decision+events-replay"}


def advance_action(body):
    """POST /api/action：转发 qy-runtime --action-state（状态机 + 幂等 + 签名在 Rust 侧保证）。"""
    rt = STATE.get("runtime")
    db = STATE.get("db")
    key = STATE.get("key")
    if not rt or not db:
        return {"ok": False, "error": "runtime/db 未配置"}
    run_id = str(body.get("run_id", ""))
    state = str(body.get("action", "")).upper()
    key_or_code = str(body.get("action_key") or body.get("action_code") or body.get("action_order_id") or "")
    if not run_id or state not in ("CONFIRMED", "SCHEDULED", "RUNNING", "EXECUTED", "VERIFYING", "CLOSED", "EXPIRED", "ESCALATED", "ABORTED", "ROLLED_BACK") or not key_or_code:
        return {"ok": False, "error": "需要 run_id / action / action_key"}
    args = [rt, "--action-state", "--db", db, "--run-id", run_id,
            "--action", state, "--clock", "system", "--action-code", key_or_code]
    if body.get("idem_key"):
        args += ["--action-idem-key", str(body["idem_key"])]
    if body.get("note"):
        args += ["--action-note", str(body["note"])]
    if key:
        args += ["--sign-key", key]
    try:
        pr = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
        return {"ok": pr.returncode == 0, "code": pr.returncode,
                "stdout": pr.stdout.decode("utf-8", "replace"), "stderr": pr.stderr.decode("utf-8", "replace")}
    except Exception as e:
        return {"ok": False, "error": str(e)}


def exec_event(body):
    """POST /api/exec（2026-12-20，P0 执行闭包）：转发 qy-runtime --exec 追加执行链事件。
    事件类型：ACTUATOR_ON / ACTUATOR_OFF / CMD_ACK / CMD_ISSUED / RECEIPT；时钟降级门控 + 幂等 + 签名在 Rust 侧。
    body.mode = "record-only" 时即使时钟 OK 也会被门控拒 ACTUATOR_* 并转写 RECEIPT（干跑/演练）。"""
    rt = STATE.get("runtime")
    db = STATE.get("db")
    key = STATE.get("key")
    if not rt or not db:
        return {"ok": False, "error": "runtime/db 未配置"}
    run_id = str(body.get("run_id", ""))
    etype = str(body.get("type", "")).upper()
    if not run_id or not etype:
        return {"ok": False, "error": "需要 run_id / type"}
    args = [rt, "--exec", "--db", db, "--run-id", run_id, "--clock", "system",
            "--exec-type", etype,
            "--exec-cmd", str(body.get("cmd", "")),
            "--exec-order-id", str(body.get("order_id", ""))]
    if body.get("idem_key"):
        args += ["--exec-idem-key", str(body["idem_key"])]
    mode = str(body.get("mode", "")).strip().lower()
    if mode:
        args += ["--exec-mode", mode]
    if key:
        args += ["--sign-key", key]
    try:
        pr = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
        return {"ok": pr.returncode == 0, "code": pr.returncode,
                "stdout": pr.stdout.decode("utf-8", "replace"), "stderr": pr.stderr.decode("utf-8", "replace")}
    except Exception as e:
        return {"ok": False, "error": str(e)}


def _bk_sha256_file(path):
    import hashlib
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def _bk_canonical(obj):
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"), default=str)


def _bk_event_hash(ev):
    import hashlib
    return hashlib.sha256(_bk_canonical({k: v for k, v in ev.items() if k not in ("hash", "signature")}).encode("utf-8")).hexdigest()


def _bk_verify(db_path):
    """只读打开 SQLite → 逐 run 复算哈希链（与 engine/backup.py 同口径；内联以便单文件部署）。"""
    conn = sqlite3.connect("file:%s?mode=ro" % db_path, uri=True, timeout=5)
    conn.row_factory = sqlite3.Row
    out = {"ok": True, "runs": [], "counts": {}, "errors": []}
    GEN = "0" * 64
    try:
        for t in ("runs", "events", "action_states"):
            try:
                out["counts"][t] = conn.execute("SELECT COUNT(*) FROM %s" % t).fetchone()[0]
            except Exception as e:
                out["ok"] = False
                out["errors"].append("table %s: %s" % (t, e))
        if "runs" not in out["counts"] or "events" not in out["counts"]:
            return out
        for r in conn.execute("SELECT id, event_count, head_hash FROM runs ORDER BY id").fetchall():
            rid, exp_n, exp_head = r["id"], int(r["event_count"] or 0), (r["head_hash"] or "")
            rows = conn.execute("SELECT * FROM events WHERE run_id=? ORDER BY seq", (rid,)).fetchall()
            prev, ok, reason = GEN, True, ""
            if len(rows) != exp_n:
                ok, reason = False, "event_count %d != %d" % (len(rows), exp_n)
            for i, row in enumerate(rows, 1):
                if not ok:
                    break
                ev = {
                    "event_id": row["event_id"], "seq": row["seq"], "type": row["type"],
                    "t_utc": row["t_utc"], "t_mono_ns": row["t_mono_ns"],
                    "clock_source": row["clock_source"], "clock_quality": row["clock_quality"],
                    "parent_id": row["parent_id"], "payload": json.loads(row["payload_json"] or "{}"),
                    "payload_hash": row["payload_hash"], "refs": json.loads(row["refs_json"] or "[]"),
                    "prev_hash": row["prev_hash"], "hash": row["hash"],
                }
                if row["signature"]:
                    ev["signature"] = row["signature"]
                if row["idempotency_key"]:
                    ev["idempotency_key"] = row["idempotency_key"]
                if ev["seq"] != i:
                    ok, reason = False, "seq %s != %d" % (ev["seq"], i)
                elif ev["prev_hash"] != prev:
                    ok, reason = False, "prev_hash break at seq %d" % i
                elif ev["hash"] != _bk_event_hash(ev):
                    ok, reason = False, "hash mismatch at seq %d" % i
                else:
                    prev = ev["hash"]
            if ok and prev != exp_head:
                ok, reason = False, "head_hash mismatch"
            out["runs"].append({"run_id": rid, "ok": ok, "events": len(rows), "reason": reason or "OK"})
            if not ok:
                out["ok"] = False
    finally:
        try:
            conn.close()
        except Exception:
            pass
    out["size"] = os.path.getsize(db_path) if os.path.exists(db_path) else 0
    return out


def _backup_state():
    """在线备份当前生产 SQLite 到临时文件并校验。返回 (tmp_path, meta) 或 (None, error_dict)。

    修复（2026-12-20）：原实现 `import backup`（engine/backup.py）在单文件部署（/opt 只拷了 serve.py）时
    ModuleNotFoundError → 请求线程抛出 → 空回复/整站假死。现改为完全自包含：
      1) 首选 qy-runtime --backup-db <tmp> --db <src>（rusqlite 在线 backup，输出 JSON meta）
      2) 退路 Python sqlite3.Connection.backup；再退路文件复制
      3) 校验用内联 _bk_verify（与 engine/backup.py 同口径），sha256 内联
    任何异常都在此捕获返回 dict，绝不向 HTTP 线程抛。
    """
    db = STATE.get("db")
    if not db or not os.path.exists(db):
        return None, {"ok": False, "error": "db 不存在: %s" % (db or "")}
    try:
        import tempfile
        import datetime as _dt
        import subprocess as _sp
        tmp = tempfile.mktemp(prefix="qy_dl_", suffix=".sqlite")
        done = False
        rt = STATE.get("runtime") or ""
        if rt and os.path.exists(rt):
            r = _sp.run([rt, "--backup-db", tmp, "--db", db, "--backup-note", "api-download"],
                        stdout=_sp.PIPE, stderr=_sp.PIPE, universal_newlines=True, timeout=60)
            if r.returncode == 0 and os.path.exists(tmp) and os.path.getsize(tmp) > 0:
                done = True
        if not done:
            try:
                s = sqlite3.connect("file:%s?mode=ro" % db, uri=True, timeout=10)
                d = sqlite3.connect(tmp)
                try:
                    s.backup(d)
                finally:
                    d.close()
                    s.close()
                done = os.path.exists(tmp) and os.path.getsize(tmp) > 0
            except Exception:
                done = False
        if not done:
            import shutil as _sh
            _sh.copyfile(db, tmp)
        v = _bk_verify(tmp)
        digest = _bk_sha256_file(tmp)
        stamp = _dt.datetime.now(_dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        meta = {
            "ok": bool(v.get("ok")),
            "bytes": os.path.getsize(tmp),
            "sha256": digest,
            "stamp": stamp,
            "file": "qy_backup_%s.sqlite" % stamp,
            "verified": v,
        }
        return tmp, meta
    except Exception as e:
        return None, {"ok": False, "error": "%s: %s" % (type(e).__name__, e)}


WEBHOOK_EXEC_TYPES = (
    "CMD_ACK", "ACTUATOR_ON", "ACTUATOR_OFF", "RECEIPT",
    "CMD_CONFIRMED", "ACTION_SCHEDULED", "ACTION_RUNNING", "ACTION_EXECUTED", "ACTION_VERIFYING",
    "ACTION_CLOSED", "CMD_EXPIRED", "ACTION_ESCALATED", "ACTION_ABORTED", "ACTION_ROLLED_BACK",
)


def _webhook_sign(secret, body_bytes):
    """HMAC-SHA256(secret, body) → hex（无 secret 返回空串）。"""
    if not secret:
        return ""
    import hashlib
    import hmac
    return hmac.new(secret.encode("utf-8"), body_bytes, hashlib.sha256).hexdigest()


def _webhook_post(url, secret, ev):
    """POST 一条事件到 webhook；返回 (ok, detail)。失败重试 2 次（退避 1s/2s），不抛异常。"""
    import urllib.request
    body = json.dumps(ev, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    headers = {"Content-Type": "application/json; charset=utf-8", "X-QY-Event": ev.get("type", ""),
               "User-Agent": "qy-serve-webhook/1.0"}
    sig = _webhook_sign(secret, body)
    if sig:
        headers["X-QY-Signature"] = "sha256=" + sig
    last = ""
    for attempt in range(3):
        try:
            req = urllib.request.Request(url, data=body, headers=headers, method="POST")
            with urllib.request.urlopen(req, timeout=5) as r:
                return True, "HTTP %s" % r.status
        except Exception as e:
            last = str(e)
            if attempt < 2:
                time.sleep(1.0 * (attempt + 1))
    return False, last


def _webhook_loop(url, secret, poll_s=5.0):
    """后台线程：轮询 events 表新事件 → 过滤 → POST。启动时以当前最大 rowid 为游标（不回放历史）。
    游标用 events.rowid（插入顺序）：状态机/执行事件会追加到旧 run（如回放 run），
    不能用 (run_id, seq) 字典序当游标，否则追加到旧 run 的事件会被永久跳过。"""
    conn = _db_connect()
    last_rowid = 0
    if conn is not None:
        try:
            row = conn.execute("SELECT COALESCE(MAX(rowid),0) AS m FROM events").fetchone()
            last_rowid = int(row["m"] or 0)
        except Exception:
            pass
        try:
            conn.close()
        except Exception:
            pass
    while True:
        time.sleep(poll_s)
        try:
            conn = _db_connect()
            if conn is None:
                continue
            try:
                cur = conn.execute(
                    "SELECT e.rowid AS rid, e.run_id, e.seq, e.event_id, e.type, e.t_utc, e.payload_json, r.assess_date, r.alert "
                    "FROM events e JOIN runs r ON r.id=e.run_id "
                    "WHERE e.rowid > ? "
                    "ORDER BY e.rowid LIMIT 200", (last_rowid,))
                rows = cur.fetchall()
            finally:
                try:
                    conn.close()
                except Exception:
                    pass
            for r in rows:
                last_rowid = int(r["rid"])
                etype = r["type"]
                try:
                    payload = json.loads(r["payload_json"] or "{}")
                except Exception:
                    payload = {}
                # 过滤：Alert≥2 的 DECISION + 执行/状态机事件
                if etype == "DECISION":
                    if int(payload.get("alert", r["alert"] or 0) or 0) < 2:
                        continue
                elif etype not in WEBHOOK_EXEC_TYPES:
                    continue
                ev = {
                    "source": "qiyang", "kind": "decision" if etype == "DECISION" else "exec",
                    "event_id": r["event_id"], "run_id": r["run_id"], "assess_date": r["assess_date"],
                    "seq": r["seq"], "type": etype, "t_utc": r["t_utc"],
                    "alert": payload.get("alert", r["alert"]), "payload": payload,
                    "sent_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                }
                ok, detail = _webhook_post(url, secret, ev)
                if not ok and not os.environ.get("QY_SERVE_QUIET"):
                    sys.stderr.write("[qy-webhook] 投递失败 %s %s: %s\n" % (etype, r["event_id"], detail))
        except Exception as e:
            if not os.environ.get("QY_SERVE_QUIET"):
                sys.stderr.write("[qy-webhook] 轮询异常: %s\n" % e)


def start_webhook(url, secret="", poll_s=5.0):
    """启动 webhook 后台线程（daemon）；返回线程或 None。"""
    import threading
    if not url:
        return None
    t = threading.Thread(target=_webhook_loop, args=(url, secret, poll_s), name="qy-webhook", daemon=True)
    t.start()
    return t


class Handler(BaseHTTPRequestHandler):
    server_version = "qiyang-dashboard/1.0"

    def log_message(self, fmt, *args):
        if os.environ.get("QY_SERVE_QUIET"):
            return
        sys.stderr.write("[qy-serve] " + (fmt % args) + "\n")

    def _send(self, code, body, ctype="application/json; charset=utf-8", extra=None):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Access-Control-Allow-Origin", "*")
        if extra:
            for k, v in extra.items():
                self.send_header(k, v)
        self.end_headers()
        try:
            self.wfile.write(body)
        except Exception:
            pass

    def _check_auth(self):
        """可选 Basic 认证（W1，2026-12-19）：仅当 --auth user:pass 配置时启用；未配置则保持开放。
        返回 True=继续处理；False=已回 401 并带 WWW-Authenticate。"""
        import base64
        auth = STATE.get("auth") or ""
        if not auth:
            return True
        hdr = self.headers.get("Authorization") or ""
        if hdr.startswith("Basic "):
            try:
                if base64.b64decode(hdr[6:].strip()).decode("utf-8") == auth:
                    return True
            except Exception:
                pass
        self._send(401, b"auth required", "text/plain", {"WWW-Authenticate": 'Basic realm="qiyang"'})
        return False

    def _static(self, rel):
        out_dir = STATE.get("out")
        if not out_dir:
            self._send(404, b"no out dir", "text/plain")
            return
        base = Path(out_dir).resolve()
        p = (base / rel).resolve()
        try:
            p.relative_to(base)
        except Exception:
            self._send(403, b"forbidden", "text/plain")
            return
        if p.is_dir():
            p = p / "index.html"
        if not p.exists():
            self._send(404, b"not found", "text/plain")
            return
        data = p.read_bytes()
        ct = "text/html; charset=utf-8"
        if p.suffix == ".json":
            ct = "application/json; charset=utf-8"
        elif p.suffix == ".css":
            ct = "text/css; charset=utf-8"
        elif p.suffix == ".js":
            ct = "application/javascript; charset=utf-8"
        self._send(200, data, ct)

    def do_GET(self):  # noqa: N802
        if not self._check_auth():
            return
        u = urlparse(self.path)
        path = u.path
        qs = parse_qs(u.query)
        if path == "/api/health":
            self._send(200, _json_bytes({"ok": True, "out": STATE.get("out"), "db": STATE.get("db"),
                                         "runtime": STATE.get("runtime"), "time": time.time()}))
            return
        if path == "/api/runs":
            self._send(200, _json_bytes({"runs": runs_list(int((qs.get("limit") or [100])[0]))}))
            return
        if path.startswith("/api/run/"):
            rid = path[len("/api/run/"):].strip("/")
            r = run_result(rid)
            if r is None:
                self._send(404, _json_bytes({"ok": False, "error": "run not found"}))
            else:
                self._send(200, _json_bytes(r))
            return
        if path == "/api/action-states":
            rid = (qs.get("run_id") or [""])[0]
            self._send(200, _json_bytes(action_states(rid)))
            return
        if path == "/api/receipts":
            self._send(200, _json_bytes({"receipts": receipts(int((qs.get("limit") or [50])[0]))}))
            return
        if path == "/api/backup":
            # 2026-12-19：SQLite 在线备份/导出。?download=1 直接下载 .sqlite；否则返回 JSON 元信息（含链校验）
            tmp, meta = _backup_state()
            if tmp is None:
                self._send(500, _json_bytes(meta))
                return
            try:
                want_dl = (qs.get("download") or [""])[0] in ("1", "true", "yes")
                if want_dl:
                    with open(tmp, "rb") as f:
                        data = f.read()
                    self._send(200, data, "application/octet-stream",
                               {"Content-Disposition": 'attachment; filename="%s"' % meta["file"],
                                "X-QY-Sha256": meta["sha256"]})
                else:
                    self._send(200, _json_bytes(meta))
            finally:
                try:
                    os.remove(tmp)
                except Exception:
                    pass
            return
        if path == "/api/stream":
            self._sse()
            return
        if path == "/cities" or path == "/cities/":
            out_dir = STATE.get("out")
            if out_dir and (Path(out_dir) / "cities" / "index.html").exists():
                self._static("cities/index.html")
            else:
                self._send(404, "<meta charset=utf-8><h3>暂无 20 城总览（bench 尚未生成）</h3>".encode("utf-8"), "text/html; charset=utf-8")
            return
        if path == "/" or path == "":
            out_dir = STATE.get("out")
            if out_dir and not (Path(out_dir) / "index.html").exists() and (Path(out_dir) / "dashboard.html").exists():
                self._static("dashboard.html")
            else:
                self._static("index.html")
            return
        # /runs/<run_id>/index.html 兼容（2026-12-18）：目录实际按评估日存档，run_id 先解析成 assess_date
        if path.startswith("/runs/"):
            seg = path[len("/runs/"):].split("/", 1)[0]
            if seg.isdigit():  # 纯数字 = run_id；日期目录(2026-12-18) 走静态
                resume_path = None
                conn = _db_connect()
                if conn is not None:
                    try:
                        row = conn.execute("SELECT assess_date FROM runs WHERE id=?", (int(seg),)).fetchone()
                        conn.close()
                        if row is not None:
                            resume_path = "runs/%s/%s" % (row["assess_date"], path[len("/runs/"):].split("/", 1)[1] if "/" in path[len("/runs/"):] else "index.html")
                    except Exception:
                        try:
                            conn.close()
                        except Exception:
                            pass
                if resume_path:
                    self._static(resume_path)
                    return
        self._static(path.lstrip("/"))

    def _sse(self):
        """SSE：先发现当前最大 events.rowid 作游标（插入顺序），再每 2s 轮询新事件。
        用 rowid 而非 (run_id, seq)：执行/状态机事件会追加到旧 run，字典序游标会漏推。"""
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream; charset=utf-8")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "keep-alive")
        self.send_header("Access-Control-Allow-Origin", "*")
        self.end_headers()
        try:
            self.wfile.write(b"retry: 3000\n\n")
            self.wfile.flush()
        except Exception:
            return
        conn = _db_connect()
        last_rowid = 0
        if conn is not None:
            try:
                row = conn.execute("SELECT COALESCE(MAX(rowid),0) AS m FROM events").fetchone()
                last_rowid = int(row["m"] or 0)
            except Exception:
                pass
            try:
                conn.close()
            except Exception:
                pass
        hb = 0
        while True:
            time.sleep(2.0)
            hb += 1
            evs = []
            conn = _db_connect()
            if conn is not None:
                try:
                    cur = conn.execute(
                        "SELECT e.rowid AS rid, e.run_id, e.seq, e.event_id, e.type, e.t_utc, r.assess_date "
                        "FROM events e JOIN runs r ON r.id=e.run_id "
                        "WHERE e.rowid > ? "
                        "ORDER BY e.rowid LIMIT 200", (last_rowid,))
                    for r in cur.fetchall():
                        evs.append({"run_id": r["run_id"], "assess_date": r["assess_date"], "seq": r["seq"],
                                    "event_id": r["event_id"], "type": r["type"], "t_utc": r["t_utc"]})
                        last_rowid = int(r["rid"])
                    conn.close()
                except Exception:
                    try:
                        conn.close()
                    except Exception:
                        pass
            try:
                if evs:
                    for ev in evs:
                        payload = json.dumps(ev, ensure_ascii=False)
                        self.wfile.write(("id: %s-%s\nevent: qy-event\ndata: %s\n\n" % (ev["run_id"], ev["seq"], payload)).encode("utf-8"))
                    self.wfile.flush()
                elif hb % 15 == 0:
                    self.wfile.write((": hb %d\n\n" % int(time.time())).encode("utf-8"))
                    self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, OSError):
                return

    def do_POST(self):  # noqa: N802
        if not self._check_auth():
            return
        u = urlparse(self.path)
        if u.path == "/api/action":
            try:
                n = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            except Exception as e:
                self._send(400, _json_bytes({"ok": False, "error": str(e)}))
                return
            res = advance_action(body)
            self._send(200 if res.get("ok") else 400, _json_bytes(res))
            return
        if u.path == "/api/exec":
            try:
                n = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            except Exception as e:
                self._send(400, _json_bytes({"ok": False, "error": str(e)}))
                return
            res = exec_event(body)
            self._send(200 if res.get("ok") else 400, _json_bytes(res))
            return
        self._send(404, _json_bytes({"ok": False, "error": "not found"}))


def main(argv=None):
    ap = argparse.ArgumentParser(description="徐农分看板 HTTP + API + SSE 服务")
    ap.add_argument("--out", default="out", help="看板输出目录（含 index.html / runs/）")
    ap.add_argument("--db", default="rust/data/qy_runtime.sqlite", help="SQLite 运行库（runs/events）")
    ap.add_argument("--runtime", default="rust/target/release/qy-runtime", help="qy-runtime 二进制（推进动作状态）")
    ap.add_argument("--key", default="", help="签名密钥（可选，推进动作状态时传给 --sign-key）")
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--port", type=int, default=8088)
    ap.add_argument("--auth", default="", help="可选 Basic 认证 user:pass（W1 外网暴露用；留空=不认证）")
    ap.add_argument("--webhook-url", default=os.environ.get("QY_WEBHOOK_URL", ""),
                    help="可选 webhook 地址（POST 新事件：Alert≥2 的 DECISION + 执行/状态机事件；留空=不推送）")
    ap.add_argument("--webhook-secret", default=os.environ.get("QY_WEBHOOK_SECRET", ""),
                    help="webhook HMAC-SHA256 密钥（可选；设置后在 X-QY-Signature: sha256=<hex>）")
    ap.add_argument("--webhook-poll", type=float, default=float(os.environ.get("QY_WEBHOOK_POLL_S", "5")),
                    help="webhook 轮询间隔秒（默认 5）")
    args = ap.parse_args(argv)
    STATE.update({"out": str(Path(args.out).resolve()), "db": args.db, "runtime": args.runtime,
                  "key": args.key or None, "auth": args.auth or "",
                  "webhook": {"url": args.webhook_url or "", "secret": args.webhook_secret or ""}})
    if args.webhook_url:
        start_webhook(args.webhook_url, args.webhook_secret or "", args.webhook_poll)
        print("[qy-serve] webhook → %s（轮询 %.0fs）" % (args.webhook_url, args.webhook_poll), flush=True)
    srv = ThreadingHTTPServer((args.host, args.port), Handler)
    print("[qy-serve] http://%s:%d/  out=%s db=%s" % (args.host, args.port, STATE["out"], STATE["db"]), flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
