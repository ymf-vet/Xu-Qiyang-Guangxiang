"""SQLite 备份/导出测试（2026-12-19）：本地 backup + 链校验 + sha256 + serve.py /api/backup 下载。"""
import base64
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, BASE)

from engine import backup as bk  # noqa: E402


class TestBackup(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # 用随包 golden 重新生成一个小 sqlite（不依赖本机残留库）
        cls.tmp = tempfile.mkdtemp(prefix="qy_bk_")
        cls.db = os.path.join(cls.tmp, "qy.sqlite")
        binp = os.path.join(BASE, "rust", "target", "debug", "qy-runtime.exe")
        if not os.path.exists(binp):
            binp = os.path.join(BASE, "rust", "target", "release", "qy-runtime.exe")
        if not os.path.exists(binp):
            raise unittest.SkipTest("无 qy-runtime 二进制")
        bundle = os.path.join(BASE, "rust", "data", "bundle_2026-06-03.json")
        prof = os.path.join(BASE, "profiles", "wheat_zhengzhou.json")
        subprocess.run([binp, "--date", "2026-06-03", "--bundle", bundle, "--profile", prof,
                        "--clock", "replay", "--db", cls.db, "--verify", "--quiet"],
                       check=True, capture_output=True, timeout=120)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_backup_and_verify(self):
        out = os.path.join(self.tmp, "backups")
        meta = bk.make_backup(self.db, out, note="unit")
        self.assertTrue(meta["verified"]["ok"])
        self.assertEqual(meta["verified"]["counts"]["runs"], 1)
        self.assertTrue(os.path.exists(os.path.join(out, meta["file"])))
        self.assertEqual(meta["sha256"], bk.sha256_file(os.path.join(out, meta["file"])))
        # sha256 侧车文件与独立计算一致
        side = open(os.path.join(out, meta["file"].replace(".sqlite", ".sha256")), encoding="utf-8").read()
        self.assertIn(meta["sha256"], side)

    def test_tamper_detected_after_backup(self):
        out = os.path.join(self.tmp, "backups2")
        meta = bk.make_backup(self.db, out, note="tamper")
        p = os.path.join(out, meta["file"])
        # 篡改一条事件的 payload_json → 校验必须失败
        c = sqlite3.connect(p)
        c.execute("UPDATE events SET payload_json='{\"tampered\":true}' WHERE seq=1")
        c.commit(); c.close()
        v = bk.verify_sqlite(p)
        self.assertFalse(v["ok"])
        self.assertTrue(any(not r["ok"] for r in v["runs"]))

    def test_signed_run_verifies_across_languages(self):
        """回归：Rust 签名 run 的 event_hash 排除 hash+signature，Python 必须能校验通过。
        历史 bug：Python 只排除 hash，导致签名 run 校验报 hash mismatch（seq 1）。"""
        binp = os.path.join(BASE, "rust", "target", "debug", "qy-runtime.exe")
        if not os.path.exists(binp):
            binp = os.path.join(BASE, "rust", "target", "release", "qy-runtime.exe")
        if not os.path.exists(binp):
            raise unittest.SkipTest("无 qy-runtime 二进制")
        db = os.path.join(self.tmp, "qy_signed.sqlite")
        bundle = os.path.join(BASE, "rust", "data", "bundle_2026-06-03.json")
        prof = os.path.join(BASE, "profiles", "wheat_zhengzhou.json")
        r = subprocess.run([binp, "--date", "2026-06-03", "--bundle", bundle, "--profile", prof,
                            "--clock", "replay", "--db", db, "--sign-key", "TESTKEY", "--quiet"],
                           capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        v = bk.verify_sqlite(db)
        self.assertTrue(v["ok"], v)
        self.assertTrue(all(run["ok"] for run in v["runs"]), v)

    def test_event_hash_excludes_signature_field(self):
        """回归：event_hash 必须排除 hash 与 signature 两个字段（与 Rust event_body 同口径）。"""
        from engine.audit import event_hash
        base = {"seq": 1, "type": "decision", "payload_json": "{}"}
        a = dict(base, hash="aaa", signature="sig-1")
        b = dict(base, hash="bbb", signature="sig-2")
        self.assertEqual(event_hash(a), event_hash(b))

    def test_prune_keeps_latest_n(self):
        out = os.path.join(self.tmp, "backups_prune")
        os.makedirs(out, exist_ok=True)
        # 造 5 份假命名备份（只需 host 文件 + 侧车）
        names = ["qy_backup_2026010%dT000000Z" % i for i in range(1, 6)]
        for n in names:
            open(os.path.join(out, n + ".sqlite"), "wb").write(b"x")
            open(os.path.join(out, n + ".sha256"), "w", encoding="utf-8").write("x  %s.sqlite\n" % n)
            open(os.path.join(out, n + ".meta.json"), "w", encoding="utf-8").write("{}")
        res = bk.prune_backups(2, out)
        self.assertEqual(len(res["kept"]), 2)
        self.assertEqual(len(res["removed"]), 3)
        left = sorted(os.listdir(out))
        self.assertEqual(len(left), 6)  # 2 份 × 三件套
        self.assertTrue(all("20260105" in f or "20260104" in f for f in left))
        # keep<=0 不删
        res2 = bk.prune_backups(0, out)
        self.assertEqual(len(res2["removed"]), 0)

    def test_non_sqlite_rejected(self):
        bad = os.path.join(self.tmp, "not.sqlite")
        open(bad, "wb").write(b"not a database")
        with self.assertRaises(Exception):
            bk.make_backup(bad, os.path.join(self.tmp, "b3"), note="bad")

    def test_api_backup_json_and_download(self):
        out = os.path.join(self.tmp, "out_html")
        os.makedirs(out, exist_ok=True)
        open(os.path.join(out, "index.html"), "w", encoding="utf-8").write("<h1>ok</h1>")
        env = dict(os.environ, QY_SERVE_QUIET="1")
        p = subprocess.Popen([sys.executable, "-m", "engine.serve", "--out", out, "--db", self.db,
                              "--runtime", "/nonexistent", "--host", "127.0.0.1", "--port", "18120"],
                             cwd=BASE, env=env)
        try:
            time.sleep(1.5)
            j = json.loads(urllib.request.urlopen("http://127.0.0.1:18120/api/backup", timeout=5).read().decode())
            self.assertTrue(j["ok"])
            self.assertEqual(j["verified"]["counts"]["runs"], 1)
            r = urllib.request.urlopen("http://127.0.0.1:18120/api/backup?download=1", timeout=10)
            data = r.read()
            self.assertIn("attachment", r.headers.get("Content-Disposition", ""))
            self.assertEqual(hashlib.sha256(data).hexdigest(), r.headers.get("X-QY-Sha256"))
            # 下载到本地后本地校验必须通过
            dl = os.path.join(self.tmp, "downloaded.sqlite")
            open(dl, "wb").write(data)
            self.assertTrue(bk.verify_sqlite(dl)["ok"])
        finally:
            p.terminate()


if __name__ == "__main__":
    unittest.main()


class TestBenchSummary(unittest.TestCase):
    """B5：bench_summary 工具（合成轮次）。"""

    def test_summary_markdown_and_json(self):
        import subprocess as sp
        import tempfile as tf
        d = tf.mkdtemp(prefix="qy_bs_")
        try:
            r1 = os.path.join(d, "20261218T040000Z"); r2 = os.path.join(d, "20261218T050000Z")
            for rd, ok, fail in ((r1, 2, 1), (r2, 3, 0)):
                os.makedirs(rd, exist_ok=True)
                lines = ["city\tname\tstatus\texit\tdur_s\talert\tgxi\tsnapshot_hash\tdecision_hash\thead_hash\tsite_time\tnote"]
                if fail:
                    lines.append("dalian\t大连\tFAIL\t124\t60\t-\t-\t-\t-\t-\t-\ttimeout>60s")
                lines.append("beijing\t北京\tOK\t0\t1\t2\t0.7625\ta\tb\tc\t2026-12-18T12:00\t")
                lines.append("zhengzhou\t郑州\tOK\t0\t2\t0\t0.95\ta\tb\tc\t2026-12-18T12:00\t")
                lines.append("ROUND\t%s\tok=%d\tfail=%d\telapsed_s=5" % (os.path.basename(rd), ok, fail))
                with open(os.path.join(rd, "summary.tsv"), "w", encoding="utf-8") as f:
                    f.write("\n".join(lines) + "\n")
            tool = os.path.join(BASE, "tools", "bench_summary.py")
            r = sp.run([sys.executable, tool, "--dir", d, "--json"], capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 0, r.stderr)
            s = json.loads(r.stdout)
            self.assertEqual(s["rounds"], 2)
            self.assertEqual(s["total_ok"], 5)
            self.assertEqual(s["total_fail"], 1)
            by = {c["city_id"]: c for c in s["cities"]}
            self.assertEqual(by["dalian"]["fail"], 1)
            self.assertEqual(by["dalian"]["success_rate"], 0.0)
            self.assertAlmostEqual(by["beijing"]["avg_gxi"], 0.7625)
            self.assertEqual(by["zhengzhou"]["alert_last"], 0)
            r2 = sp.run([sys.executable, tool, "--dir", d], capture_output=True, text=True, timeout=30)
            self.assertIn("bench 连测汇总", r2.stdout)
            self.assertIn("大连", r2.stdout)
            self.assertIn("FAIL **1**", r2.stdout)
        finally:
            shutil.rmtree(d, ignore_errors=True)
