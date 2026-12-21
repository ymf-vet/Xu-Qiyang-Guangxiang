# -*- coding: utf-8 -*-
"""SQLite 备份/导出到本地（2026-12-19）。

场景：生产库在远端服务器（默认 /var/lib/qiyang-runtime/qy.sqlite），要拉回本地留档 / 迁移 / 离线复核。
不依赖外部工具；只用 Python 标准库（sqlite3 的在线 backup API，对在线库加只读锁，可边跑边备）。

用法（本地）：
    python -m engine.backup --fetch                          # 从已配置的服务器拉最新 qy.sqlite 备份到 backups/ 并校验
    python -m engine.backup --from-file path/to/qy.sqlite    # 备份本地一个 sqlite 文件（online backup + 校验）
    python -m engine.backup --fetch --encrypt --passphrase X # 额外产出一份 gpg 对称加密的 .gz.gpg（可选）
    python -m engine.backup --fetch --keep 7                 # 拉取后只保留最近 7 份（自动清理更旧的三件套）
    python -m engine.backup --prune 7                        # 只清理：保留最近 7 份
    python -m engine.backup --list                           # 列出 backups/ 里已有的备份与校验结果

服务器端（Web 页面上的「备份」按钮）：
    GET /api/backup?download=1   → 在线 backup 到临时文件 + 校验 + 以附件返回（Content-Disposition: attachment）
    GET /api/backup              → JSON 元信息（大小 / 各表行数 / 每 run 链校验结果 / sha256）

校验口径（与 Rust `qy-runtime --verify-only` 一致，独立实现，不 import engine.pipeline）：
  - 每个 run：事件 seq 连续、prev_hash 首条 = 64 个 0、prev_hash 衔接、event_hash 可复算、末条 hash == runs.head_hash、事件数 == runs.event_count；
  - 表存在性：runs / events / action_states。
输出：备份文件名 `qy_backup_<UTC时间>.sqlite` + 同名 `.sha256` + `.meta.json`（行数、各 run 校验、sha256）。
"""
import argparse
import datetime as dt
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_BACKUP_DIR = ROOT / "backups"
GENESIS = "0" * 64

# 与 engine/audit.py 同口径（避免 import engine.pipeline 的重依赖；两处都保持 canonical_json 一致）
def _canonical_json(obj):
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"), default=str)


def _event_hash(ev):
    return hashlib.sha256(_canonical_json({k: v for k, v in ev.items() if k not in ("hash", "signature")}).encode("utf-8")).hexdigest()


def _load_event(row):
    ev = {
        "event_id": row["event_id"], "seq": row["seq"], "type": row["type"],
        "t_utc": row["t_utc"], "t_mono_ns": row["t_mono_ns"],
        "clock_source": row["clock_source"], "clock_quality": row["clock_quality"],
        "parent_id": row["parent_id"], "payload": json.loads(row["payload_json"]),
        "payload_hash": row["payload_hash"], "refs": json.loads(row["refs_json"]),
        "prev_hash": row["prev_hash"], "hash": row["hash"],
    }
    if row["signature"]:
        ev["signature"] = row["signature"]
    if row["idempotency_key"]:
        ev["idempotency_key"] = row["idempotency_key"]
    return ev


def verify_sqlite(db_path):
    """只读打开 SQLite → 逐 run 校验哈希链 → 返回 {ok, runs:[{run_id, ok, events, reason}], counts, size}。"""
    uri = "file:%s?mode=ro" % db_path
    conn = sqlite3.connect(uri, uri=True, timeout=5)
    conn.row_factory = sqlite3.Row
    out = {"ok": True, "runs": [], "counts": {}, "errors": []}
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
            evs = [_load_event(e) for e in conn.execute("SELECT * FROM events WHERE run_id=? ORDER BY seq", (rid,)).fetchall()]
            prev = GENESIS
            reason = ""
            ok = True
            if len(evs) != exp_n:
                ok, reason = False, "event_count %d != %d" % (len(evs), exp_n)
            for i, ev in enumerate(evs, 1):
                if not ok:
                    break
                if ev.get("seq") != i:
                    ok, reason = False, "seq %s != %d" % (ev.get("seq"), i)
                elif ev.get("prev_hash") != prev:
                    ok, reason = False, "prev_hash break at seq %d" % i
                elif ev.get("hash") != _event_hash(ev):
                    ok, reason = False, "hash mismatch at seq %d" % i
                else:
                    prev = ev["hash"]
            if ok and prev != exp_head:
                ok, reason = False, "head_hash mismatch"
            out["runs"].append({"run_id": rid, "ok": ok, "events": len(evs), "reason": reason or "OK"})
            if not ok:
                out["ok"] = False
    finally:
        conn.close()
    out["size"] = os.path.getsize(db_path) if os.path.exists(db_path) else 0
    return out


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def online_backup(src, dst):
    """SQLite 在线备份（backup API）：对在线库安全，不中断写入。"""
    src_conn = sqlite3.connect(src, timeout=10)
    try:
        dst_conn = sqlite3.connect(dst)
        try:
            src_conn.backup(dst_conn)
        finally:
            dst_conn.close()
    finally:
        src_conn.close()


