"""SQLite schema 版本接口测试（版本升级预留）。"""
import os
import sqlite3
import sys
import tempfile
import unittest

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, BASE)

from engine import db_version as dv  # noqa: E402


class TestDbVersion(unittest.TestCase):
    def test_read_version_of_empty_and_marked_db(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "v.sqlite")
            c = sqlite3.connect(p)
            self.assertEqual(dv.read_version(p), 0)
            c.execute(f"PRAGMA user_version = {dv.SCHEMA_VERSION}")
            c.commit()
            c.close()
            self.assertEqual(dv.read_version(p), dv.SCHEMA_VERSION)

    def test_check_compatible_cases(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "v.sqlite")
            c = sqlite3.connect(p)
            # 旧库（v0）
            self.assertEqual(dv.check_compatible(p)["action"], "upgrade-needed")
            # 匹配
            c.execute(f"PRAGMA user_version = {dv.SCHEMA_VERSION}")
            c.commit()
            r = dv.check_compatible(p)
            self.assertTrue(r["compatible"])
            self.assertEqual(r["action"], "ok")
            # 高于程序版本 → 拒绝
            c.execute(f"PRAGMA user_version = {dv.SCHEMA_VERSION + 1}")
            c.commit()
            c.close()
            r = dv.check_compatible(p)
            self.assertFalse(r["compatible"])
            self.assertEqual(r["action"], "downgrade-blocked")


if __name__ == "__main__":
    unittest.main()
