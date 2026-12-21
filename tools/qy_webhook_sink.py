#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""qy-webhook-sink · 本地 webhook 接收器（2026-12-21）

用途：给 `serve.py --webhook-url` 一个真实可用的落点（单机/内网部署默认没有外部接收端）。
- POST 任意路径：读 body，若配置了 secret 则校验 `X-QY-Signature: sha256=<HMAC-SHA256(secret, body)>`，
  不匹配返回 401 并记录 `sig_ok=false`；通过则追加一行 JSON 到 `--log`（JSONL），返回 200。
- GET /health：返回 `{"ok":true,"count":N,"secret":bool}`。

用法：
    python tools/qy_webhook_sink.py --host 127.0.0.1 --port 8089 --log webhook_sink.jsonl --secret SECRET
"""
import argparse
import hashlib
import hmac
import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

try:
    from http.server import ThreadingHTTPServer  # Python 3.7+
except ImportError:  # Python 3.6 兼容：手工拼一个线程化服务器
    import socketserver

    class ThreadingHTTPServer(socketserver.ThreadingMixIn, HTTPServer):
        daemon_threads = True

STATE = {"log": "", "secret": "", "count": 0, "rejected": 0}
_LOCK = threading.Lock()


def verify_signature(secret, body_bytes, header_value):
    """校验 X-QY-Signature（`sha256=<hex>`）；无 secret 时视为通过。"""
    if not secret:
        return True
    if not header_value or not header_value.startswith("sha256="):
        return False
    want = hmac.new(secret.encode("utf-8"), body_bytes, hashlib.sha256).hexdigest()
    return hmac.compare_digest(header_value[len("sha256="):], want)


class Handler(BaseHTTPRequestHandler):
    server_version = "qy-webhook-sink/1.0"

    def log_message(self, fmt, *args):
        if os.environ.get("QY_SERVE_QUIET"):
            return
        import sys
        sys.stderr.write("[qy-webhook-sink] " + (fmt % args) + "\n")

    def _send(self, code, obj):
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except Exception:
            pass

    def do_GET(self):  # noqa: N802
        if self.path.split("?")[0] in ("/health", "/api/health"):
            with _LOCK:
                self._send(200, {"ok": True, "count": STATE["count"], "rejected": STATE["rejected"],
                                 "secret": bool(STATE["secret"])})
            return
        self._send(404, {"ok": False, "error": "not found"})

    def do_POST(self):  # noqa: N802
        try:
            n = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(n)
        except Exception as e:
            self._send(400, {"ok": False, "error": str(e)})
            return
        sig = self.headers.get("X-QY-Signature", "")
        ok_sig = verify_signature(STATE["secret"], body, sig)
        try:
            parsed = json.loads(body.decode("utf-8") or "{}")
        except Exception:
            parsed = None
        rec = {"received_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
               "event": self.headers.get("X-QY-Event", ""), "sig_ok": ok_sig,
               "signature": sig, "body": parsed if parsed is not None else body.decode("utf-8", "replace")}
        with _LOCK:
            if ok_sig:
                STATE["count"] += 1
            else:
                STATE["rejected"] += 1
            log = STATE["log"]
            if log:
                try:
                    with open(log, "a", encoding="utf-8") as f:
                        f.write(json.dumps(rec, ensure_ascii=False) + "\n")
                except Exception as e:
                    self._send(500, {"ok": False, "error": "log write failed: %s" % e})
                    return
        if not ok_sig:
            self._send(401, {"ok": False, "error": "bad signature"})
            return
        self._send(200, {"ok": True, "event": rec["event"]})


def main(argv=None):
    ap = argparse.ArgumentParser(description="qy-webhook-sink · 本地 webhook 接收器")
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8089)
    ap.add_argument("--log", default="", help="JSONL 落盘路径（追加）")
    ap.add_argument("--secret", default=os.environ.get("QY_WEBHOOK_SECRET", ""),
                    help="HMAC 校验密钥（与 serve.py --webhook-secret 一致；留空=不校验）")
    args = ap.parse_args(argv)
    STATE.update({"log": args.log, "secret": args.secret or ""})
    srv = ThreadingHTTPServer((args.host, args.port), Handler)
    print("[qy-webhook-sink] http://%s:%d/ log=%s secret=%s"
          % (args.host, args.port, args.log or "(none)", "on" if args.secret else "off"), flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    import sys
    sys.exit(main())
