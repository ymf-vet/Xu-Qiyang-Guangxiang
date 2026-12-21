//! Golden 回归：Rust 运行时必须与 Python v0 在三个真实评估日上逐位一致。
//!
//! 基准值取自 Python `engine` 的 out/result_zhengzhou_<date>.json（50 项验收测试全过）。
//! 四个哈希（作物包 / 快照 / 决策 / 链头）任一变化都说明跨语言口径漂移。
//! 运行：`cargo test --offline --test golden`

use std::path::PathBuf;

use serde_json::Value;
use xu_qiyang_runtime::audit::verify_chain;
use xu_qiyang_runtime::pipeline::run_window;
use xu_qiyang_runtime::profile;

struct Golden {
    date: &'static str,
    alert: i64,
    gxi: f64,
    alert_gxi: i64,
    alert_d: i64,
    actions: &'static [&'static str],
    profile_hash: &'static str,
    snapshot_hash: &'static str,
    decision_hash: &'static str,
    head_hash: &'static str,
    event_count: i64,
}

const GOLDENS: [Golden; 3] = [
    Golden {
        date: "2026-12-16",
        alert: 0,
        gxi: 0.9977432090081765,
        alert_gxi: 0,
        alert_d: 0,
        actions: &[],
        profile_hash: "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470",
        snapshot_hash: "b0088ce64801036c5accd7cc83df7d2f553eac415e4f939d30ba08883d097461",
        decision_hash: "9150f01e92ad14fa9468b1bcd7ae3aaac9f93dd960bed045fcd04a96f3a636a1",
        head_hash: "ace89518f3b0c9a78d181806137ff22c9802f5a45d96a6e6398c3b4500ca2401",
        event_count: 2,
    },
    Golden {
        date: "2026-05-17",
        alert: 2,
        gxi: 0.9913290343399034,
        alert_gxi: 0,
        alert_d: 2,
        actions: &["GX-ACT-T06", "GX-ACT-C03"],
        profile_hash: "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470",
        snapshot_hash: "9419b361e2443fab4bd37df3d102b3247438622e320f3ccda205e6241b8612e5",
        decision_hash: "f7647fb8274de167b5ab1224cd9f1417582c2cd59e1a08d49129e776e1ae772b",
        head_hash: "368e87c4607211dfa1a02664bdf5ab6296ce034bb4ec1f4475f84dbaa4079c2a",
        event_count: 4,
    },
    Golden {
        date: "2026-06-03",
        alert: 3,
        gxi: 0.8489712250098306,
        alert_gxi: 2,
        alert_d: 3,
        actions: &["GX-ACT-L01", "GX-ACT-T08", "GX-ACT-M01", "GX-ACT-T01"],
        profile_hash: "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470",
        snapshot_hash: "3bcc8c5a334e70b8289d46ccb0f0b172375086461cdc21ab3735ac4f3cc5ef81",
        decision_hash: "a08093e49aa3fddac67cb52530fbd479ea05d3535b9b8fc7a5d16430e502f31c",
        head_hash: "5e3ba80f17a6c0e6d5e063dd49e10a59a2495ca21c0a0a055c4dee5062ec28a3",
        event_count: 4,
    },
];

#[test]
fn golden_cross_runtime() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let prof_path = root.join("../profiles/wheat_zhengzhou.json");
    let profile = profile::load(&prof_path).expect("作物包加载失败");
    for g in &GOLDENS {
        let bundle_path = root.join(format!("data/bundle_{}.json", g.date));
        let text = std::fs::read_to_string(&bundle_path).unwrap_or_else(|e| panic!("读取 {}: {e}", bundle_path.display()));
        let data: Value = serde_json::from_str(&text).expect("bundle JSON 解析失败");
        // 离线回放时钟：与 Python record_audit 缺省时钟一致（UNVERIFIED）
        let result = run_window(&profile, &data, g.date, 13, 7, false, 50.0)
            .unwrap_or_else(|e| panic!("run_window {} 失败: {e}", g.date));

        let d = result.get("decision").unwrap();
        let gx = result.get("gxi").unwrap();
        let dr = result.get("drivers").unwrap();
        let au = result.get("audit").unwrap();
        fn s<'a>(v: &'a Value, k: &str) -> &'a str {
            v.get(k).and_then(|x| x.as_str()).unwrap_or("")
        }

        assert_eq!(d.get("alert").and_then(|v| v.as_i64()), Some(g.alert), "{} alert", g.date);
        assert_eq!(
            gx.get("gxi").and_then(|v| v.as_f64()),
            Some(g.gxi),
            "{} gxi",
            g.date
        );
        assert_eq!(
            gx.get("alert_gxi").and_then(|v| v.as_i64()),
            Some(g.alert_gxi),
            "{} alert_gxi",
            g.date
        );
        assert_eq!(
            dr.get("alert_d").and_then(|v| v.as_i64()),
            Some(g.alert_d),
            "{} alert_d",
            g.date
        );
        let codes: Vec<String> = d
            .get("actions")
            .and_then(|v| v.as_array())
            .unwrap()
            .iter()
            .map(|a| s(a, "code").to_string())
            .collect();
        assert_eq!(codes, g.actions, "{} actions", g.date);
        assert_eq!(s(au, "profile_hash"), g.profile_hash, "{} profile_hash", g.date);
        assert_eq!(s(au, "snapshot_hash"), g.snapshot_hash, "{} snapshot_hash", g.date);
        assert_eq!(s(au, "decision_hash"), g.decision_hash, "{} decision_hash", g.date);
        assert_eq!(s(au, "head_hash"), g.head_hash, "{} head_hash", g.date);
        assert_eq!(
            au.get("event_count").and_then(|v| v.as_i64()),
            Some(g.event_count),
            "{} event_count",
            g.date
        );
        let events = au.get("events").and_then(|v| v.as_array()).unwrap();
        assert!(verify_chain(events), "{} 哈希链", g.date);
        println!("golden {} OK · head {}", g.date, &g.head_hash[..16]);
    }
}
