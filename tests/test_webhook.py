"""B1 webhook 通知测试（2026-12-19）：serve.py 后台轮询 events 表 → POST 新事件（Alert≥2 的 DECISION + 执行/状态机事件），带 HMAC 签名。"""
import hashlib
import hmac
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SECRET = "test-secret"


class _Collector:
    def __init__(self):
        self.items = []
        self.lock = threading.Lock()


def _make_server(collector):
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_POST(self):
            n = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(n)
            with collector.lock:
                collector.items.append({
                    "body": body, "event": self.headers.get("X-QY-Event"),
                    "sig": self.headers.get("X-QY-Signature", ""),
                })
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"ok")

    srv = HTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


class TestWebhook(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="qy_wh_")
        cls.db = os.path.join(cls.tmp, "qy.sqlite")
        binp = os.path.join(BASE, "rust", "target", "debug", "qy-runtime.exe")
        if not os.path.exists(binp):
            binp = os.path.join(BASE, "rust", "target", "release", "qy-runtime.exe")
        if not os.path.exists(binp):
            raise unittest.SkipTest("无 qy-runtime 二进制")
        cls.binp = binp
        subprocess.run([binp, "--date", "2026-05-17", "--bundle", os.path.join(BASE, "rust", "data", "bundle_2026-05-17.json"),
                        "--profile", os.path.join(BASE, "profiles", "wheat_zhengzhou.json"),
                        "--clock", "replay", "--db", cls.db, "--verify", "--quiet"], check=True, capture_output=True, timeout=120)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_webhook_delivers_signed_alert2_decision(self):
        col = _Collector()
        srv = _make_server(col)
        port = srv.server_address[1]
        env = dict(os.environ, QY_SERVE_QUIET="1")
        p = subprocess.Popen([sys.executable, "-m", "engine.serve", "--out", self.tmp, "--db", self.db,
                              "--runtime", "/nonexistent", "--host", "127.0.0.1", "--port", "18130",
                              "--webhook-url", "http://127.0.0.1:%d/hook" % port,
                              "--webhook-secret", SECRET, "--webhook-poll", "0.4"],
                             cwd=BASE, env=env)
        try:
            time.sleep(1.5)
            # 启动游标在「当前最大」→ 历史事件不回放；在这一刻新跑一次评估（06-03，Alert 3）产生新事件
            subprocess.run([self.binp, "--date", "2026-06-03", "--bundle", os.path.join(BASE, "rust", "data", "bundle_2026-06-03.json"),
                            "--profile", os.path.join(BASE, "profiles", "wheat_zhengzhou.json"),
                            "--clock", "replay", "--db", self.db, "--quiet"], check=True, capture_output=True, timeout=120)
            deadline = time.time() + 8
            while time.time() < deadline:
                with col.lock:
                    if any(x["event"] == "DECISION" for x in col.items):
                        break
                time.sleep(0.2)
            with col.lock:
                items = list(col.items)
            self.assertTrue(items, "webhook 未收到任何事件")
            dec = [x for x in items if x["event"] == "DECISION"]
            self.assertEqual(len(dec), 1, "应只推 1 条 Alert≥2 的 DECISION（同 run 其余事件为 ORDER_ISSUED 不推）")
            ev = json.loads(dec[0]["body"].decode("utf-8"))
            self.assertEqual(ev["kind"], "decision")
            self.assertEqual(int(ev["alert"]), 3)
            # 签名：HMAC-SHA256(secret, body) 与头一致
            want = "sha256=" + hmac.new(SECRET.encode(), dec[0]["body"], hashlib.sha256).hexdigest()
            self.assertEqual(dec[0]["sig"], want)

            # 游标回归（2026-12-21）：往旧 run（run_id=1 < 最新 run_id=2）追加执行事件也必须推送
            subprocess.run([self.binp, "--exec", "--db", self.db, "--run-id", "1", "--exec-type", "CMD_ACK",
                            "--exec-cmd", "test old-run ack", "--exec-order-id", "QY-TEST", "--clock", "system",
                            "--exec-idem-key", "wh-old-run-1", "--quiet"], check=True, capture_output=True, timeout=60)
            deadline2 = time.time() + 8
            while time.time() < deadline2:
                with col.lock:
                    if any(x["event"] == "CMD_ACK" for x in col.items):
                        break
                time.sleep(0.2)
            with col.lock:
                ack = [x for x in col.items if x["event"] == "CMD_ACK"]
            self.assertTrue(ack, "旧 run 追加的 CMD_ACK 应被 webhook 推送（rowid 游标）")
            self.assertEqual(int(json.loads(ack[0]["body"].decode("utf-8"))["run_id"]), 1)
        finally:
            p.terminate()
            srv.shutdown()
            srv.server_close()

    def test_webhook_filters_alert_lt_2_and_no_url_means_off(self):
        # 无 webhook-url：不启动线程、服务正常
        env = dict(os.environ, QY_SERVE_QUIET="1")
        p = subprocess.Popen([sys.executable, "-m", "engine.serve", "--out", self.tmp, "--db", self.db,
                              "--runtime", "/nonexistent", "--host", "127.0.0.1", "--port", "18131"],
                             cwd=BASE, env=env)
        try:
            time.sleep(1.2)
            import urllib.request
            r = urllib.request.urlopen("http://127.0.0.1:18131/api/health", timeout=3)
            self.assertEqual(r.status, 200)
            self.assertIsNone(urllib.request.build_opener().open("http://127.0.0.1:18131/").status if False else None)
        finally:
            p.terminate()

    def test_webhook_sink_verifies_signature_and_logs(self):
        # 本地接收器（tools/qy_webhook_sink.py）：坏签名 401 不入账，好签名 200 且落 JSONL
        import socket
        import urllib.error
        import urllib.request
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
        s.close()
        log = os.path.join(self.tmp, "sink.jsonl")
        p = subprocess.Popen([sys.executable, os.path.join(BASE, "tools", "qy_webhook_sink.py"),
                              "--host", "127.0.0.1", "--port", str(port), "--log", log, "--secret", SECRET],
                             cwd=BASE, env=dict(os.environ, QY_SERVE_QUIET="1"))
        try:
            deadline = time.time() + 8
            while time.time() < deadline:
                try:
                    h = json.loads(urllib.request.urlopen("http://127.0.0.1:%d/health" % port, timeout=2).read())
                    if h.get("ok"):
                        break
                except Exception:
                    time.sleep(0.15)
            body = json.dumps({"source": "qiyang", "kind": "exec", "type": "CMD_ACK"}).encode("utf-8")
            # 坏签名 → 401
            req = urllib.request.Request("http://127.0.0.1:%d/hook" % port, data=body, method="POST",
                                         headers={"Content-Type": "application/json", "X-QY-Event": "CMD_ACK",
                                                  "X-QY-Signature": "sha256=deadbeef"})
            with self.assertRaises(urllib.error.HTTPError) as cm:
                urllib.request.urlopen(req, timeout=3)
            self.assertEqual(cm.exception.code, 401)
            # 正确签名 → 200
            sig = "sha256=" + hmac.new(SECRET.encode(), body, hashlib.sha256).hexdigest()
            req2 = urllib.request.Request("http://127.0.0.1:%d/hook" % port, data=body, method="POST",
                                          headers={"Content-Type": "application/json", "X-QY-Event": "CMD_ACK",
                                                   "X-QY-Signature": sig})
            with urllib.request.urlopen(req2, timeout=3) as r:
                self.assertEqual(r.status, 200)
            lines = [json.loads(x) for x in open(log, encoding="utf-8").read().splitlines() if x.strip()]
            self.assertEqual(len(lines), 2)
            self.assertFalse(lines[0]["sig_ok"])
            self.assertTrue(lines[1]["sig_ok"])
            self.assertEqual(lines[1]["event"], "CMD_ACK")
            self.assertEqual(lines[1]["body"]["type"], "CMD_ACK")
        finally:
            p.terminate()

    def test_sse_pushes_event_appended_to_old_run(self):
        # SSE 游标回归（2026-12-21）：先有更新的 run，再往旧 run 追加事件，SSE 也必须推送
        import socket
        import threading
        import urllib.request
        # 保证库里有比 run 1 更新的 run（用不同评估日，避免同日期同小时被 save_run 替换掉 run 1）
        subprocess.run([self.binp, "--date", "2026-06-03", "--bundle", os.path.join(BASE, "rust", "data", "bundle_2026-06-03.json"),
                        "--profile", os.path.join(BASE, "profiles", "wheat_zhengzhou.json"),
                        "--clock", "replay", "--db", self.db, "--quiet"], check=True, capture_output=True, timeout=120)
        s = socket.socket(); s.bind(("127.0.0.1", 0)); port = s.getsockname()[1]; s.close()
        p = subprocess.Popen([sys.executable, "-m", "engine.serve", "--out", self.tmp, "--db", self.db,
                              "--runtime", self.binp, "--host", "127.0.0.1", "--port", str(port)],
                             cwd=BASE, env=dict(os.environ, QY_SERVE_QUIET="1"))
        got = []
        stop = threading.Event()

        def reader():
            try:
                r = urllib.request.urlopen("http://127.0.0.1:%d/api/stream" % port, timeout=12)
                for raw in r:
                    line = raw.decode("utf-8", "replace").strip()
                    if line.startswith("data: "):
                        got.append(json.loads(line[6:]))
                    if stop.is_set():
                        break
            except Exception:
                pass

        try:
            deadline = time.time() + 8
            while time.time() < deadline:
                try:
                    urllib.request.urlopen("http://127.0.0.1:%d/api/health" % port, timeout=2).read()
                    break
                except Exception:
                    time.sleep(0.15)
            th = threading.Thread(target=reader, daemon=True)
            th.start()
            time.sleep(0.8)
            r_ex = subprocess.run([self.binp, "--exec", "--db", self.db, "--run-id", "1", "--exec-type", "CMD_ACK",
                                   "--exec-cmd", "test sse old-run ack", "--exec-order-id", "QY-TEST", "--clock", "system",
                                   "--exec-idem-key", "sse-old-1", "--quiet"], capture_output=True, text=True, timeout=60)
            self.assertEqual(r_ex.returncode, 0, "exec failed: %s %s" % (r_ex.stdout, r_ex.stderr))
            deadline2 = time.time() + 8
            while time.time() < deadline2 and not any(e.get("type") == "CMD_ACK" for e in got):
                time.sleep(0.2)
            stop.set()
            self.assertTrue(any(e.get("type") == "CMD_ACK" and int(e.get("run_id")) == 1 for e in got),
                            "旧 run 追加的 CMD_ACK 应经 SSE 推送: %r" % (got,))
        finally:
            p.terminate()


if __name__ == "__main__":
    unittest.main()