def _utc_stamp():
    return dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")


def make_backup(src, backup_dir=None, note="", encrypt=False, passphrase="", keep=0):
    """备份一个 sqlite 文件 → backups/qy_backup_<stamp>.sqlite（+ .sha256 + .meta.json）。返回元信息。"""
    src = str(src)
    if not os.path.exists(src):
        raise FileNotFoundError("sqlite 不存在: %s" % src)
    bdir = Path(backup_dir) if backup_dir else DEFAULT_BACKUP_DIR
    bdir.mkdir(parents=True, exist_ok=True)
    stamp = _utc_stamp()
    name = "qy_backup_%s" % stamp
    dst = bdir / (name + ".sqlite")
    n = 1
    while dst.exists():
        n += 1
        dst = bdir / ("%s_%d.sqlite" % (name, n))
    # 先落临时文件再原子改名，避免半成品被当备份
    tmp = bdir / (dst.name + ".part")
    online_backup(src, str(tmp))
    tmp.replace(dst)
    v = verify_sqlite(str(dst))
    digest = sha256_file(str(dst))
    meta = {
        "file": dst.name, "bytes": dst.stat().st_size, "sha256": digest,
        "created_utc": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "source": src, "note": note, "verified": v,
    }
    (bdir / (dst.stem + ".sha256")).write_text("%s  %s\n" % (digest, dst.name), encoding="utf-8")
    (bdir / (dst.stem + ".meta.json")).write_text(json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
    if keep and keep > 0:
        meta["pruned"] = prune_backups(keep, bdir)
    if encrypt and passphrase:
        try:
            gz = bdir / (dst.name + ".gz")
            import gzip
            with open(str(dst), "rb") as fi, gzip.open(str(gz), "wb") as fo:
                shutil.copyfileobj(fi, fo)
            gpg = bdir / (gz.name + ".gpg")
            subprocess.run(["gpg", "--batch", "--yes", "--symmetric", "--cipher-algo", "AES256",
                            "--passphrase", passphrase, "--output", str(gpg), str(gz)],
                           check=True, capture_output=True)
            os.remove(str(gz))
            meta["encrypted"] = gpg.name
            (bdir / (dst.stem + ".meta.json")).write_text(json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
        except Exception as e:
            meta["encrypt_error"] = str(e)
    return meta


def list_backups(backup_dir=None):
    bdir = Path(backup_dir) if backup_dir else DEFAULT_BACKUP_DIR
    if not bdir.exists():
        return []
    rows = []
    for f in sorted(bdir.glob("qy_backup_*.sqlite"), reverse=True):
        digest = sha256_file(str(f)) if f.exists() else ""
        v = verify_sqlite(str(f)) if f.exists() else {"ok": False}
        rows.append({"file": f.name, "bytes": f.stat().st_size, "sha256": digest,
                     "ok": v.get("ok"), "runs": len(v.get("runs", [])), "counts": v.get("counts", {})})
    return rows


def prune_backups(keep=10, backup_dir=None):
    """保留最近 keep 份备份（按文件名时间戳倒序），删除更旧的 .sqlite 及其 .sha256 / .meta.json。
    返回 {"kept": [...], "removed": [...]}。keep<=0 表示不删。"""
    bdir = Path(backup_dir) if backup_dir else DEFAULT_BACKUP_DIR
    if not bdir.exists():
        return {"kept": [], "removed": []}
    files = sorted(bdir.glob("qy_backup_*.sqlite"), reverse=True)
    kept = [f.name for f in files[:keep]] if keep and keep > 0 else [f.name for f in files]
    removed = []
    if keep and keep > 0:
        for f in files[keep:]:
            removed.append(f.name)
            for ext in (".sqlite", ".sha256", ".meta.json", ".sqlite.gz.gpg"):
                try:
                    if ext == ".sqlite":
                        os.remove(str(f))
                    else:
                        side = bdir / (f.stem + ext)
                        if side.exists():
                            os.remove(str(side))
                except Exception:
                    pass
    return {"kept": kept, "removed": removed}


def fetch_from_server(host, user, remote_db, backup_dir=None, port=22, ssh_key="", remote_bin="/opt/qiyang-runtime/bin/qy-runtime", keep=0):
    """从服务器拉取 sqlite 的正确方式：优先远端 `qy-runtime --backup-db`（rusqlite 在线 backup，对运行中的库安全），
    再 scp 回本地并本地复验（sha256 + 逐 run 哈希链）。远端无新二进制时退回 sqlite3 CLI `.backup` / 直接 cp。

    不能直接 scp 正在写的 SQLite（可能拿到不一致快照），所以必须先远端做在线备份。
    """
    stamp = _utc_stamp()
    bdir = Path(backup_dir) if backup_dir else DEFAULT_BACKUP_DIR
    bdir.mkdir(parents=True, exist_ok=True)
    remote_tmp = "/tmp/qy_backup_%s.sqlite" % stamp
    key_args = ["-i", ssh_key] if ssh_key else []
    # 用 ssh 配置别名（~/.ssh/config 的 Host 别名）时不加 user@ 前缀（别名自己带 User）；
    # 传 IP/域名时才用 user@host。判断依据：IP/域名含点或冒号，别名不含。
    _looks_like_address = ("." in host) or (":" in host)
    target = host if ("@" in host or not _looks_like_address) else (user + "@" + host)
    if "@" in host:
        target = host
    ssh_base = ["ssh", "-p", str(port), "-o", "ConnectTimeout=20", "-q"] + key_args

    def _sh(cmd: str, timeout: int = 120):
        return subprocess.run(ssh_base + [target, cmd], capture_output=True, text=True, timeout=timeout)

    # 1) 首选：远端 qy-runtime --backup-db（在线 backup + 校验）
    r = _sh("%s --backup-db %s --db %s --backup-note %s" % (remote_bin, remote_tmp, remote_db, stamp))
    mode = "qy-runtime"
    if r.returncode != 0 or ("\"ok\": true" not in (r.stdout or "")):
        # 2) 退路：sqlite3 CLI .backup
        r2 = _sh("sqlite3 %s \".backup '%s'\"" % (remote_db, remote_tmp))
        mode = "sqlite3-cli"
        if r2.returncode != 0:
            # 3) 最后退路：直接 cp（不停写时可能不一致，仅作兜底）
            r3 = _sh("cp -f %s %s" % (remote_db, remote_tmp))
            mode = "cp"
            if r3.returncode != 0:
                raise RuntimeError("远端在线备份失败: %s" % ((r.stderr or r.stdout or r3.stderr or "")[-300:]))
    src_local = tempfile.mktemp(suffix=".sqlite")
    try:
        r4 = subprocess.run(["scp", "-P", str(port), "-o", "ConnectTimeout=20", "-q"] + key_args +
                            [target + ":" + remote_tmp, src_local], capture_output=True, text=True, timeout=180)
        if r4.returncode != 0:
            raise RuntimeError("scp 拉取失败: %s" % (r4.stderr or r4.stdout)[-300:])
        meta = make_backup(src_local, bdir, note="fetched from %s:%s (%s)" % (host, remote_db, mode), keep=keep)
        return meta
    finally:
        try:
            os.remove(src_local)
        except Exception:
            pass
        try:
            _sh("rm -f " + remote_tmp, timeout=30)
        except Exception:
            pass


def main(argv=None):
    ap = argparse.ArgumentParser(description="SQLite 备份/导出到本地（在线 backup + 哈希链校验 + sha256）")
    ap.add_argument("--from-file", default="", help="要备份的本地 sqlite（如 /var/lib/qiyang-runtime/qy.sqlite）")
    ap.add_argument("--fetch", action="store_true", help="从服务器拉取：需要 --host/--remote-db（用户名默认 root）")
    ap.add_argument("--host", default="qiyang-server", help="远端主机：ssh 别名或 IP/域名")
    ap.add_argument("--user", default="root")
    ap.add_argument("--port", type=int, default=22)
    ap.add_argument("--ssh-key", default="", help="ssh 私钥路径（可选）")
    ap.add_argument("--remote-db", default="/var/lib/qiyang-runtime/qy.sqlite")
    ap.add_argument("--to", default="", help="备份目录（默认 backups/）")
    ap.add_argument("--note", default="")
    ap.add_argument("--encrypt", action="store_true", help="额外 gpg 对称加密 .gz.gpg（需本机 gpg）")
    ap.add_argument("--passphrase", default="", help="--encrypt 的口令")
    ap.add_argument("--keep", type=int, default=0, help="备份后只保留最近 N 份（默认 0=不清理）")
    ap.add_argument("--prune", type=int, default=0, help="只清理：保留最近 N 份后退出")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--verify", default="", help="只校验某个文件（不备份）")
    a = ap.parse_args(argv)
    if a.prune:
        res = prune_backups(a.prune, a.to or None)
        print(json.dumps(res, ensure_ascii=False, indent=2))
        return 0
    if a.list:
        rows = list_backups(a.to or None)
        if not rows:
            print("(backups/ 里暂无备份)")
        for r in rows:
            print("%s  %8d B  runs=%s  ok=%s  sha256=%s" % (r["file"], r["bytes"], r["runs"], r["ok"], (r["sha256"] or "")[:16]))
        return 0
    if a.verify:
        v = verify_sqlite(a.verify)
        print(json.dumps(v, ensure_ascii=False, indent=2))
        return 0 if v.get("ok") else 1
    try:
        if a.fetch:
            meta = fetch_from_server(a.host, a.user, a.remote_db, a.to or None, a.port, a.ssh_key, keep=a.keep)
        elif a.from_file:
            meta = make_backup(a.from_file, a.to or None, a.note, a.encrypt, a.passphrase, keep=a.keep)
        else:
            ap.error("需要 --from-file 或 --fetch（或 --list/--verify）")
            return 2
    except Exception as e:
        print("[backup 失败] %s" % e, file=sys.stderr)
        return 1
    print(json.dumps(meta, ensure_ascii=False, indent=2))
    return 0 if meta.get("verified", {}).get("ok") else 1


if __name__ == "__main__":
    sys.exit(main())
