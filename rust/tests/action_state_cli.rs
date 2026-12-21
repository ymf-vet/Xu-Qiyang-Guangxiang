//! 动作状态机 CLI 端到端：指令有效期自动过期 + 状态推进（DRAFT→CONFIRMED→EXECUTED→CLOSED / →EXPIRED）。
//!
//! 通过真实二进制 `qy-runtime` 走完整流程：评估落库签名 → 确认 → 执行 → 关闭 → 过期扫描 → 验签。
//! 运行：`cargo test --offline --test action_state_cli`

use std::path::PathBuf;
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_qy-runtime"))
}

fn repo_root() -> PathBuf {
    // rust/ 上一级
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn run(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(bin()).args(args).output().expect("启动 qy-runtime 失败");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn cli_action_state_lifecycle_and_expiry() {
    let root = repo_root();
    let tmp = std::env::temp_dir().join(format!("qy_cli_action_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let db = tmp.join("qy.sqlite");
    let out_dir = tmp.join("out");
    let db_s = db.to_string_lossy().to_string();
    let out_s = out_dir.to_string_lossy().to_string();
    let bundle = root.join("rust/data/bundle_2026-06-03.json");
    let profile = root.join("profiles/wheat_zhengzhou.json");
    let bundle_s = bundle.to_string_lossy().to_string();
    let profile_s = profile.to_string_lossy().to_string();

    // 1) 评估落库 + 签名 + 看板输出
    let (ok, stdout, stderr) = run(&[
        "--date", "2026-06-03", "--bundle", &bundle_s, "--profile", &profile_s,
        "--clock", "replay", "--sign-key", "sk", "--db", &db_s, "--out", &out_s, "--verify", "--quiet",
    ]);
    assert!(ok, "评估失败: {stderr} {stdout}");
    let (ok, stdout, _) = run(&["--verify-only", "--db", &db_s, "--run-id", "1", "--sign-key", "sk"]);
    assert!(ok, "{stdout}");
    assert!(stdout.contains("哈希链完整 + 事件签名有效"), "{stdout}");

    // 2) 初始动作全 DRAFT；确认 L01（1h 时限）；幂等重放返回既有事件
    let (ok, stdout, _) = run(&["--action-state", "--db", &db_s, "--run-id", "1"]);
    assert!(ok);
    assert!(stdout.contains("DRAFT") && stdout.contains("GX-ACT-L01"), "{stdout}");
    let confirm = |t: &str, idem: &str| -> (bool, String, String) {
        run(&[
            "--action-state", "--db", &db_s, "--run-id", "1", "--action-code", "GX-ACT-L01",
            "--action", "CONFIRMED", "--action-idem-key", idem, "--sign-key", "sk", "--out", &out_s,
            "--clock", "replay", "--now", t, "--verify",
        ])
    };
    let (ok, stdout, stderr) = confirm("2026-06-03T13:10:00Z", "conf-l01");
    assert!(ok, "{stderr}");
    assert!(stdout.contains("DRAFT → CONFIRMED") && stdout.contains("2026-06-03T14:10:00Z"), "{stdout}");
    let (ok, stdout, _) = confirm("2026-06-03T13:20:00Z", "conf-l01");
    assert!(ok);
    assert!(stdout.contains("幂等命中"), "{stdout}");

    // 3) 非法迁移：CONFIRMED → CLOSED（必须先执行）
    let (ok, _, stderr) = run(&[
        "--action-state", "--db", &db_s, "--run-id", "1", "--action-code", "GX-ACT-L01",
        "--action", "CLOSED", "--clock", "replay", "--now", "2026-06-03T13:30:00Z",
    ]);
    assert!(!ok, "CONFIRMED→CLOSED 应被拒绝");
    assert!(stderr.contains("非法状态迁移"), "{stderr}");

    // 4) CONFIRMED → EXECUTED → CLOSED
    let (ok, stdout, stderr) = run(&[
        "--action-state", "--db", &db_s, "--run-id", "1", "--action-code", "GX-ACT-L01",
        "--action", "EXECUTED", "--sign-key", "sk", "--out", &out_s, "--clock", "replay", "--now", "2026-06-03T13:40:00Z", "--verify",
    ]);
    assert!(ok, "{stderr} {stdout}");
    assert!(stdout.contains("CONFIRMED → EXECUTED"), "{stdout}");
    let (ok, stdout, stderr) = run(&[
        "--action-state", "--db", &db_s, "--run-id", "1", "--action-code", "GX-ACT-L01",
        "--action", "CLOSED", "--sign-key", "sk", "--out", &out_s, "--clock", "replay", "--now", "2026-06-03T14:30:00Z", "--verify",
    ]);
    assert!(ok, "{stderr} {stdout}");
    assert!(stdout.contains("EXECUTED → CLOSED"), "{stdout}");

    // 5) 再确认一条 T08（1h 时限，截止 14:40）；14:30 扫描 → 已 CLOSED 的 L01 与未确认的 DRAFT 均不误杀
    let (ok, _, stderr) = run(&[
        "--action-state", "--db", &db_s, "--run-id", "1", "--action-code", "GX-ACT-T08",
        "--action", "CONFIRMED", "--sign-key", "sk", "--clock", "replay", "--now", "2026-06-03T13:40:00Z",
    ]);
    assert!(ok, "{stderr}");
    let (ok, stdout, _) = run(&["--expire-actions", "--db", &db_s, "--run-id", "1", "--sign-key", "sk", "--out", &out_s, "--clock", "replay", "--now", "2026-06-03T14:30:00Z"]);
    assert!(ok);
    assert!(stdout.contains("无到期动作"), "{stdout}");

    // 6) 14:45 扫描 → T08 过期；L01（已 CLOSED）不触碰
    let (ok, stdout, stderr) = run(&["--expire-actions", "--db", &db_s, "--run-id", "1", "--sign-key", "sk", "--out", &out_s, "--clock", "replay", "--now", "2026-06-03T14:45:00Z"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("1 个动作到期转 EXPIRED") && stdout.contains("GX-ACT-T08"), "{stdout}");

    // 7) 状态视图 + 看板刷新 + 验签
    let (ok, stdout, _) = run(&["--action-state", "--db", &db_s, "--run-id", "1"]);
    assert!(ok);
    let line = |code: &str| stdout.lines().find(|l| l.contains(code) && l.contains("时限")).unwrap_or("").to_string();
    assert!(line("GX-ACT-L01").contains("CLOSED"), "{stdout}");
    assert!(line("GX-ACT-T08").contains("EXPIRED"), "{stdout}");
    assert!(line("GX-ACT-T01").contains("DRAFT"), "{stdout}");
    let html = std::fs::read_to_string(out_dir.join("dashboard.html")).unwrap();
    assert!(html.contains("动作状态机（执行链）") && html.contains("CMD_EXPIRED") && html.contains("ACTION_CLOSED"), "看板应含状态机区块");
    let (ok, stdout, _) = run(&["--verify-only", "--db", &db_s, "--run-id", "1", "--sign-key", "sk"]);
    assert!(ok, "{stdout}");
    // 缺 key 拒绝放行；错 key 验签失败
    let (ok, stdout, _) = run(&["--verify-only", "--db", &db_s, "--run-id", "1"]);
    assert!(!ok && stdout.contains("拒绝放行"), "{stdout}");
    let (ok, stdout, _) = run(&["--verify-only", "--db", &db_s, "--run-id", "1", "--sign-key", "wrong"]);
    assert!(!ok && stdout.contains("签名校验失败"), "{stdout}");

    let _ = std::fs::remove_dir_all(&tmp);
}


#[test]
fn backup_db_cli_and_verify() {
    let root = repo_root();
    let tmp = std::env::temp_dir().join(format!("qy_cli_backup_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let db = tmp.join("qy.sqlite");
    let out_dir = tmp.join("out");
    let bk_dir = tmp.join("bk");
    let db_s = db.to_string_lossy().to_string();
    let out_s = out_dir.to_string_lossy().to_string();
    let bk_s = bk_dir.to_string_lossy().to_string();
    let bundle = root.join("rust/data/bundle_2026-06-03.json");
    let profile = root.join("profiles/wheat_zhengzhou.json");
    let bundle_s = bundle.to_string_lossy().to_string();
    let profile_s = profile.to_string_lossy().to_string();

    // 1) 先跑一次评估落库
    let (ok, _o, e) = run(&[
        "--date", "2026-06-03", "--bundle", &bundle_s, "--profile", &profile_s,
        "--clock", "replay", "--db", &db_s, "--out", &out_s, "--quiet",
    ]);
    assert!(ok, "评估失败: {e}");

    // 2) --backup-db 目录：产出 qy_backup_*.sqlite + .sha256 + .meta.json，stdout 是 meta JSON（verified.ok=true）
    let (ok, stdout, stderr) = run(&["--backup-db", &bk_s, "--db", &db_s, "--backup-note", "cli"]);
    assert!(ok, "备份失败: {stderr}");
    assert!(stdout.contains("\"ok\": true"), "meta 应含 verified.ok=true: {stdout}");
    assert!(stdout.contains("\"sha256\""), "meta 应含 sha256");
    let mut sqlites = 0;
    let mut sha = 0;
    let mut meta = 0;
    for ent in std::fs::read_dir(&bk_dir).unwrap() {
        let n = ent.unwrap().file_name().to_string_lossy().to_string();
        if n.ends_with(".sqlite") { sqlites += 1; }
        if n.ends_with(".sha256") { sha += 1; }
        if n.ends_with(".meta.json") { meta += 1; }
    }
    assert_eq!(sqlites, 1, "应有 1 个 .sqlite");
    assert_eq!(sha, 1, "应有 1 个 .sha256");
    assert_eq!(meta, 1, "应有 1 个 .meta.json");

    // 3) 用 --verify-only 读回备份文件，应通过
    let mut bk_file = String::new();
    for ent in std::fs::read_dir(&bk_dir).unwrap() {
        let n = ent.unwrap().file_name().to_string_lossy().to_string();
        if n.ends_with(".sqlite") { bk_file = bk_dir.join(n).to_string_lossy().to_string(); }
    }
    let (ok2, out2, err2) = run(&["--verify-only", "--db", &bk_file]);
    assert!(ok2, "备份文件校验失败: {err2}");
    assert!(out2.contains("哈希链完整"), "verify-only 输出: {out2}");
    let _ = std::fs::remove_dir_all(&tmp);
}
