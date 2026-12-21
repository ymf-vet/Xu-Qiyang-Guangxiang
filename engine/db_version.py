# -*- coding: utf-8 -*-
"""SQLite schema 版本接口（与 Rust `store::SCHEMA_VERSION` 对齐）。

用途：为版本升级预留统一读取/校验入口。
- Rust 在 `open()` 时把当前版本写入 `PRAGMA user_version`；
- 本模块只读地暴露版本，供 Python 侧工具、备份、升级脚本做兼容性检查。

设计约定：
- 版本 0 = 旧库（尚未打版本标记），Rust 打开时会自动升级到 v1（缺列补齐）；
- 版本号只标记“结构性 schema”，不参与任何哈希链计算，golden 不受影响；
- 库版本高于程序支持版本 = 拒绝（防止新库被旧程序降级破坏）。
"""
from __future__ import annotations

import sqlite3
from pathlib import Path

# 必须与 rust/src/store.rs::SCHEMA_VERSION 保持一致
SCHEMA_VERSION = 1


def read_version(db_path: str | Path) -> int:
    """只读打开数据库，返回 PRAGMA user_version（0 表示旧库/空库）。"""
    conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    try:
        row = conn.execute("PRAGMA user_version").fetchone()
        return int(row[0]) if row else 0
    finally:
        conn.close()


def check_compatible(db_path: str | Path, expected: int = SCHEMA_VERSION) -> dict:
    """校验库版本与程序期望版本是否兼容。

    返回 dict：
      compatible: bool   —— 可安全打开
      version: int       —— 库实际版本
      expected: int      —— 程序期望版本
      action: str        —— ok / upgrade-needed / downgrade-blocked
      message: str       —— 可展示给用户的说明
    """
    v = read_version(db_path)
    if v == 0:
        return {
            "compatible": True,
            "version": v,
            "expected": expected,
            "action": "upgrade-needed",
            "message": "旧库无版本标记，Rust 运行时打开时会自动升级到 v1（缺列补齐，不重建历史 run）",
        }
    if v < expected:
        return {
            "compatible": True,
            "version": v,
            "expected": expected,
            "action": "upgrade-needed",
            "message": f"库版本 v{v} 低于程序期望 v{expected}，打开时会自动迁移",
        }
    if v > expected:
        return {
            "compatible": False,
            "version": v,
            "expected": expected,
            "action": "downgrade-blocked",
            "message": f"库版本 v{v} 高于程序支持版本 v{expected}，请升级程序（不要降级库）",
        }
    return {
        "compatible": True,
        "version": v,
        "expected": expected,
        "action": "ok",
        "message": "版本匹配",
    }


if __name__ == "__main__":
    import argparse
    import json

    ap = argparse.ArgumentParser(description="读取/校验 SQLite schema 版本")
    ap.add_argument("db", help="sqlite 文件路径")
    ap.add_argument("--check", action="store_true", help="输出完整兼容性报告")
    a = ap.parse_args()
    if a.check:
        print(json.dumps(check_compatible(a.db), ensure_ascii=False, indent=2))
    else:
        print(read_version(a.db))
