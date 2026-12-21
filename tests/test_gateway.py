"""执行闭包网关 P0 干跑测试（2026-12-20，06 方案 §5 P0）。

起真实 serve.py（真实 qy-runtime 二进制 + 临时 SQLite）→ 确认白名单动作 → qy_gateway.py 干跑推进
CONFIRMED → SCHEDULED → RUNNING → EXECUTED → VERIFYING → CLOSED；全部 ACTUATOR_* 在 record-only 下被门控拒绝（转 RECEIPT）；
幂等重跑不重复写链；非白名单动作（C05 需求声明 / M01）不被动；链校验通过。
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _bin():
    for rel in (("debug",), ("release",)):
        p = os.path.join(BASE, "rust", "target", rel[0], "qy-runtime.exe" if os.name == "nt" else "qy-runtime")
        if os.path.exists(p):
            return p
    return None


def _post(api, path, body):
    req = urllib.request.Request(api + path, data=json.dumps(body).encode("utf-8"),
                                 headers={"Content-Type": "application/json"}, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode("utf-8") or "{}")


def _get(api, path):
    with urllib.request.urlopen(api + path, timeout=30) as r:
        return json.loads(r.read().decode("utf-8"))


class TestGatewayP0(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        binp = _bin()
        if binp is None:
            raise unittest.SkipTest("无 qy-runtime 二进制")
        cls.tmp = tempfile.mkdtemp(prefix="qy_gw_")
        cls.db = os.path.join(cls.tmp, "qy.sqlite")
        cls.out = os.path.join(cls.tmp, "out")
        subprocess.run([binp, "--date", "2026-06-03", "--bundle", os.path.join(BASE, "rust", "data", "bundle_2026-06-03.json"),
                        "--profile", os.path.join(BASE, "profiles", "wheat_zhengzhou.json"),
                        "--clock", "replay", "--db", cls.db, "--out", cls.out, "--verify", "--quiet"],
                       check=True, capture_output=True, timeout=120)
        cls.binp = binp
        env = dict(os.environ, QY_SERVE_QUIET="1")
        cls.srv = subprocess.Popen([sys.executable, "-m", "engine.serve", "--out", cls.out, "--db", cls.db,
                                    "--runtime", binp, "--host", "127.0.0.1", "--port", "18201"],
                                   cwd=BASE, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        cls.api = "http://127.0.0.1:18201"
        deadline = time.time() + 10
        while time.time() < deadline:
            try:
                _get(cls.api, "/api/health")
                break
            except Exception:
                time.sleep(0.2)

    @classmethod
    def tearDownClass(cls):
        try:
            cls.srv.terminate()
        except Exception:
            pass
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def _events(self, run_id="1"):
        conn = __import__("sqlite3").connect(self.db)
        try:
            cur = conn.execute("SELECT seq, type, payload_json FROM events WHERE run_id=? ORDER BY seq", (int(run_id),))
            return [{"seq": r[0], "type": r[1], "payload": json.loads(r[2] or "{}")} for r in cur.fetchall()]
        finally:
            conn.close()

    def test_1_action_states_lists_draft_actions(self):
        j = _get(self.api, "/api/action-states?run_id=1")
        codes = {a["code"]: a for a in j["action_states"]}
        self.assertIn("GX-ACT-T08", codes)
        self.assertEqual(codes["GX-ACT-T08"]["state"], "DRAFT")
        self.assertEqual(codes["GX-ACT-T08"].get("kind"), "field")
        # A1 宋术闸门（2026-12-21）：06-03 CONTAIN 局部止损 → 投入品需求声明 C05 被抑制，不在动作清单里
        self.assertNotIn("GX-ACT-C05", codes)
        self.assertEqual(j["source"], "decision+events-replay")

    def test_2_gateway_dry_run_full_chain_and_idempotent(self):
        # 只确认白名单里的 T08（A1 后 06-03 已无 C05 需求声明）
        st, r = _post(self.api, "/api/action", {"run_id": "1", "action": "CONFIRMED", "action_code": "GX-ACT-T08", "idem_key": "t-conf-1"})
        self.assertEqual(st, 200, r)

        log = os.path.join(self.tmp, "gw.jsonl")
        r = subprocess.run([sys.executable, os.path.join(BASE, "tools", "qy_gateway.py"), "--api", self.api,
                            "--run-id", "1", "--once", "--log", log],
                           cwd=BASE, capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("GX-ACT-T08", r.stdout)
        self.assertIn("CLOSED", r.stdout)

        j = _get(self.api, "/api/action-states?run_id=1")
        codes = {a["code"]: a["state"] for a in j["action_states"]}
        self.assertEqual(codes["GX-ACT-T08"], "CLOSED")
        self.assertEqual(codes["GX-ACT-L01"], "DRAFT")

        evs = self._events("1")
        types = [e["type"] for e in evs]
        for t in ("ACTION_SCHEDULED", "ACTION_RUNNING", "ACTION_EXECUTED", "ACTION_VERIFYING", "ACTION_CLOSED"):
            self.assertIn(t, types, types)
        # record-only 干跑：ACTUATOR_* 被门控拒 → 链上出现 RECEIPT + gate.decision=BLOCKED
        receipts = [e for e in evs if e["type"] == "RECEIPT" and (e["payload"].get("gate") or {}).get("decision") == "BLOCKED"]
        self.assertTrue(receipts, "应至少有一条被门控拒绝的 ACTUATOR 事件（转 RECEIPT/BLOCKED）")
        self.assertNotIn("ACTUATOR_ON", types, "record-only 不应有放行的 ACTUATOR_ON")
        self.assertNotIn("ACTUATOR_OFF", types)

        # 幂等重跑：动作已 CLOSED 不在 CONFIRMED 列表 → 无新事件
        n_before = len(evs)
        r2 = subprocess.run([sys.executable, os.path.join(BASE, "tools", "qy_gateway.py"), "--api", self.api,
                             "--run-id", "1", "--once", "--log", log],
                            cwd=BASE, capture_output=True, text=True, timeout=120)
        self.assertEqual(r2.returncode, 0, r2.stderr)
        self.assertEqual(len(self._events("1")), n_before, "重跑不应追加事件")

        # 链校验仍通过
        v = subprocess.run([self.binp, "--verify-only", "--db", self.db, "--run-id", "1"], capture_output=True, text=True, timeout=60)
        self.assertEqual(v.returncode, 0, v.stdout + v.stderr)
        self.assertIn("哈希链完整", v.stdout)

    def test_3_gateway_supports_basic_auth(self):
        # serve 开 --auth 后：网关不带 --auth 失败；带 --auth 正常扫完退出 0
        import base64
        env = dict(os.environ, QY_SERVE_QUIET="1")
        srv = subprocess.Popen([sys.executable, "-m", "engine.serve", "--out", self.out, "--db", self.db,
                                "--runtime", self.binp, "--host", "127.0.0.1", "--port", "18202",
                                "--auth", "u:p"], cwd=BASE, env=env,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            deadline = time.time() + 10
            while time.time() < deadline:
                try:
                    req = urllib.request.Request("http://127.0.0.1:18202/api/health",
                                                 headers={"Authorization": "Basic " + base64.b64encode(b"u:p").decode()})
                    urllib.request.urlopen(req, timeout=2).read()
                    break
                except Exception:
                    time.sleep(0.2)
            r_bad = subprocess.run([sys.executable, os.path.join(BASE, "tools", "qy_gateway.py"),
                                    "--api", "http://127.0.0.1:18202", "--run-id", "1", "--once"],
                                   cwd=BASE, capture_output=True, text=True, timeout=60)
            self.assertNotEqual(r_bad.returncode, 0, "无认证应失败")
            r_ok = subprocess.run([sys.executable, os.path.join(BASE, "tools", "qy_gateway.py"),
                                   "--api", "http://127.0.0.1:18202", "--run-id", "1", "--once", "--auth", "u:p"],
                                  cwd=BASE, capture_output=True, text=True, timeout=60)
            self.assertEqual(r_ok.returncode, 0, r_ok.stdout + r_ok.stderr)
        finally:
            srv.terminate()


if __name__ == "__main__":
    unittest.main()
