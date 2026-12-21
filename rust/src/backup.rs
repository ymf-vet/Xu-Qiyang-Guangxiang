//! SQLite 备份/导出（2026-12-19）：在线 backup API 拷贝 + 逐 run 哈希链校验 + sha256。
//! 与 Python `engine/backup.py` 同口径；CLI：`qy-runtime --backup-db [DIR|FILE] [--db SRC]`。
//!
//! 用法：
//!   qy-runtime --backup-db DIR --db /var/lib/qiyang-runtime/qy.sqlite
//!   qy-runtime --backup-db DIR --db /var/lib/qiyang-runtime/qy.sqlite --backup-verify   # 备份后再读回校验并打印
//!   qy-runtime --backup-db out.sqlite --db SRC                                          # 指定目标文件名（单文件）
//! 产物：DIR/qy_backup_<UTCstamp>.sqlite（+ .sha256 + .meta.json，与 Python 版同名同构）。

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::store;

fn utc_stamp() -> String {
    let s = crate::clock::now_utc_iso(); // "YYYY-MM-DDTHH:MM:SS..."
    let b = s.as_bytes();
    if b.len() >= 19 {
        format!("{}{}{}{}{}{}Z", &s[0..4], &s[5..7], &s[8..10], &s[11..13], &s[14..16], &s[17..19])
    } else {
        "00000000T000000Z".to_string()
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    Ok(crate::sha256::hex(&crate::sha256::sha256(&data)))
}

/// 在线备份 src → dst（rusqlite backup API，可对运行中的库在线拷贝）。
fn online_backup(src: &str, dst: &Path) -> Result<(), String> {
    let conn = Connection::open(src).map_err(|e| format!("打开源库失败 {src}: {e}"))?;
    conn.backup(rusqlite::DatabaseName::Main, dst, None)
        .map_err(|e| format!("在线备份失败 → {}: {e}", dst.display()))
}

/// 逐表行数 + 逐 run 校验（复用 store::open 做 migrate 后的只读校验；不修改源库）。
fn counts_and_verify(path: &str) -> Result<(Value, bool), String> {
    let conn = store::open(path)?;
    let mut counts = serde_json::Map::new();
    for t in ["runs", "events", "action_states"] {
        let n: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .unwrap_or(-1);
        counts.insert(t.to_string(), json!(n));
    }
    let mut runs: Vec<(i64, Option<i64>)> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT id, event_count FROM runs ORDER BY id").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))).map_err(|e| e.to_string())?;
        for r in rows {
            runs.push(r.map_err(|e| e.to_string())?);
        }
    }
    let mut run_rows: Vec<Value> = Vec::new();
    let mut all_ok = true;
    for (id, n) in runs {
        let ok = store::verify_run(&conn, id).unwrap_or(false);
        run_rows.push(json!({"run_id": id, "ok": ok, "events": n.unwrap_or(0), "reason": if ok {"OK"} else {"HASH_CHAIN"}}));
        if !ok {
            all_ok = false;
        }
    }
    Ok((json!({"counts": counts, "runs": run_rows, "ok": all_ok}), all_ok))
}

/// 执行备份：src → dir/<qy_backup_stamp.sqlite>（或直接 dst 文件）。返回 meta JSON。
pub fn backup_db(src: &str, target: &str, note: &str) -> Result<Value, String> {
    if src.is_empty() {
        return Err("--backup-db 需要 --db 指定源 SQLite".to_string());
    }
    if !Path::new(src).exists() {
        return Err(format!("源 SQLite 不存在: {src}"));
    }
    let stamp = utc_stamp();
    let target_path = Path::new(target);
    // 目标为「文件」仅当以 .sqlite/.db/.sqlite3 结尾；否则按目录（自动创建）
    let looks_file = target_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "sqlite" | "db" | "sqlite3"))
        .unwrap_or(false);
    let (dst, dir): (PathBuf, PathBuf) = if target.is_empty() || (!looks_file) {
        let dir = if target.is_empty() { PathBuf::from("backups") } else { target_path.to_path_buf() };
        fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败: {e}"))?;
        (dir.join(format!("qy_backup_{stamp}.sqlite")), dir)
    } else {
        let dir = target_path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&dir).ok();
        (target_path.to_path_buf(), dir)
    };
    // 先写 .part 再原子改名
    let part = dst.with_extension("sqlite.part");
    let _ = fs::remove_file(&part);
    online_backup(src, &part)?;
    fs::rename(&part, &dst).map_err(|e| format!("改名失败: {e}"))?;
    // 校验（读回备份文件）
    let dst_s = dst.to_string_lossy().to_string();
    let (v, ok) = counts_and_verify(&dst_s)?;
    let digest = sha256_file(&dst)?;
    let bytes = fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
    let file_name = dst.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let stem = dst.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let created = crate::clock::now_utc_iso();
    let meta = json!({
        "file": file_name, "bytes": bytes, "sha256": digest,
        "created_utc": created, "source": src, "note": note,
        "verified": {"ok": ok, "runs": v["runs"], "counts": v["counts"], "errors": [], "size": bytes},
    });
    let _ = fs::write(dir.join(format!("{stem}.sha256")), format!("{digest}  {file_name}\n"));
    let _ = fs::write(dir.join(format!("{stem}.meta.json")), serde_json::to_string_pretty(&meta).unwrap_or_default());
    Ok(meta)
}

pub fn run_backup(src: &str, target: &str, note: &str) -> Result<i32, String> {
    let meta = backup_db(src, target, note)?;
    println!("{}", serde_json::to_string_pretty(&meta).unwrap_or_default());
    let ok = meta.get("verified").and_then(|v| v.get("ok")).and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(if ok { 0 } else { 1 })
}
