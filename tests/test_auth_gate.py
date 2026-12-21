"""W1 可选 Basic 认证测试（2026-12-19）：serve.py --auth 未配置=开放；配置后无凭据 401、带正确凭据 200。"""
import base64
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


class TestAuthGate(unittest.TestCase):
    def _start(self, port, auth):
        out = tempfile.mkdtemp()
        with open(os.path.join(out, "index.html"), "w", encoding="utf-8") as f:
            f.write("<h1>ok</h1>")
        env = dict(os.environ, QY_SERVE_QUIET="1")
        cmd = [sys.executable, "-m", "engine.serve", "--out", out, "--db", os.path.join(out, "none.sqlite"),
               "--runtime", "/nonexistent", "--host", "127.0.0.1", "--port", str(port)]
        if auth:
            cmd += ["--auth", auth]
        p = subprocess.Popen(cmd, cwd=BASE, env=env)
        time.sleep(1.5)
        return p, out

    def _get(self, port, auth=None):
        req = urllib.request.Request("http://127.0.0.1:%d/" % port)
        if auth:
            req.add_header("Authorization", "Basic " + base64.b64encode(auth.encode()).decode())
        try:
            r = urllib.request.urlopen(req, timeout=3)
            return r.status
        except urllib.error.HTTPError as e:
            return e.code

    def test_open_when_no_auth(self):
        p, out = self._start(18101, "")
        try:
            self.assertEqual(self._get(18101), 200)
        finally:
            p.terminate(); shutil.rmtree(out, ignore_errors=True)

    def test_401_and_200_with_auth(self):
        p, out = self._start(18102, "admin:pw123")
        try:
            self.assertEqual(self._get(18102), 401)
            self.assertEqual(self._get(18102, "admin:pw123"), 200)
            self.assertEqual(self._get(18102, "admin:wrong"), 401)
        finally:
            p.terminate(); shutil.rmtree(out, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
