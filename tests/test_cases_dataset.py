"""离线测试案例数据集（bench/cases/）的可用性与链校验测试。

覆盖：采集的真实气象缓存能被 qy-runtime 离线复现（多站点/多时区）+ 采集库哈希链可校验。
"""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CASES = os.path.join(BASE, "bench", "cases")


def _bin():
    for p in (os.path.join(BASE, "rust", "target", "debug", "qy-runtime.exe"),
              os.path.join(BASE, "rust", "target", "release", "qy-runtime.exe"),
              os.path.join(BASE, "rust", "target", "debug", "qy-runtime"),
              os.path.join(BASE, "rust", "target", "release", "qy-runtime")):
        if os.path.exists(p):
            return p
    return None


class TestCasesDataset(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.binp = _bin()
        if cls.binp is None:
            raise unittest.SkipTest("无 qy-runtime 二进制")
        if not os.path.isdir(CASES):
            raise unittest.SkipTest("无 bench/cases 数据集")

    def test_cases_layout_present(self):
        """数据集结构完整：5 个城市缓存 + 郑州 raw/raw-rt + 采集库。"""
        for c in ("beijing", "london", "frankfurt", "kolkata", "wellington"):
            d = os.path.join(CASES, "cities", c)
            self.assertTrue(os.path.isdir(d), "缺城市缓存 " + c)
            self.assertTrue(any(f.endswith(".json") for f in os.listdir(d)), "城市缓存为空 " + c)
        for sub in ("zhengzhou/raw", "zhengzhou/raw-rt"):
            self.assertTrue(os.path.isdir(os.path.join(CASES, sub)), "缺 " + sub)
        self.assertTrue(os.path.exists(os.path.join(CASES, "db", "beijing.sqlite")))

    def test_offline_city_reproducible(self):
        """用采集的北京缓存离线复现一次评估（--clock system，不联网）。"""
        tmp = tempfile.mkdtemp(prefix="qy_cases_")
        try:
            r = subprocess.run(
                [self.binp, "--profile", os.path.join(BASE, "profiles", "cities", "beijing.json"),
                 "--fetch", "--realtime", "--no-watermark", "--date", "2026-12-21", "--days", "7",
                 "--clock", "system", "--verify",
                 "--cache-dir", os.path.join(CASES, "cities", "beijing"),
                 "--db", os.path.join(tmp, "bj.sqlite"), "--out", os.path.join(tmp, "out")],
                capture_output=True, text=True, timeout=120)
            self.assertEqual(r.returncode, 0, r.stderr)
            v = subprocess.run([self.binp, "--verify-only", "--db", os.path.join(tmp, "bj.sqlite")],
                               capture_output=True, text=True, timeout=60)
            self.assertEqual(v.returncode, 0, v.stderr)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_collected_db_chain_verifies(self):
        """采集的运行库（beijing.sqlite）哈希链校验通过。"""
        r = subprocess.run([self.binp, "--verify-only", "--db", os.path.join(CASES, "db", "beijing.sqlite")],
                           capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
