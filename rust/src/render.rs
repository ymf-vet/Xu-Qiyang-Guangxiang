//! 静态看板渲染（浅色详细版，2026-12-18 移植自 Python `engine/dashboard.py`）。
//!
//! 把一次评估结果（result JSON）渲染成单页 HTML：内联 CSS/SVG、无外部资源、无外部 JS 依赖。
//! 内容：四象雷达 + 卡片 / GXI 仪表盘 + 通道卡 + 参数表 / 动作卡 + 单据 / 7 天走势 / 口径说明；
//! 顶部：实时时钟（浏览器本机时间，每秒刷新，2026-12-20 替换原评估/观测时刻）+ 情景回放 + SSE 灯 + 动作回执。
//! 修正（03 §20）：动作原因用 <li> 不再显示字面 <br>；回放按日期 `runs/<date>/index.html`；
//! 标题不重复日期；参数空值/范围显示 `—`/`∞`；`适宜范围` 不给 null。

use serde_json::Value;

use crate::util::{jarr, jget};

const ALERT_HEX: [&str; 4] = ["#2e7d54", "#b07d12", "#c2571a", "#b3261e"];
const ALERT_BG: [&str; 4] = ["#e7f3ec", "#fbf1d9", "#fbe7db", "#f9e0dd"];

const CSS: &str = r#""
:root{--bg:#f5f2ea;--card:#fffdf8;--ink:#1f2a24;--muted:#6b6a60;--line:#e4ded0;--green:#2e6b4f;--green-soft:#e7f0ea}
*{box-sizing:border-box}
html,body{margin:0;padding:0}
body{background:var(--bg);color:var(--ink);font-family:"Segoe UI","PingFang SC","Microsoft YaHei","Noto Sans SC",system-ui,sans-serif;font-size:14px;line-height:1.55;-webkit-font-smoothing:antialiased}
.wrap{max-width:1280px;margin:0 auto;padding:28px 24px 64px}
.top{display:flex;justify-content:space-between;align-items:baseline;gap:16px;flex-wrap:wrap;margin-bottom:14px}
.brand{font-family:"Songti SC","Noto Serif SC","SimSun",Georgia,serif;font-size:21px;letter-spacing:.5px;display:flex;align-items:center;gap:8px}
.brand em{font-style:normal;font-family:"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;font-size:13px;color:var(--muted);letter-spacing:1px;margin-left:4px}
.dot{width:10px;height:10px;border-radius:50%;background:var(--green);display:inline-block}
.top .meta{color:var(--muted);font-size:14px}
.liveclock{font-family:Consolas,Menlo,monospace;font-size:15px;font-weight:700;color:var(--ink);letter-spacing:.5px}
.card{background:var(--card);border:1px solid var(--line);border-radius:16px;box-shadow:0 1px 0 #00000006,0 8px 24px -18px #1f2a2455}
section{margin-top:18px}section:not(.hero){margin-top:32px;padding-top:22px}
.sec-head{display:flex;align-items:baseline;gap:10px;margin:0 4px 10px}
.sec-num{font-family:Georgia,serif;color:var(--green);font-size:13px;letter-spacing:1px}
.sec-head h2{font-family:"Songti SC","Noto Serif SC","SimSun",Georgia,serif;font-size:20px;margin:0;font-weight:600;letter-spacing:.5px}
.sec-head .hint{color:var(--muted);font-size:13px;margin-left:auto}
.hero{display:grid;grid-template-columns:1.25fr .9fr;gap:10px;padding:22px 24px 14px}
.eyebrow{color:var(--green);font-size:13px;letter-spacing:1.5px;font-weight:600}
.hero h1{font-family:"Songti SC","Noto Serif SC","SimSun",Georgia,serif;font-size:28px;line-height:1.32;margin:8px 0 6px;font-weight:600}
.hero h1 b{color:var(--green);font-weight:700}
.hero .sub{color:var(--muted);font-size:13px;margin:0 0 14px}
.hero-tags{display:flex;flex-wrap:wrap;gap:8px}
.tag{display:inline-flex;align-items:center;padding:5px 11px;border-radius:999px;border:1px solid var(--line);font-size:13px;background:#fff}
.tag.mono{font-family:Consolas,"SFMono-Regular",Menlo,monospace;font-size:13px}
.hero-gauge{display:flex;align-items:center;justify-content:center}
.gauge{width:100%;max-width:340px;height:auto}
.gauge-num{font-size:38px;font-weight:700;font-family:Georgia,"Times New Roman",serif;letter-spacing:-.5px}
.gauge-cap{font-size:13px;fill:var(--muted);letter-spacing:1px}
.pill{display:inline-flex;align-items:center;padding:2px 9px;border-radius:999px;border:1px solid transparent;font-size:13px;font-weight:600;white-space:nowrap}
.grid2{display:grid;grid-template-columns:.95fr 1.05fr;gap:16px}
.box{padding:18px 20px}
.chart{width:100%;height:auto;display:block;max-width:460px;margin:0 auto}
.ptable td.num{white-space:nowrap}
.axis-label{font-size:13px;fill:#5c5b52;font-weight:600}
.axis-label.dom{fill:var(--green);font-weight:700}
.axis-sub{font-size:13px;fill:#8a887c}
.axis-num{font-size:13px;fill:#a09d90;font-family:Consolas,Menlo,monospace}
.xiang{border:1px solid var(--line);border-radius:12px;padding:11px 14px 9px;margin-bottom:10px;background:#fffdf9}
.xiang.dom{border-color:#2e6b4f66;background:#f6faf7;box-shadow:inset 3px 0 0 var(--green)}
.xiang-head{display:flex;align-items:center;gap:10px}
.xiang-name{font-weight:700;font-size:14px;min-width:64px}
.dom-badge{font-size:13px;background:var(--green);color:#fff;border-radius:999px;padding:1px 7px;margin-left:6px;vertical-align:2px;font-weight:600}
.xiang-val{margin-left:auto;display:flex;align-items:baseline;gap:5px}
.num-lg{font-family:Georgia,"Times New Roman",serif;font-size:23px;font-weight:700}
.unit{font-size:13px;color:var(--muted)}
.pbar{margin-top:8px}
.pbar-track{position:relative;height:7px;border-radius:99px;background:#efeade;overflow:hidden}
.pbar-fill{height:100%;border-radius:99px;opacity:.9}
.ptick{position:absolute;top:0;width:1px;height:100%;background:#c9c2b2;z-index:2}
.pbar-cap{display:flex;justify-content:space-between;color:var(--muted);font-size:13px;margin-top:5px}
.pbar-cap b{color:var(--ink)}
.xiang-reason{font-size:13px;color:#4c4b43;margin-top:4px}
.xiang-det{margin-top:6px;font-size:13px;color:var(--muted)}
.xiang-det summary{cursor:pointer;user-select:none;color:var(--green)}
.mini{width:100%;border-collapse:collapse;margin-top:6px;font-size:13px}
.mini th{text-align:left;color:var(--muted);font-weight:600;border-bottom:1px solid var(--line);padding:3px 4px}
.mini td{padding:3px 4px;border-bottom:1px dashed #ece7da}
.mini td.num,.num{text-align:right;font-variant-numeric:tabular-nums;font-family:Consolas,Menlo,"SF Mono",monospace}
.inputs{font-size:13px;color:var(--muted);margin-top:6px;line-height:1.6}
.gxi-wrap{display:grid;grid-template-columns:1fr;gap:12px}
.chans{display:grid;grid-template-columns:repeat(4,1fr);gap:10px}
.ch{border:1px solid var(--line);border-radius:12px;padding:11px 12px;background:#fffdf9}
.ch.star{border-color:#2e6b4f66;box-shadow:inset 0 3px 0 var(--green)}
.ch.none{opacity:.55}
.ch-name{font-size:14px;font-weight:700;color:#3d3c35;display:flex;align-items:center;gap:6px}
.ch-name .star{font-size:13px;background:var(--green);color:#fff;border-radius:999px;padding:0 6px}
.ch-s{font-family:Georgia,serif;font-size:26px;font-weight:700;line-height:1.2}
.ch-bar{height:5px;border-radius:99px;background:#efeade;overflow:hidden;margin:4px 0 7px}
.ch-bar>div{height:100%;border-radius:99px}
.ch-meta{font-size:13px;color:var(--muted);line-height:1.55}
.table-wrap{overflow-x:auto;border:1px solid var(--line);border-radius:12px;background:#fffdf9}
table.ptable{width:100%;border-collapse:collapse;font-size:13px;min-width:980px}
.ptable th{text-align:left;font-size:13px;color:var(--muted);font-weight:600;padding:9px 10px;border-bottom:1px solid var(--line);background:#faf7ef;white-space:nowrap}
.ptable td{padding:8px 10px;border-bottom:1px solid #f0ebdf;vertical-align:middle}
.ptable tr:last-child td{border-bottom:none}
.pid{font-family:Consolas,Menlo,monospace;font-size:13px;color:var(--green);font-weight:700}
.pname{font-weight:600}
.ch-tag{display:inline-block;font-size:13px;padding:0 5px;border-radius:4px;margin-left:6px;font-weight:700;vertical-align:1px}
.ch-L{background:#eaf3e6;color:#3f6b2f}.ch-C{background:#eef0fb;color:#3f4c8c}.ch-M{background:#f8efe4;color:#8a5a22}.ch-T{background:#fbe9ea;color:#8c3a3a}
.pnote{font-size:13px;color:var(--muted);line-height:1.5;margin-top:2px}
.hcell{display:flex;align-items:center;gap:8px;justify-content:flex-end}
.hcell .num{min-width:34px}
.hbar{width:78px;height:6px;border-radius:99px;background:#efeade;overflow:hidden}
.hbar>div{height:100%;border-radius:99px}
.chip{display:inline-block;font-size:13px;font-weight:700;padding:1px 8px;border-radius:999px;border:1px solid transparent}
.chip-ok{background:#e7f3ec;color:#2e7d54;border-color:#2e7d5433}
.chip-warn{background:#fbf1d9;color:#b07d12;border-color:#b07d1233}
.chip-bad{background:#f9e0dd;color:#b3261e;border-color:#b3261e33}
.chip-mute{background:#efede6;color:#77756a;border-color:#77756a22}
.p-mute td{color:#8b897d}
.acts{display:grid;grid-template-columns:1fr;gap:11px}
.act{border:1px solid var(--line);border-radius:13px;padding:13px 16px;background:#fffdf9}
.act.decl{border-style:dashed;background:#fbf8ef}
.act-head{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.seq{font-family:Consolas,Menlo,monospace;font-size:13px;background:var(--ink);color:#fff;border-radius:6px;padding:1px 6px}
.code{font-family:Consolas,Menlo,monospace;font-size:13px;color:var(--green);font-weight:700}
.act-name{font-weight:700;font-size:14px}
.kind{font-size:13px;padding:1px 8px;border-radius:999px;font-weight:600}
.kind.field{background:#e7f0ea;color:#2e6b4f}
.kind.decl{background:#f3ead7;color:#8a5a22}
.act-head .pill{margin-left:auto}
.act-grid{display:grid;grid-template-columns:minmax(0,1.12fr) minmax(0,1.02fr) minmax(0,.92fr);gap:16px;margin-top:10px}
.k{font-size:13px;color:var(--muted);letter-spacing:.5px;text-transform:uppercase;display:block;margin-bottom:2px;font-weight:600}
.reasons{margin:0;padding-left:16px;font-size:13px;color:#3f3e37}
.act-meta{display:grid;grid-template-columns:1fr 1fr;gap:7px 12px;font-size:13px}
.act-meta b{font-weight:600}
.act-foot{font-size:13px;color:var(--muted);margin-top:9px;padding-top:8px;border-top:1px dashed #e6e0d2;line-height:1.65}
.act-foot .sep{margin:0 6px;color:#c9c2b2}
.act .mini{font-size:13px}
.act .mini td{padding:3px 3px}
.demand{margin-top:8px;font-size:13px;background:#f7edd8;border-left:3px solid #b07d12;border-radius:6px;padding:6px 10px;color:#5c4310}
.routine{margin-top:12px;border:1px dashed var(--line);border-radius:12px;padding:11px 14px;background:#fbf9f3}
.routine ul{margin:4px 0 0;padding-left:18px;font-size:13px}
.routine li span{color:var(--muted);font-size:13px;margin-left:8px}
.muted{color:var(--muted);font-size:13px}
.trend{width:100%;height:auto;display:block}
.trend-val{font-size:13px;fill:#3f3e37;font-family:Consolas,Menlo,monospace}
.trend-date{font-size:13px;fill:#6b6a60}
.trend-chip{font-size:13px;font-weight:700}
.orders{display:grid;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));gap:11px}
.order{border:1px solid var(--line);border-radius:12px;padding:11px 13px;background:#fffdf9}
.order-top{display:flex;align-items:baseline;gap:7px;margin-bottom:5px}
.otype{font-family:Consolas,Menlo,monospace;font-weight:700;background:var(--green);color:#fff;border-radius:6px;padding:1px 6px;font-size:13px}
.oname{font-weight:700}
.oid{font-family:Consolas,Menlo,monospace;font-size:13px;color:var(--muted);margin-left:auto}
.order-meta{font-size:13px;color:#4c4b43;line-height:1.6}
.foot{display:grid;grid-template-columns:1.05fr .95fr;gap:16px}
.notes{padding:18px 20px;font-size:13px;color:#45443c}
.notes h3{margin:0 0 8px;font-size:13px;letter-spacing:.5px}
.notes ul{margin:0;padding-left:18px}
.notes li{margin-bottom:5px}
.notes code{font-family:Consolas,Menlo,monospace;font-size:13px;background:#f1ede2;padding:1px 4px;border-radius:4px}
.footer{margin-top:22px;color:#8a887c;font-size:13px;text-align:center;line-height:1.8}
@media (max-width:900px){.hero,.grid2,.foot{grid-template-columns:1fr}.chans{grid-template-columns:1fr 1fr}.act-grid{grid-template-columns:1fr}}

.replay{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin:0 0 14px;padding:9px 12px;background:var(--card);border:1px solid var(--line);border-radius:12px;font-size:13px;color:var(--muted)}
.replay-label{font-weight:600;color:var(--ink)}
.replay select{padding:4px 8px;background:#fff;color:var(--ink);border:1px solid var(--line);border-radius:8px;font-size:13px;max-width:340px}
.replay-btn{color:var(--green);text-decoration:none;padding:2px 9px;border:1px solid var(--line);border-radius:8px;background:#fff}
.replay-live{padding:1px 9px;border-radius:999px;background:#efede6;color:var(--muted)}
.replay-live.ok{background:#e7f3ec;color:#2e7d54}
.replay-live.bad{background:#f9e0dd;color:#b3261e}
.replay-receipts{font-size:13px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:460px}
.pie{display:grid;grid-template-columns:1fr 1.2fr 1.2fr;gap:10px}
@media(max-width:900px){.pie{grid-template-columns:1fr}}
.pcard{border:1px solid var(--line);border-radius:14px;padding:12px 14px;background:var(--card)}
.pcard-k{font-size:13px;color:var(--muted);letter-spacing:.5px;font-weight:600;margin-bottom:4px}
.pcard-v{font-size:24px;font-weight:700;line-height:1.2}
.pcard-s{font-size:14px;color:#3f3e37;line-height:1.6;margin-top:3px}
.sphere,.tornado{width:100%;height:auto;display:block}
/* 2026-12-20：动态效果 + 小白友好附注 + 首屏结论 */
@keyframes qypulse{0%{box-shadow:0 0 0 0 #2e7d5477}70%{box-shadow:0 0 0 9px #2e7d5400}100%{box-shadow:0 0 0 0 #2e7d5400}}
@keyframes qygrow{from{transform:scaleX(0)}to{transform:scaleX(1)}}
@keyframes qyfade{from{opacity:0;transform:translateY(6px)}to{opacity:1;transform:none}}
.dot{animation:qypulse 2.4s ease-out infinite}
.card.box,.pcard,.ch{animation:qyfade .5s ease-out both}
.pbar-fill,.ch-bar>div,.hbar>div{transform-origin:left;animation:qygrow .9s cubic-bezier(.22,.8,.3,1) both}
.newdata{display:none;align-items:center;gap:10px;margin:0 0 12px;padding:9px 14px;border-radius:12px;background:#e7f0ea;border:1px solid #2e6b4f55;color:#1f4d38;font-size:14px}
.newdata.show{display:flex}
.newdata button{padding:3px 14px;border-radius:999px;border:1px solid #2e6b4f66;background:#fff;color:#2e6b4f;font-size:13px;cursor:pointer}
.tag small{font-weight:400;color:var(--muted);margin-left:4px;font-size:13px}
.ann{display:inline-block;font-size:13px;line-height:1.35;color:#6b6a60;border:1px solid #cfc8b8;border-radius:999px;padding:0 6px;margin-left:5px;cursor:help;vertical-align:1px;background:#fff;font-weight:400}
.hero-layout{display:grid;grid-template-columns:minmax(0,1.05fr) minmax(0,.95fr);gap:14px;align-items:stretch}
@media (max-width:900px){.hero-layout{grid-template-columns:1fr}}
.hconcl{border-radius:14px;padding:16px 18px;display:flex;flex-direction:column;gap:8px;justify-content:center}
.hconcl-k{font-size:14px;letter-spacing:.6px;font-weight:700;opacity:.85}
.hconcl-v{font-size:33px;font-weight:800;line-height:1.15}
.hconcl-s{font-size:14px;line-height:1.7;color:#3f3e37}
.hconcl-row{display:grid;grid-template-columns:1fr 1fr;gap:10px;margin-top:2px}
.hconcl-row .pcard{padding:10px 12px}
.hconcl-row .pcard-k{font-size:13px}
.hconcl-row .pcard-s{font-size:14px}
.sec-ann{color:var(--muted);font-weight:400;font-size:13px;margin-left:8px}
.gloss{font-size:13px;text-align:left}
.mini td:first-child,.mini th:first-child{white-space:nowrap}
.gloss-tbl td:nth-child(2),.gloss-tbl th:nth-child(2){white-space:nowrap;padding-left:10px;padding-right:8px}
.qtable th,.qtable td{white-space:nowrap}
.foot>div,.grid2>div,.hero-layout>div{min-width:0}
@media (max-width:640px){.wrap{padding:16px 12px 48px}.hconcl-v{font-size:27px}.hero h1{font-size:21px}.top{font-size:13px}.chans{grid-template-columns:1fr}.hconcl-row{grid-template-columns:1fr}.orders{grid-template-columns:1fr}.replay{display:block}.replay select{max-width:100%}.replay-receipts{max-width:100%}.hero-layout>div{min-width:0}.card.box{overflow-x:auto}}
@media (max-width:900px){.pie{grid-template-columns:1fr}}
.hero h1 .h-ann{font-size:13px;font-family:"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;font-weight:400;color:var(--muted);margin-left:8px}
"#;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn f(v: Option<f64>, nd: usize) -> String {
    match v {
        Some(x) => format!("{:.*}", nd, x),
        None => "—".to_string(),
    }
}

fn sval(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn fval(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

fn ival(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(|x| x.as_i64()).unwrap_or(0)
}

fn bval(v: &Value, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}

fn alert_idx(a: i64) -> usize {
    a.clamp(0, 3) as usize
}

fn pill(a: i64, text: &str) -> String {
    let i = alert_idx(a);
    format!(
        "<span class=\"pill\" style=\"background:{};color:{};border-color:{}33\">{}</span>",
        ALERT_BG[i], ALERT_HEX[i], ALERT_HEX[i], esc(text)
    )
}

fn xi_pill(a: i64) -> String {
    let names = ["0 正常", "1 偏强", "2 异常", "3 极端"];
    pill(a, names[alert_idx(a)])
}

fn xi_short(x: &str) -> &'static str {
    match x {
        "wind" => "风",
        "rain" => "雨",
        "thunder" => "雷",
        "electric" => "电",
        _ => "—",
    }
}

fn ch_cn(k: &str) -> &'static str {
    match k {
        "L" => "光感知 L",
        "C" => "化学感知 C",
        "M" => "机械感知 M",
        "T" => "物理感知 T",
        _ => "—",
    }
}

fn scene_cn(s: &str) -> &'static str {
    match s {
        "field" => "露地",
        "facility" => "设施",
        "both" => "通用",
        _ => "—",
    }
}

fn status_cls(st: &str) -> &'static str {
    match st {
        "正常" => "ok",
        "偏离" => "warn",
        "越界" => "bad",
        _ => "mute",
    }
}

fn h_color(h: f64) -> &'static str {
    if h >= 0.85 {
        ALERT_HEX[0]
    } else if h >= 0.70 {
        ALERT_HEX[1]
    } else if h >= 0.50 {
        ALERT_HEX[2]
    } else {
        ALERT_HEX[3]
    }
}

// ---------------------------------------------------------------------------
// SVG 图表
// ---------------------------------------------------------------------------

fn gauge_svg(gxi: f64, alert: i64, g0: f64, g1: f64, g2: f64) -> String {
    let (cx, cy, r, sw) = (170.0_f64, 168.0_f64, 122.0_f64, 17.0_f64);
    let segs = [(0.0, g2, ALERT_HEX[3]), (g2, g1, ALERT_HEX[2]), (g1, g0, ALERT_HEX[1]), (g0, 1.0, ALERT_HEX[0])];
    let arc = |a: f64, b: f64| -> String {
        let a0 = (180.0 - 180.0 * a).to_radians();
        let a1 = (180.0 - 180.0 * b).to_radians();
        let x0 = cx + r * a0.cos();
        let y0 = cy - r * a0.sin();
        let x1 = cx + r * a1.cos();
        let y1 = cy - r * a1.sin();
        format!("M {:.1} {:.1} A {} {} 0 0 1 {:.1} {:.1}", x0, y0, r, r, x1, y1)
    };
    let mut p: Vec<String> = vec!["<svg viewBox=\"0 0 340 205\" class=\"gauge\" role=\"img\" aria-label=\"GXI 仪表盘\">".into()];
    for (a, b, col) in segs {
        p.push(format!(
            "<path d=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\" stroke-linecap=\"butt\" opacity=\"0.92\"/>",
            arc(a, b), col, sw
        ));
    }
    for g in [0.0_f64, 0.5, 0.70, 0.85, 1.0] {
        let a = (180.0 - 180.0 * g).to_radians();
        let x0 = cx + (r + sw / 2.0 + 4.0) * a.cos();
        let y0 = cy - (r + sw / 2.0 + 4.0) * a.sin();
        let x1 = cx + (r + sw / 2.0 + 9.0) * a.cos();
        let y1 = cy - (r + sw / 2.0 + 9.0) * a.sin();
        p.push(format!(
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#b9b2a1\" stroke-width=\"1.5\"/>",
            x0, y0, x1, y1
        ));
        let tx = cx + (r + sw / 2.0 + 22.0) * a.cos();
        let ty = cy - (r + sw / 2.0 + 22.0) * a.sin() + 4.0;
        p.push(format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" class=\"axis-num\" text-anchor=\"middle\">{:.2}</text>",
            tx, ty, g
        ));
    }
    let a = (180.0 - 180.0 * gxi.clamp(0.0, 1.0)).to_radians();
    let r0 = 58.0;
    let x0 = cx + r0 * a.cos();
    let y0 = cy - r0 * a.sin();
    let nx = cx + (r - 6.0) * a.cos();
    let ny = cy - (r - 6.0) * a.sin();
    p.push(format!(
        "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#1f2a24\" stroke-width=\"3\" stroke-linecap=\"round\"/>",
        x0, y0, nx, ny
    ));
    p.push(format!("<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"4.5\" fill=\"#1f2a24\"/>", nx, ny));
    p.push(format!(
        "<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" class=\"gauge-num\" style=\"fill:{}\">{:.3}</text>",
        cx,
        cy - 34.0,
        ALERT_HEX[alert_idx(alert)],
        gxi
    ));
    p.push(format!("<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" class=\"gauge-cap\">GXI 综合感知指数</text>", cx, cy - 12.0));
    p.push("</svg>".into());
    p.join("")
}

fn trend_svg(window: &[Value]) -> String {
    let (w, h) = (1100.0_f64, 224.0_f64);
    let (left, right, top, bottom) = (48.0_f64, 18.0_f64, 30.0_f64, 58.0_f64);
    let pw = w - left - right;
    let ph = h - top - bottom;
    let n = window.len().max(1) as f64;
    let y = |g: f64| -> f64 { top + (1.0 - g) * ph };
    let x = |i: usize| -> f64 { left + pw * (i as f64 + 0.5) / n };
    let mut p: Vec<String> = vec![format!(
        "<svg viewBox=\"0 0 {} {}\" class=\"trend\" role=\"img\" aria-label=\"近 {} 天 GXI 与 Alert 走势\">",
        w as i32, h as i32, window.len()
    )];
    let bands = [(0.0, 0.50, ALERT_HEX[3]), (0.50, 0.70, ALERT_HEX[2]), (0.70, 0.85, ALERT_HEX[1]), (0.85, 1.0, ALERT_HEX[0])];
    for (g0, g1, col) in bands {
        p.push(format!(
            "<rect x=\"{}\" y=\"{:.1}\" width=\"{}\" height=\"{:.1}\" fill=\"{}\" opacity=\"0.07\"/>",
            left,
            y(g1),
            pw,
            y(g0) - y(g1),
            col
        ));
    }
    for g in [0.50_f64, 0.70, 0.85, 1.0] {
        p.push(format!(
            "<line x1=\"{}\" y1=\"{:.1}\" x2=\"{}\" y2=\"{:.1}\" stroke=\"#d9d3c4\" stroke-width=\"1\" stroke-dasharray=\"3 4\"/>",
            left,
            y(g),
            w - right,
            y(g)
        ));
        p.push(format!(
            "<text x=\"{}\" y=\"{:.1}\" class=\"axis-num\" text-anchor=\"end\">{:.2}</text>",
            left - 8.0,
            y(g) + 4.0,
            g
        ));
    }
    p.push(format!(
        "<line x1=\"{}\" y1=\"{:.1}\" x2=\"{}\" y2=\"{:.1}\" stroke=\"#c9c2b2\" stroke-width=\"1\"/>",
        left,
        y(0.0),
        w - right,
        y(0.0)
    ));
    let pts: Vec<String> = window
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let g = fval(d, "gxi").unwrap_or(0.0);
            format!("{:.1},{:.1}", x(i), y(g))
        })
        .collect();
    p.push(format!(
        "<polyline points=\"{}\" fill=\"none\" stroke=\"#2e6b4f\" stroke-width=\"2.5\" stroke-linejoin=\"round\"/>",
        pts.join(" ")
    ));
    for (i, d) in window.iter().enumerate() {
        let g = fval(d, "gxi").unwrap_or(0.0);
        let a = alert_idx(ival(d, "alert"));
        let rr = if i + 1 == window.len() { 6.0 } else { 4.5 };
        p.push(format!(
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{}\" fill=\"{}\" stroke=\"#fff\" stroke-width=\"1.5\"/>",
            x(i), y(g), rr, ALERT_HEX[a]
        ));
        p.push(format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" class=\"trend-val\">{:.2}</text>",
            x(i), y(g) - 11.0, g
        ));
        let md = sval(d, "date");
        let md = md.get(5..).unwrap_or(&md);
        let today = if i + 1 == window.len() { " · 今日" } else { "" };
        p.push(format!(
            "<text x=\"{:.1}\" y=\"{}\" text-anchor=\"middle\" class=\"trend-date\">{}{}</text>",
            x(i), h - 34.0, md, today
        ));
        p.push(format!(
            "<rect x=\"{:.1}\" y=\"{}\" width=\"44\" height=\"17\" rx=\"8.5\" fill=\"{}\" stroke=\"{}55\"/>",
            x(i) - 22.0, h - 26.0, ALERT_BG[a], ALERT_HEX[a]
        ));
        p.push(format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" class=\"trend-chip\" style=\"fill:{}\">A{} · {}</text>",
            x(i), h - 13.5, ALERT_HEX[a], ival(d, "alert"), xi_short(&sval(d, "dominant"))
        ));
    }
    p.push("</svg>".into());
    p.join("")
}

// ---------------------------------------------------------------------------
// 页面
// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// 视觉组件（2026-12-18）：球形热力图 + 龙卷风图（首页给普通人看的图）
// ---------------------------------------------------------------------------

/// 分位 → 十六进制颜色（深绿 #2e7d54 → 黄 #d6a828 → 深红 #b3261e 连续插值）
fn pct_hex(p: f64) -> String {
    let p = p.clamp(0.0, 100.0);
    let (a, b, t) = if p <= 50.0 {
        ((46.0, 125.0, 84.0), (214.0, 168.0, 40.0), p / 50.0)
    } else {
        ((214.0, 168.0, 40.0), (179.0, 38.0, 30.0), (p - 50.0) / 50.0)
    };
    format!(
        "#{:02x}{:02x}{:02x}",
        (a.0 + (b.0 - a.0) * t).round() as i32,
        (a.1 + (b.1 - a.1) * t).round() as i32,
        (a.2 + (b.2 - a.2) * t).round() as i32
    )
}

/// 环形（球形）四象分位热力图：四象限=四象，由内到外=窗口各日，底色=分位色带。
/// 无 SVG <defs> 也成立：直接填每格实色 + 球面高光用径向渐变（同文档内唯一 id）。
fn sphere_svg(window: &[Value], dominant: &str) -> String {
    // 2026-12-20：与 Python 端同步——字号放大后重排几何：球体上移、标题让出三行、图例分两行不重叠
    let n = window.len().max(1);
    let (cx, cy) = (340.0_f64, 360.0_f64);
    let (r0, r1) = (68.0_f64, 196.0_f64);
    let th = (r1 - r0) / n as f64;
    let gap = 3.0_f64;
    let span = 78.0_f64;
    let xiangs = [("wind", "风象", -90.0_f64), ("rain", "雨象", 0.0), ("thunder", "雷象", 90.0), ("electric", "电象", 180.0)];
    let ann = |rin: f64, rout: f64, a0: f64, a1: f64| -> String {
        let (a0r, a1r) = (a0.to_radians(), a1.to_radians());
        let (x0, y0) = (cx + rout * a0r.cos(), cy + rout * a0r.sin());
        let (x1, y1) = (cx + rout * a1r.cos(), cy + rout * a1r.sin());
        let (x2, y2) = (cx + rin * a1r.cos(), cy + rin * a1r.sin());
        let (x3, y3) = (cx + rin * a0r.cos(), cy + rin * a0r.sin());
        format!("M{:.0} {:.0}A{:.0} {:.0} 0 0 1 {:.0} {:.0}L{:.0} {:.0}A{:.0} {:.0} 0 0 0 {:.0} {:.0}Z",
            x0, y0, rout, rout, x1, y1, x2, y2, rin, rin, x3, y3)
    };
    let h = (cy + r1 + 152.0) as i32;
    let mut o: Vec<String> = Vec::new();
    o.push(format!("<svg viewBox=\"0 0 680 {}\" class=\"sphere\" role=\"img\" aria-label=\"四象分位球形热力图：7 天 x 4 象\">", h));
    o.push("<title>四象分位球形热力图</title><desc>环形热力图：上风、右雨、下雷、左电四个象限；由内到外每一圈为近 7 天的一天；底色深绿=低分位、黄=中位、深红=高分位。</desc>".into());
    o.push(format!("<defs><radialGradient id=\"sphg\" cx=\"35%\" cy=\"28%\" r=\"78%\"><stop offset=\"0\" stop-color=\"#ffffff\" stop-opacity=\".50\"/><stop offset=\".55\" stop-color=\"#ffffff\" stop-opacity=\".05\"/><stop offset=\"1\" stop-color=\"#000000\" stop-opacity=\".16\"/></radialGradient><linearGradient id=\"cgrad\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\"><stop offset=\"0\" stop-color=\"#2e7d54\"/><stop offset=\".5\" stop-color=\"#d6a828\"/><stop offset=\"1\" stop-color=\"#b3261e\"/></linearGradient></defs>"));
    o.push(format!("<text x=\"40\" y=\"40\" fill=\"#1f2a24\" font-size=\"18\" font-weight=\"600\">四象 · 分位球形热力图（近 {} 天）</text>", n));
    o.push("<text x=\"40\" y=\"68\" fill=\"#6b6a60\" font-size=\"13\">上风 · 右雨 · 下雷 · 左电；由内到外 = 从最早到今日</text>".into());
    o.push("<text x=\"40\" y=\"92\" fill=\"#6b6a60\" font-size=\"13\">底色：深绿低分位 → 黄 → 深红高分位</text>".into());
    for (i, w) in window.iter().enumerate() {
        let rin = r0 + i as f64 * th + gap / 2.0;
        let rout = r0 + (i + 1) as f64 * th - gap / 2.0;
        let xi_map = w.get("xiang");
        for (x, _cn, ang) in xiangs {
            let (a0, a1) = (ang - span / 2.0, ang + span / 2.0);
            let d = ann(rin, rout, a0, a1);
            let (fill, pct, qen) = match xi_map.and_then(|m| m.get(x)) {
                Some(v) => {
                    let qen = bval(v, "quantile_enabled");
                    let pct = fval(v, "pct").unwrap_or(0.0);
                    let fill = if qen { pct_hex(pct) } else { "#e8e3d6".to_string() };
                    (fill, pct, qen)
                }
                None => ("#e8e3d6".to_string(), 0.0, false),
            };
            o.push(format!("<path d=\"{}\" fill=\"{}\" stroke=\"#fffdf8\" stroke-width=\"1.2\"/>", d, fill));
            if i + 1 == n && qen {
                let mid = ang.to_radians();
                let rm = (rin + rout) / 2.0;
                let tx = cx + rm * mid.cos();
                let ty = cy + rm * mid.sin() + 5.0;
                let deep = pct < 12.0 || pct > 78.0;
                let tc = if deep { "#ffffff" } else { "#1f2a24" };
                o.push(format!("<text x=\"{:.0}\" y=\"{:.0}\" text-anchor=\"middle\" fill=\"{}\" font-size=\"13\" font-weight=\"600\">P{:.0}</text>", tx, ty, tc, pct));
            }
        }
    }
    o.push(format!("<circle cx=\"{}\" cy=\"{}\" r=\"{:.0}\" fill=\"url(#sphg)\" pointer-events=\"none\"/>", cx, cy, r1 + 2.0));
    o.push(format!("<circle cx=\"{}\" cy=\"{}\" r=\"{:.0}\" fill=\"none\" stroke=\"#e4ded0\" stroke-width=\"0.5\"/>", cx, cy, r1 + 2.0));
    for (_x, cn, ang) in xiangs {
        let a = ang.to_radians();
        let (lx, ly) = (cx + (r1 + 26.0) * a.cos(), cy + (r1 + 26.0) * a.sin());
        let dom_mark = if dominant == _x { " ★" } else { "" };
        o.push(format!("<text x=\"{:.0}\" y=\"{:.0}\" text-anchor=\"middle\" fill=\"#1f2a24\" font-size=\"13\" font-weight=\"600\">{}{}</text>", lx, ly + 6.0, cn, dom_mark));
    }
    o.push(format!("<circle cx=\"{}\" cy=\"{}\" r=\"{:.0}\" fill=\"#fffdf8\" stroke=\"#e4ded0\" stroke-width=\"0.5\"/>", cx, cy, r0 - 8.0));
    o.push(format!("<text x=\"{}\" y=\"{:.0}\" text-anchor=\"middle\" fill=\"#6b6a60\" font-size=\"13\">今日主导</text>", cx, cy - 6.0));
    let dom_cn = match dominant {
        "wind" => "风象",
        "rain" => "雨象",
        "thunder" => "雷象",
        "electric" => "电象",
        _ => "—",
    };
    o.push(format!("<text x=\"{}\" y=\"{:.0}\" text-anchor=\"middle\" fill=\"#1f2a24\" font-size=\"19\" font-weight=\"700\">{}</text>", cx, cy + 20.0, dom_cn));
    let ly = cy + r1 + 58.0;
    let step = 540.0 / n as f64;
    for (i, w) in window.iter().enumerate() {
        let xx = 100.0 + (i as f64 + 0.5) * step;
        let dt = sval(w, "date");
        let lbl = if i + 1 == n { "今日".to_string() } else { dt.get(5..).unwrap_or(&dt).to_string() };
        o.push(format!("<circle cx=\"{:.0}\" cy=\"{:.0}\" r=\"4\" fill=\"#6b6a60\" stroke=\"#e4ded0\" stroke-width=\"0.5\"/>", xx - 16.0, ly - 6.0));
        o.push(format!("<text x=\"{:.0}\" y=\"{:.0}\" fill=\"#6b6a60\" font-size=\"13\">{}</text>", xx - 6.0, ly, lbl));
    }
    let ly2 = ly + 26.0;
    o.push(format!("<text x=\"40\" y=\"{:.0}\" fill=\"#6b6a60\" font-size=\"13\">深绿 · 低分位</text>", ly2 + 6.0));
    o.push(format!("<text x=\"640\" y=\"{:.0}\" text-anchor=\"end\" fill=\"#6b6a60\" font-size=\"13\">高分位 · 深红</text>", ly2 + 6.0));
    o.push(format!("<rect x=\"40\" y=\"{:.0}\" width=\"600\" height=\"16\" rx=\"8\" fill=\"url(#cgrad)\"/>", ly2 + 14.0));
    for (tx, lab, anc) in [(40.0, "P0", "start"), (340.0, "P50", "middle"), (490.0, "P75", "middle"), (580.0, "P90", "middle"), (640.0, "P100", "end")] {
        o.push(format!("<line x1=\"{:.1}\" y1=\"{:.0}\" x2=\"{:.1}\" y2=\"{:.0}\" stroke=\"#e4ded0\" stroke-width=\"0.5\"/>", tx, ly2 + 36.0, tx, ly2 + 42.0));
        o.push(format!("<text x=\"{:.1}\" y=\"{:.0}\" text-anchor=\"{}\" fill=\"#6b6a60\" font-size=\"13\">{}</text>", tx, ly2 + 64.0, anc, lab));
    }
    o.push("</svg>".into());
    o.join("")
}

/// 四象驱动分项龙卷风图：每项横向出柱，绿色向右=正贡献，红色向左=负贡献；按最大项归一。
/// 2026-12-20：字号放大后行高 20→27，标题区加高，徽章加宽，避免标签相碰。
fn tornado_svg(drv: &Value, dominant: &str) -> String {
    let xi = jget(drv, "xiang");
    let blocks = [("rain", "雨象"), ("electric", "电象"), ("wind", "风象"), ("thunder", "雷象")];
    let mut y = 0.0_f64;
    let cx = 392.0_f64;
    let scale = 118.0_f64;
    let mut body: Vec<String> = Vec::new();
    for (x, cn) in blocks {
        let info = jget(xi, x);
        let mut terms: Vec<(String, f64)> = jarr(info, "terms")
            .iter()
            .map(|t| {
                let raw = sval(t, "name");
                let short = raw.split(' ').next().unwrap_or(&raw).split('（').next().unwrap_or(&raw).trim().to_string();
                (short, fval(t, "value").unwrap_or(0.0))
            })
            .collect();
        terms.sort_by(|a, b| b.1.abs().partial_cmp(&a.1.abs()).unwrap_or(std::cmp::Ordering::Equal));
        let mx = terms.iter().map(|t| t.1.abs()).fold(1e-9_f64, f64::max);
        let a = ival(info, "alert");
        let ok = bval(info, "quantile_enabled");
        let (pbg, pfg) = match a {
            0 => ("#e7f0ea", "#2e7d54"),
            1 => ("#fbf1d9", "#b07d12"),
            2 => ("#f6ddd4", "#c2571a"),
            _ => ("#f9e0dd", "#b3261e"),
        };
        let qe = if ok { format!("P{:.0}", fval(info, "pct").unwrap_or(0.0)) } else { "分位未启用".to_string() };
        body.push(format!("<text x=\"40\" y=\"{:.0}\" fill=\"#1f2a24\" font-size=\"13\" font-weight=\"700\">{}</text>", y + 18.0, cn));
        body.push(format!("<text x=\"96\" y=\"{:.0}\" fill=\"#6b6a60\" font-size=\"13\">{} · {}</text>", y + 18.0, f(fval(info, "value"), 2), qe));
        let pg = if dominant == x { format!("Alert {} 主导", a) } else { format!("Alert {}", a) };
        body.push(format!("<rect x=\"540\" y=\"{:.0}\" width=\"104\" height=\"24\" rx=\"12\" fill=\"{}\"/>", y + 1.0, pbg));
        body.push(format!("<text x=\"592\" y=\"{:.0}\" text-anchor=\"middle\" fill=\"{}\" font-size=\"13\" font-weight=\"600\">{}</text>", y + 18.0, pfg, pg));
        y += 32.0;
        let all_zero = terms.iter().all(|t| t.1.abs() < 1e-9);
        if !ok && all_zero {
            body.push(format!("<rect x=\"40\" y=\"{:.0}\" width=\"604\" height=\"32\" rx=\"6\" fill=\"#f1ede2\"/>", y + 2.0));
            body.push(format!("<text x=\"54\" y=\"{:.0}\" fill=\"#6b6a60\" font-size=\"13\">本象分项均为 0（无驱动样本，仅阈值判级）</text>", y + 24.0));
            y += 42.0;
            continue;
        }
        let span = terms.len() as f64 * 27.0 + 3.0;
        body.push(format!("<line x1=\"{:.0}\" y1=\"{:.0}\" x2=\"{:.0}\" y2=\"{:.0}\" stroke=\"#e4ded0\" stroke-width=\"0.5\"/>", cx, y, cx, y + span));
        for (nm, v) in &terms {
            let w = v.abs() / mx * scale;
            if v.abs() < 1e-9 {
                body.push(format!("<text x=\"{:.0}\" y=\"{:.0}\" fill=\"#6b6a60\" font-size=\"13\" font-family=\"Consolas,monospace\">0.000</text>", cx + 6.0, y + 20.0));
            } else if *v > 0.0 {
                body.push(format!("<rect x=\"{:.0}\" y=\"{:.0}\" width=\"{:.1}\" height=\"18\" rx=\"2\" fill=\"#2e7d54\" fill-opacity=\".85\"/>", cx, y + 4.0, w.max(2.5)));
                body.push(format!("<text x=\"{:.0}\" y=\"{:.0}\" fill=\"#1f2a24\" font-size=\"13\" font-family=\"Consolas,monospace\">+{:.3}</text>", cx + w + 6.0, y + 20.0, v));
            } else {
                body.push(format!("<rect x=\"{:.0}\" y=\"{:.0}\" width=\"{:.1}\" height=\"18\" rx=\"2\" fill=\"#b3261e\" fill-opacity=\".85\"/>", cx - w, y + 4.0, w.max(2.5)));
                body.push(format!("<text x=\"{:.0}\" y=\"{:.0}\" text-anchor=\"end\" fill=\"#1f2a24\" font-size=\"13\" font-family=\"Consolas,monospace\">−{:.3}</text>", cx - w - 6.0, y + 20.0, v.abs()));
            }
            body.push(format!("<text x=\"40\" y=\"{:.0}\" fill=\"#6b6a60\" font-size=\"13\">{}</text>", y + 20.0, esc(nm)));
            y += 27.0;
        }
        y += 8.0;
    }
    let h = (y + 96.0) as i32;
    let mut o: Vec<String> = Vec::new();
    o.push(format!("<svg viewBox=\"0 0 680 {}\" class=\"tornado\" role=\"img\" aria-label=\"四象驱动分项龙卷风图\">", h));
    o.push("<title>四象驱动分项龙卷风图</title><desc>每个分项一条横向柱：绿色向右为推高驱动值的正贡献，红色向左为压低驱动值的负贡献。</desc>".into());
    o.push("<text x=\"40\" y=\"34\" fill=\"#1f2a24\" font-size=\"18\" font-weight=\"600\">四象驱动 · 分项龙卷风图</text>".into());
    o.push("<text x=\"40\" y=\"60\" fill=\"#6b6a60\" font-size=\"13\">每行 = 一个分项贡献值；绿色向右推高驱动值，红色向左压低驱动值</text>".into());
    o.push(format!("<g transform=\"translate(0,78)\">{}</g></svg>", body.join("")));
    o.join("")
}

pub fn render_dashboard(result: &Value) -> String {
    let snap = jget(result, "snapshot");
    let drv = jget(result, "drivers");
    let gxi = jget(result, "gxi");
    let dec = jget(result, "decision");
    let prof = jget(result, "profile");
    let meta = jget(result, "meta");
    let clim = jget(result, "climatology");
    let window = jarr(result, "window");
    let alert = ival(dec, "alert");
    // 特化派生视图（不进哈希）：06 卡片共用（A1 后单据「宋术建议」改读 decision.reversibility，不再读这里）
    let sp = jget(result, "specialize");

    let resp = match dec.get("response_h").and_then(|v| v.as_i64()) {
        Some(h) => format!("≤ {} h", h),
        None => "周期性（按农事历）".to_string(),
    };
    let tail = match alert {
        3 => "，需立即处置",
        2 => "，需按方案处置",
        1 => "，加密监测即可",
        _ => "",
    };
    let headline = format!(
        "今天驱动力在<b>{}</b>，植物<b>{}</b>{}",
        esc(&sval(drv, "dominant_cn")),
        esc(&sval(dec, "state_cn")),
        tail
    );

    // ---------- 四象行 ----------
    let xiang = jget(drv, "xiang");
    let dom = sval(drv, "dominant");
    let quants = jget(clim, "quantiles");
    let mut xiang_rows = String::new();
    for x in ["wind", "rain", "thunder", "electric"] {
        let info = jget(xiang, x);
        let a = ival(info, "alert");
        let is_dom = dom == x;
        let pct = fval(info, "pct").unwrap_or(0.0);
        let pct_label = if bval(info, "quantile_enabled") {
            format!("P{:.0}", pct)
        } else {
            "样本不足".to_string()
        };
        let q = jget(quants, x);
        let mut terms = String::new();
        for t in jarr(info, "terms") {
            terms.push_str(&format!(
                "<tr><td>{}</td><td class=\"num\">{}</td></tr>",
                esc(&sval(t, "name")),
                f(fval(t, "value"), 3)
            ));
        }
        let mut inputs_parts: Vec<String> = Vec::new();
        if let Some(inp) = info.get("inputs").and_then(|v| v.as_object()) {
            for (k, v) in inp {
                if let Some(n) = v.as_f64() {
                    inputs_parts.push(format!("{}={}", esc(k), f(Some(n), 3)));
                } else {
                    let txt = v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string());
                    inputs_parts.push(format!("{}={}", esc(k), esc(&txt)));
                }
            }
        }
        let inputs = inputs_parts.join(" · ");
        let mut reasons: Vec<String> = Vec::new();
        if ival(info, "alert_quantile") > 0 {
            let npos = if sval(q, "basis") == "positive" {
                format!("，有驱动日 {}", ival(q, "n_pos"))
            } else {
                String::new()
            };
            reasons.push(format!(
                "气候分位 {}（P75={} / P90={} / P97={}，n={}{}）",
                pct_label,
                f(fval(q, "p75"), 2),
                f(fval(q, "p90"), 2),
                f(fval(q, "p97"), 2),
                ival(q, "n_all"),
                npos
            ));
        }
        if ival(info, "alert_threshold") > 0 {
            reasons.push(sval(info, "reason"));
        }
        let reason_txt = if reasons.is_empty() {
            "未触发分位/阈值预警".to_string()
        } else {
            reasons.join("；")
        };
        let dom_cls = if is_dom { " dom" } else { "" };
        let dom_badge = if is_dom { "<span class=\"dom-badge\">主导</span>" } else { "" };
        let xiang_cn = match x {
            "wind" => "风象",
            "rain" => "雨象",
            "thunder" => "雷象",
            _ => "电象",
        };
        xiang_rows.push_str(&format!(
            "\n        <div class=\"xiang{dom_cls}\">\n          <div class=\"xiang-head\">\n            <div class=\"xiang-name\">{xiang_cn}{dom_badge}</div>\n            <div class=\"xiang-val\"><span class=\"num-lg\">{val}</span><span class=\"unit\">驱动值</span></div>\n            {pill}\n          </div>\n          <div class=\"pbar\" title=\"气候分位 {pct:.0}%\">\n            <div class=\"pbar-track\">\n              <span class=\"ptick\" style=\"left:75%\"></span><span class=\"ptick\" style=\"left:90%\"></span><span class=\"ptick\" style=\"left:97%\"></span>\n              <div class=\"pbar-fill\" style=\"width:{pct_w:.1}%;background:{acol}\"></div>\n            </div>\n            <div class=\"pbar-cap\"><span>气候分位 <b>{pct_label}</b></span><span>分位判级 {aq} · 阈值判级 {at}</span></div>\n          </div>\n          <div class=\"xiang-reason\">{reason}</div>\n          <details class=\"xiang-det\"><summary>分项拆解与输入</summary>\n            <table class=\"mini\"><thead><tr><th>分项</th><th class=\"num\">数值</th></tr></thead><tbody>{terms}</tbody></table>\n            <div class=\"inputs\">{inputs}</div>\n          </details>\n        </div>",
            dom_cls = dom_cls,
            xiang_cn = xiang_cn,
            dom_badge = dom_badge,
            val = f(fval(info, "value"), 2),
            pill = xi_pill(a),
            pct = pct,
            pct_w = pct.clamp(0.0, 100.0),
            acol = ALERT_HEX[alert_idx(a)],
            pct_label = pct_label,
            aq = ival(info, "alert_quantile"),
            at = ival(info, "alert_threshold"),
            reason = esc(&reason_txt),
            terms = terms,
            inputs = esc(&inputs),
        ));
    }

    // ---------- 通道卡片 ----------
    let chans = jget(gxi, "channels");
    let k_star = sval(gxi, "k_star");
    let mut ch_cards = String::new();
    for k in ["L", "C", "M", "T"] {
        let c = jget(chans, k);
        let s = c.get("S").and_then(|v| v.as_f64());
        match s {
            None => {
                ch_cards.push_str(&format!(
                    "<div class=\"ch none\"><div class=\"ch-name\">{}</div><div class=\"ch-s\">—</div><div class=\"ch-meta\">无可用观测</div></div>",
                    ch_cn(k)
                ));
            }
            Some(sv) => {
                let col = if sv >= 0.85 {
                    ALERT_HEX[0]
                } else if sv >= 0.70 {
                    ALERT_HEX[1]
                } else if sv >= 0.50 {
                    ALERT_HEX[2]
                } else {
                    ALERT_HEX[3]
                };
                let star = if k_star == k { " star" } else { "" };
                let star_badge = if k_star == k {
                    "<span class=\"star\" title=\"主导通道（拉低 GXI 最多）\">主导</span>"
                } else {
                    ""
                };
                ch_cards.push_str(&format!(
                    "\n        <div class=\"ch{star}\">\n          <div class=\"ch-name\">{name}{star_badge}</div>\n          <div class=\"ch-s\" style=\"color:{col}\">{sv:.2}</div>\n          <div class=\"ch-bar\"><div style=\"width:{w:.1}%;background:{col}\"></div></div>\n          <div class=\"ch-meta\">有效权重 α {alpha:.2}（原 {wst:.2} · 阶段 {ast:.2}）<br>观测覆盖 {cov:.0}%（{nobs}/{nact} 参数）</div>\n        </div>",
                    star = star,
                    name = ch_cn(k),
                    star_badge = star_badge,
                    col = col,
                    sv = sv,
                    w = sv * 100.0,
                    alpha = fval(c, "alpha").unwrap_or(0.0),
                    wst = fval(c, "W_stage").unwrap_or(0.0),
                    ast = fval(c, "alpha_stage").unwrap_or(0.0),
                    cov = fval(c, "coverage").unwrap_or(0.0) * 100.0,
                    nobs = ival(c, "n_obs"),
                    nact = ival(c, "n_active"),
                ));
            }
        }
    }

    // ---------- 参数表 ----------
    let mut param_rows = String::new();
    for r in jarr(gxi, "params") {
        let st = sval(r, "status");
        let cls = status_cls(&st);
        let value = r.get("value").and_then(|v| v.as_f64());
        let (val_txt, h_txt, bar, d_txt, note) = match value {
            None => (
                "—".to_string(),
                "—".to_string(),
                String::new(),
                "—".to_string(),
                sval(r, "status_note"),
            ),
            Some(v) => {
                let unit = sval(r, "unit");
                let val_txt = if unit.is_empty() || unit == "—" {
                    f(Some(v), 1)
                } else {
                    format!("{} {}", f(Some(v), 1), esc(&unit))
                };
                let h = fval(r, "h").unwrap_or(0.0);
                let h_txt = format!("{:.2}", h);
                let col = h_color(h);
                let bar = format!(
                    "<div class=\"hbar\"><div style=\"width:{:.0}%;background:{}\"></div></div>",
                    h.clamp(0.0, 1.0) * 100.0,
                    col
                );
                let d_txt = format!("{:.2}", fval(r, "d").unwrap_or(0.0));
                let mut note = sval(r, "status_note");
                if note.is_empty() {
                    if let Some(ov) = r.get("override_stage").and_then(|x| x.as_str()) {
                        note = format!("阶段覆盖 {}", ov);
                    }
                }
                if bval(r, "proxy") {
                    let ds = sval(r, "data_source");
                    note = format!("{}{}代理数据（{}）", note, if note.is_empty() { "" } else { "；" }, ds);
                }
                if bval(r, "proxy_capped") {
                    note.push_str(&format!(
                        "；越界偏差封顶 d={:.1}（原始 {:.2}）",
                        fval(r, "d").unwrap_or(0.0),
                        fval(r, "d_raw").unwrap_or(0.0)
                    ));
                }
                (val_txt, h_txt, bar, d_txt, note)
            }
        };
        if note.is_empty() {
            // keep empty
        }
        let rng = format!(
            "[{}, {}]",
            f(r.get("lo").and_then(|v| v.as_f64()), 1),
            match r.get("hi").and_then(|v| v.as_f64()) {
                Some(x) => f(Some(x), 1),
                None => "∞".to_string(),
            }
        );
        let w_eff = f(fval(r, "w_eff"), 3);
        let note_html = if note.is_empty() {
            String::new()
        } else {
            format!("<div class=\"pnote\">{}</div>", esc(&note))
        };
        param_rows.push_str(&format!(
            "\n        <tr class=\"p-{cls}\">\n          <td><span class=\"pid\">{pid}</span><div class=\"pname\">{pname}<span class=\"ch-tag ch-{ch}\">{ch}</span></div><div class=\"pnote\">{prov}</div></td>\n          <td class=\"num\">{val_txt}</td>\n          <td class=\"num\">{rng}</td>\n          <td><div class=\"hcell\"><span class=\"num\">{h_txt}</span>{bar}</div></td>\n          <td class=\"num\">{d_txt}</td>\n          <td><span class=\"chip chip-{cls}\">{st}</span>{note_html}</td>\n          <td class=\"num\">{w_eff}</td>\n        </tr>",
            cls = cls,
            pid = esc(&sval(r, "id")),
            pname = esc(&sval(r, "name")),
            ch = esc(&sval(r, "channel")),
            prov = esc(&sval(r, "provenance")),
            val_txt = val_txt,
            rng = rng,
            h_txt = h_txt,
            bar = bar,
            d_txt = d_txt,
            st = esc(&st),
            note_html = note_html,
            w_eff = w_eff,
        ));
    }

    // ---------- 动作卡 ----------
    let mut action_cards = String::new();
    for a in jarr(dec, "actions") {
        let kind = if sval(a, "kind") == "input_declaration" {
            "需求声明 → 药疗"
        } else {
            "田间动作"
        };
        let kind_cls = if sval(a, "kind") == "input_declaration" { "decl" } else { "field" };
        let reasons: Vec<String> = jarr(a, "reasons")
            .iter()
            .map(|x| format!("<li>{}</li>", esc(x.as_str().unwrap_or(""))))
            .collect();
        let mut targets = String::new();
        let ts = jarr(a, "targets");
        if !ts.is_empty() {
            let mut trs = String::new();
            for t in ts {
                trs.push_str(&format!(
                    "<tr><td>{}</td><td class='num'>{} {}</td><td class='num'><b>→ {} {}</b></td></tr>",
                    esc(&sval(t, "name")),
                    f(fval(t, "value"), 1),
                    esc(&sval(t, "unit")),
                    f(fval(t, "target"), 1),
                    esc(&sval(t, "unit"))
                ));
            }
            targets = format!(
                "<table class='mini'><thead><tr><th>靶参数</th><th class='num'>当前</th><th class='num'>目标（ρ=0.25）</th></tr></thead><tbody>{}</tbody></table>",
                trs
            );
        }
        let demand = if a.get("demand").and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false) {
            format!("<div class=\"demand\">{}</div>", esc(&sval(a, "demand")))
        } else {
            String::new()
        };
        let exec_h_txt = match a.get("exec_h").and_then(|v| v.as_i64()) {
            Some(n) if n > 0 => format!("≤ {} h", n),
            _ => "—".to_string(),
        };
        let targets_or = if targets.is_empty() {
            "<div class=\"muted\">按动作库目标执行（无单参数靶值）</div>".to_string()
        } else {
            targets
        };
        action_cards.push_str(&format!(
            "\n        <div class=\"act {kind_cls}\">\n          <div class=\"act-head\">\n            <span class=\"seq\">{seq}</span>\n            <span class=\"code\">{code}</span>\n            <span class=\"act-name\">{name}</span>\n            <span class=\"kind {kind_cls}\">{kind}</span>\n            {pit}\n          </div>\n          <div class=\"act-grid\">\n            <div><span class=\"k\">触发依据</span><ul class=\"reasons\">{reasons}</ul></div>\n            <div><span class=\"k\">目标 / 执行</span>{targets_or}</div>\n            <div class=\"act-meta\">\n              <div><span class=\"k\">响应时限</span><b>{resp}</b></div>\n              <div><span class=\"k\">执行完成</span><b>{exec_h}</b></div>\n              <div><span class=\"k\">确认方式</span><b>{confirm}</b></div>\n              <div><span class=\"k\">执行者</span><b>{executor}</b></div>\n              <div><span class=\"k\">单据</span><b>{doc_type}</b></div>\n            </div>\n          </div>\n          {demand}\n          <div class=\"act-foot\"><span class=\"k\">守卫</span>{guard}<span class=\"sep\">·</span><span class=\"k\">验收</span>{acceptance}<span class=\"sep\">·</span><span class=\"k\">副作用</span>{side_effect}</div>\n        </div>",
            kind_cls = kind_cls,
            seq = esc(&sval(a, "seq")),
            code = esc(&sval(a, "code")),
            name = esc(&sval(a, "name")),
            kind = esc(kind),
            pit = pill(alert, &sval(a, "priority")),
            reasons = reasons.join(""),
            targets_or = targets_or,
            resp = esc(&resp),
            exec_h = exec_h_txt,
            confirm = esc(&sval(a, "confirm")),
            executor = esc(&sval(a, "executor")),
            doc_type = esc(&sval(a, "doc_type")),
            demand = demand,
            guard = esc(&sval(a, "guard")),
            acceptance = esc(&sval(a, "acceptance")),
            side_effect = esc(&sval(a, "side_effect")),
        ));
    }

    let mut routine_items = String::new();
    for r in jarr(dec, "routine") {
        routine_items.push_str(&format!(
            "<li><b>{}</b><span>{}</span></li>",
            esc(&sval(r, "name")),
            esc(&sval(r, "note"))
        ));
    }
    let mut actions_block = String::new();
    if !action_cards.is_empty() {
        actions_block.push_str(&format!("<div class=\"acts\">{}</div>", action_cards));
    }
    if !routine_items.is_empty() {
        actions_block.push_str(&format!(
            "<div class=\"routine\"><div class=\"k\">常规 / 归档项</div><ul>{}</ul></div>",
            routine_items
        ));
    }
    let sup = jarr(dec, "suppressed_actions");
    // 2026-12-21（A1）：抑制原因分两组——宋术可逆性闸门（reason 以「宋术可逆性=」开头）单独成组；
    // 其余仍按场景过滤展示（地块 scene 过滤设施专有动作）。
    let mut scene_sup: Vec<&Value> = Vec::new();
    let mut rev_sup: Vec<&Value> = Vec::new();
    for s in sup {
        if sval(s, "reason").starts_with("宋术可逆性=") {
            rev_sup.push(s);
        } else {
            scene_sup.push(s);
        }
    }
    if !scene_sup.is_empty() {
        let mut sup_items = String::new();
        for s in &scene_sup {
            let sub = sval(s, "substitute");
            let tail = if sub.is_empty() {
                "当前场景不适用，已过滤".to_string()
            } else {
                format!("改用 {}", esc(&sub))
            };
            sup_items.push_str(&format!(
                "<li><b>{} {}</b><span>{}专有 → {}</span></li>",
                esc(&sval(s, "code")),
                esc(&sval(s, "name")),
                scene_cn(&sval(s, "scene")),
                tail
            ));
        }
        actions_block.push_str(&format!(
            "<div class=\"routine\"><div class=\"k\">场景过滤（按地块 scene 过滤设施专有动作）</div><ul>{}</ul></div>",
            sup_items
        ));
    }
    if !rev_sup.is_empty() {
        let mut rev_items = String::new();
        for s in &rev_sup {
            rev_items.push_str(&format!(
                "<li><b>{} {}</b><span>{}</span></li>",
                esc(&sval(s, "code")),
                esc(&sval(s, "name")),
                esc(&sval(s, "reason"))
            ));
        }
        actions_block.push_str(&format!(
            "<div class=\"routine\"><div class=\"k\">宋术闸门（可逆性=局部止损/放弃改种 → 停止增量投入或仅归档）</div><ul>{}</ul></div>",
            rev_items
        ));
    }
    let caveats = jarr(dec, "data_caveats");
    if !caveats.is_empty() {
        let mut cav_items = String::new();
        for c in caveats {
            let cap = if bval(c, "proxy_capped") {
                format!(
                    "d 原始 {:.2} → 封顶 {:.1}",
                    fval(c, "d_raw").unwrap_or(0.0),
                    fval(c, "d_used").unwrap_or(0.0)
                )
            } else {
                format!("d={:.2}", fval(c, "d_used").unwrap_or(0.0))
            };
            cav_items.push_str(&format!(
                "<li><b>{}</b><span>代理数据 {}：{}（{}）；确认前请现场实测复核</span></li>",
                esc(&sval(c, "name")),
                esc(&sval(c, "data_source")),
                esc(&sval(c, "status")),
                cap
            ));
        }
        actions_block.push_str(&format!(
            "<div class=\"routine\"><div class=\"k\">数据口径提示（代理数据降级）</div><ul>{}</ul></div>",
            cav_items
        ));
    }
    if action_cards.is_empty() && routine_items.is_empty() && sup.is_empty() && caveats.is_empty() {
        actions_block = "<div class=\"muted\">无动作</div>".to_string();
    }

    // ---------- 单据 ----------
    // A1 全量接入（2026-12-21）：decide() 已读宋术可逆性（动作/单据闸门），decision["reversibility"] 进哈希；
    // 单据卡按 decision.reversibility 渲染（宋术 §6.2.2 / 药疗 §7.3 / 华术 §7.3）：
    //   RESCUE 全力抢救——维持抢救动作；CONTAIN 局部止损——停止增量投入（投入品需求声明已抑制）；
    //   STOP 放弃/改种——无介入，仅记录归档。
    let rev = jget(dec, "reversibility");
    let rev_code = sval(rev, "code");
    let sh: Option<(&str, &str, &str)> = match rev_code.as_str() {
        "RESCUE" => Some((ALERT_HEX[0], "全力抢救", "维持现有 Alert 决策，动作/单据不变")),
        "CONTAIN" => Some((ALERT_HEX[1], "局部止损", "停止增量投入；投入品需求声明已抑制，止损与改种并行")),
        "STOP" => Some((ALERT_HEX[3], "放弃/改种", "无介入，仅记录归档（华术 A 单口径）")),
        _ => None,
    };
    let mut order_cards = String::new();
    for o in jarr(dec, "orders") {
        let acts: Vec<String> = jarr(o, "actions").iter().map(|x| x.as_str().unwrap_or("").to_string()).collect();
        let parent = o.get("parent_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("—");
        let resp_o = match o.get("response_h").and_then(|v| v.as_i64()) {
            Some(h) => format!("≤ {} h", h),
            None => "周期性".to_string(),
        };
        let acts_txt = if acts.is_empty() { String::new() } else { format!(" · 动作 {}", acts.join(", ")) };
        let shadow_line = if sval(o, "type") == "Y-E" && ival(o, "alert_level") >= 3 {
            match sh {
                Some((col, cn, note)) => format!(
                    "\n          <div class=\"order-meta\" style=\"color:{col}\"><span class=\"k\">宋术建议</span><b>{cn}</b> · {note} <span class=\"pnote\">（宋术闸门：V={:.3}，ΔV={:+.3}）</span></div>",
                    fval(rev, "V").unwrap_or(0.0),
                    fval(rev, "delta").unwrap_or(0.0)
                ),
                None => String::new(),
            }
        } else {
            String::new()
        };
        order_cards.push_str(&format!(
            "\n        <div class=\"order\">\n          <div class=\"order-top\"><span class=\"otype\">{otype}</span><span class=\"oname\">{oname}</span><span class=\"oid\">{oid}</span></div>\n          <div class=\"order-meta\">优先级 <b>{prio}</b> · Alert <b>{lvl}</b> · 响应 {resp_o} · 确认 {confirm}</div>\n          <div class=\"order-meta\">对象 {target} · {stage} · 参数集群 {pc}</div>\n          <div class=\"order-meta\">上级单 {parent}{acts_txt}</div>{shadow_line}\n        </div>",
            otype = esc(&sval(o, "type")),
            oname = esc(&sval(o, "type_name")),
            oid = esc(&sval(o, "order_id")),
            prio = esc(&sval(o, "priority")),
            lvl = ival(o, "alert_level"),
            resp_o = esc(&resp_o),
            confirm = esc(&sval(o, "confirm")),
            target = esc(&sval(o, "target")),
            stage = esc(&sval(o, "stage")),
            pc = esc(&sval(o, "param_cluster")),
            parent = esc(parent),
            acts_txt = esc(&acts_txt),
        ));
    }
    let orders_block = if order_cards.is_empty() {
        "<div class=\"muted\">S0 降级：不签发单据</div>".to_string()
    } else {
        order_cards
    };

    // ---------- 气候分位表 ----------
    let mut q_rows = String::new();
    for x in ["wind", "rain", "thunder", "electric"] {
        let q = jget(quants, x);
        let info = jget(xiang, x);
        let basis = if sval(q, "basis") == "positive" { "有驱动日" } else { "全部日" };
        let xcn = match x {
            "wind" => "风象",
            "rain" => "雨象",
            "thunder" => "雷象",
            _ => "电象",
        };
        q_rows.push_str(&format!(
            "<tr><td>{}</td><td class='num'>{}</td><td class='num'>{}</td><td class='num'>{}</td><td class='num'>{}</td><td class='num'>{}</td><td class='num'>{} / {}（{}）</td><td class='num'>{}</td></tr>",
            xcn,
            f(fval(info, "value"), 2),
            f(fval(q, "p50"), 2),
            f(fval(q, "p75"), 2),
            f(fval(q, "p90"), 2),
            f(fval(q, "p97"), 2),
            ival(q, "n_all"),
            ival(q, "n_pos"),
            basis,
            ival(info, "alert_quantile")
        ));
    }

    let site = sval(snap, "site_name");
    let crop = sval(prof, "crop_name");
    let date = sval(snap, "date");
    let notes_join = jarr(snap, "notes").iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("；");
    let notes_extra = if notes_join.is_empty() {
        String::new()
    } else {
        format!(" 备注：{}", esc(&notes_join))
    };
    let persistence = prof.get("persistence").and_then(|v| v.as_f64()).unwrap_or(2.0);
    let alert_band = format!(
        "Alert = max(Alert_QiYang, Alert_GXI, Alert_override) = max({}, {}, {}) → <b>{}</b> · {}",
        ival(drv, "alert_d"),
        ival(gxi, "alert_gxi"),
        ival(gxi, "alert_override"),
        alert,
        esc(&sval(jget(dec, "hysteresis"), "note"))
    );
    let resp_txt = if dec.get("response_h").map(|v| v.is_null()).unwrap_or(true) {
        "周期性（按农事历）".to_string()
    } else {
        format!("≤ {} h", ival(dec, "response_h"))
    };
    let first_order = jarr(dec, "orders")
        .first()
        .map(|o| sval(o, "order_id"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "S0 降级 · 无单据".to_string());

    let mut h = String::new();
    h.push_str("<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    h.push_str(&format!(
        "<title>气阳 × 光相 · 植物版看板 · {} {} {}</title>\n<style>{}</style>\n</head>\n<body>\n<div class=\"wrap\">\n",
        esc(&site), esc(&crop), esc(&date), CSS
    ));

    // 顶部品牌 + meta
    h.push_str(&format!(
        "  <header class=\"top\">\n    <div class=\"brand\"><span class=\"dot\"></span>徐农分气阳 × 光相<em>植物版最小闭环引擎 v0</em></div>\n    <div class=\"meta\"><span id=\"liveclock\" class=\"liveclock\" title=\"本机实时时间\">--:--:--</span> · 数据源 {} · 作物包 {}</div>\n  </header>\n",
        esc(&sval(meta, "source_name")),
        esc(&sval(prof, "pack_id"))
    ));
    // 情景回放 + SSE
    h.push_str("  <nav class=\"replay\" aria-label=\"情景回放\">\n    <span class=\"replay-label\">情景回放</span>\n    <select id=\"replay-select\" title=\"选择历史评估日回放（读 /api/runs）\"><option value=\"\">加载中…</option></select>\n    <a class=\"replay-btn\" id=\"replay-go\" href=\"#\" onclick=\"var v=document.getElementById('replay-select').value;if(v)location.href=v;return false;\">回放</a>\n    <a class=\"replay-btn\" href=\"/\">回到最新</a>\n    <a class=\"replay-btn\" href=\"/api/backup?download=1\" title=\"在线备份 SQLite 到本地并校验哈希链\">备份 DB</a>\n    <span class=\"replay-live\" id=\"sse-state\" title=\"SSE 实时状态\">SSE 连接中…</span>\n    <span class=\"replay-label\" style=\"margin-left:auto\">动作回执</span>\n    <span id=\"receipts\" class=\"replay-receipts\">—</span>\n  </nav>\n");
    h.push_str(&REPLAY_JS.replace("GENPH", &esc(&sval(meta, "generated_at"))));

    // hero
    let eyebrow = format!(
        "{} · {} · {}",
        esc(&site),
        esc(&crop),
        esc(&sval(snap, "stage_name"))
    );
    let gxi_v = fval(gxi, "gxi").unwrap_or(0.0);
    h.push_str(&format!(
        "\n  <div class=\"newdata\" id=\"newdata\"><span>有新数据，页面可刷新。</span><button type=\"button\" onclick=\"location.reload()\">刷新</button></div>\n"
    ));
    h.push_str(&format!(
        "\n  <section class=\"hero card\">\n    <div class=\"hero-main\">\n      <div class=\"eyebrow\">{}（GDD {} ℃·d <span class=\"ann\" title=\"积温：把每天高于作物起点的温度累加起来，用来看作物长到哪一步\">?</span>）</div>\n      <h1>{}</h1>\n      <p class=\"sub\">播种 {} · 春化累积 {} ℃·d <span class=\"ann\" title=\"春化：冬小麦需要经历一段低温才能正常抽穗开花\">?</span> · 数据质量 {}（缺测率 {:.1}%）</p>\n      <div class=\"hero-tags\">\n        <span class=\"tag\" style=\"background:{};color:{};border-color:{}55;font-weight:700\">Alert {} · {}<small>体系等级 0–3</small></span>\n        <span class=\"tag\">优先级 <b>{}</b><small>P0 最急</small></span>\n        <span class=\"tag\">响应时限 <b>{}</b><small>多久内要动</small></span>\n        <span class=\"tag\">确认 <b>{}</b><small>谁拍板</small></span>\n        <span class=\"tag mono\">{}<small>单据号</small></span>\n      </div>\n    </div>\n    <div class=\"hero-gauge\">{}</div>\n  </section>\n",
        eyebrow,
        f(fval(snap, "gdd_cum"), 0),
        headline,
        esc(&sval(snap, "sowing_date")),
        f(fval(snap, "vern_cdd"), 0),
        esc(&sval(snap, "data_quality")),
        fval(snap, "missing_rate").unwrap_or(0.0) * 100.0,
        ALERT_BG[alert_idx(alert)],
        ALERT_HEX[alert_idx(alert)],
        ALERT_HEX[alert_idx(alert)],
        alert,
        esc(&sval(dec, "state_cn")),
        esc(&sval(dec, "priority")),
        esc(&resp_txt),
        esc(&sval(dec, "confirm")),
        esc(&first_order),
        gauge_svg(gxi_v, alert, 0.85, 0.70, 0.50),
    ));

    // 2026-12-18：首页给普通人看 —— 先大白话三句话 + 球形热力图/龙卷风图，专业明细全部后置。
    // 大白话：担心程度 / 为什么 / 做什么
    let worry = match alert {
        3 => ("立刻处理", "#b3261e", "#f9e0dd"),
        2 => ("需要处理", "#c2571a", "#f6ddd4"),
        1 => ("留意观察", "#b07d12", "#fbf1d9"),
        _ => ("不用担心", "#2e7d54", "#e7f0ea"),
    };
    let dom = sval(drv, "dominant");
    let dom_cn = sval(drv, "dominant_cn");
    let dom_pct = fval(jget(jget(drv, "xiang"), &dom), "pct").unwrap_or(0.0);
    let dom_reason = {
        let r = sval(jget(jget(drv, "xiang"), &dom), "reason");
        if r.is_empty() { format!("近期同期少见（气象分位 P{:.0}）", dom_pct) } else { r }
    };
    let plain_why = format!(
        "外部环境主要在<b>{}</b>上异常：{}。作物当前<b>{}</b>（综合感受分 {:.2}，满分 1）。",
        esc(&dom_cn), esc(&dom_reason), esc(&sval(dec, "state_cn")), fval(gxi, "gxi").unwrap_or(0.0)
    );
    let mut plain_do = String::new();
    let acts = jarr(dec, "actions");
    if acts.is_empty() {
        if jarr(dec, "routine").is_empty() {
            plain_do.push_str("暂无必须处理的动作，按常规农事安排即可。");
        } else {
            plain_do.push_str("没有紧急动作；按常规做：");
            let names: Vec<String> = jarr(dec, "routine").iter().take(3).map(|r| sval(r, "name")).collect();
            plain_do.push_str(&esc(&names.join("、")));
        }
    } else {
        let names: Vec<String> = acts.iter().take(3).map(|a| sval(a, "name")).collect();
        plain_do.push_str(&format!(
            "今天建议做 {} 件事：<b>{}</b>。响应时限 <b>{}</b>，{}。",
            acts.len(),
            esc(&names.join("、")),
            esc(&resp_txt),
            esc(&sval(dec, "confirm"))
        ));
    }

    // 01 今天怎么样（普通人视角）
    let dom_pct_txt = format!("{} P{:.0}", dom_cn, dom_pct);
    h.push_str(&format!(
        "\n  <section>\n    <div class=\"sec-head\"><span class=\"sec-num\">01</span><h2>今天怎么样 · 一眼看懂</h2><span class=\"hint\">先看结论，再看图；专业明细在下方 03–07 节</span></div>\n    <div class=\"hero-layout\">\n      <div class=\"hconcl\" style=\"border:1px solid {wcol}66;background:{wbg}\">\n        <div class=\"hconcl-k\" style=\"color:{wcol}\">今天的结论</div>\n        <div class=\"hconcl-v\" style=\"color:{wcol}\">{worry}</div>\n        <div class=\"hconcl-s\">{why}</div>\n        <div class=\"hconcl-s\">{do}</div>\n        <div class=\"hconcl-row\">\n          <div class=\"pcard\" style=\"border-color:{wcol}33;background:#ffffffcc\">\n            <div class=\"pcard-k\">要不要担心</div>\n            <div class=\"pcard-v\" style=\"color:{wcol};font-size:21px\">{worry}</div>\n            <div class=\"pcard-s\">当前等级：{alert} 级 · {state}</div>\n          </div>\n          <div class=\"pcard\" style=\"border-color:var(--line);background:#ffffffcc\">\n            <div class=\"pcard-k\">为什么</div>\n            <div class=\"pcard-s\">{why}</div>\n          </div>\n          <div class=\"pcard\" style=\"border-color:var(--line);background:#ffffffcc;grid-column:1 / -1\">\n            <div class=\"pcard-k\">要做什么</div>\n            <div class=\"pcard-s\">{do}</div>\n          </div>\n        </div>\n      </div>\n      <div class=\"card box\" style=\"padding:10px\">{sphere}</div>\n    </div>\n    <div class=\"grid2\" style=\"margin-top:12px\">\n      <div class=\"card box\">{tornado}</div>\n      <div class=\"card box\">\n        <div class=\"k\">这几个数字是什么？<span class=\"ann\" title=\"把专业指标翻译成人话：越靠上越接近正常，越靠下越要留意\">?</span></div>\n        <table class=\"mini gloss-tbl\" style=\"min-width:0\">\n          <thead><tr><th>指标</th><th class=\"num\">当前</th><th>白话解释</th></tr></thead>\n          <tbody>\n            <tr><td><b>GXI</b> <span class=\"ann\" title=\"植物综合感受分，0–1，越高越舒服\">?</span></td><td class=\"num\"><b>{gxi:.2}</b></td><td class=\"pnote gloss\">植物的综合舒服程度（0–1），≥0.85 舒服，0.70–0.85 偏强，0.50–0.70 异常，&lt;0.50 严重</td></tr>\n            <tr><td><b>Alert</b> <span class=\"ann\" title=\"预警等级：取驱动、GXI、越界三者里最严重的\">?</span></td><td class=\"num\"><b>{alert} 级</b></td><td class=\"pnote gloss\">综合预警：0 正常 / 1 偏强 / 2 异常 / 3 极端</td></tr>\n            <tr><td><b>气候分位</b> <span class=\"ann\" title=\"今年今天的值和过去 10 年同期比，排在什么位置；P90 表示比九成的年份都强\">?</span></td><td class=\"num\"><b>{dom_pct}</b></td><td class=\"pnote gloss\">和过去十年同期比排在哪：P75 以上算偏强，P90 以上异常，P97 以上极端</td></tr>\n            <tr><td><b>响应时限</b> <span class=\"ann\" title=\"从出结果起，多久之内要动手\">?</span></td><td class=\"num\"><b>{resp}</b></td><td class=\"pnote gloss\">从出结果起多久内要做完（越急时限越短）</td></tr>\n          </tbody>\n        </table>\n      </div>\n    </div>\n  </section>\n",
        wcol = worry.1,
        wbg = worry.2,
        worry = worry.0,
        alert = alert,
        state = esc(&sval(dec, "state_cn")),
        why = plain_why,
        do = plain_do,
        sphere = sphere_svg(window, &dom),
        tornado = tornado_svg(drv, &dom),
        gxi = gxi_v,
        dom_pct = esc(&dom_pct_txt),
        resp = esc(&resp_txt),
    ));

    // 02 该做什么 + 单据（普通人最关心的行动项，紧跟首页）
    h.push_str(&format!(
        "\n  <section>\n    <div class=\"sec-head\"><span class=\"sec-num\">02</span><h2>该做什么 · 动作清单与单据</h2><span class=\"hint\">{}</span></div>\n    <div class=\"card box\">\n      {}\n      <div class=\"k\" style=\"margin-top:16px\">单据（气阳 §H.2 派生链）</div>\n      <div class=\"orders\">{}</div>\n    </div>\n  </section>\n",
        alert_band, actions_block, orders_block
    ));

    // 03 植物感受（专业）
    h.push_str(&format!(
        "\n  <section>\n    <div class=\"sec-head\"><span class=\"sec-num\">03</span><h2>植物感受 · 光相四维感知与 GXI</h2><span class=\"hint\">专业明细 · 光相 §D.3 健康分 → 通道分 → 物候加权 GXI · λ={}（{}）</span></div>\n    <div class=\"card box gxi-wrap\">\n      <div class=\"chans\">{}</div>\n      <div class=\"table-wrap\">\n        <table class=\"ptable\">\n          <thead><tr><th>参数（出处）</th><th class=\"num\">观测值</th><th class=\"num\">适宜范围</th><th class=\"num\">健康分 h</th><th class=\"num\">偏离度 d</th><th>状态</th><th class=\"num\">有效权重</th></tr></thead>\n          <tbody>{}</tbody>\n        </table>\n      </div>\n      <div class=\"inputs\">D_dev（加权偏离度）= <b>{:.3}</b> · PWI（植物福利指数）= <b>{:.3}</b> · 观测覆盖（α 权重口径）= <b>{:.1}%</b> · 主导通道 = <b>{}</b> · 分档：Alert_GXI={}（GXI 分档 {} / D_dev 分档 {} / 越界覆盖 {}）</div>\n    </div>\n  </section>\n",
        fval(gxi, "lambda").map(|v| format!("{}", v)).unwrap_or_else(|| "—".into()),
        esc(&sval(gxi, "gx_stage_name")),
        ch_cards,
        param_rows,
        fval(gxi, "ddev").unwrap_or(0.0),
        fval(gxi, "pwi").unwrap_or(0.0),
        fval(gxi, "coverage").unwrap_or(0.0) * 100.0,
        esc(&if k_star.is_empty() { "无（各通道均无拉低）".to_string() } else { k_star.clone() }),
        ival(gxi, "alert_gxi"),
        ival(gxi, "alert_gxi_band"),
        ival(gxi, "alert_ddev"),
        ival(gxi, "alert_override"),
    ));

    // 04 四象驱动明细（专业）
    h.push_str(&format!(
        "\n  <section>\n    <div class=\"sec-head\"><span class=\"sec-num\">04</span><h2>四象驱动 · 今天驱动力在哪一象</h2><span class=\"hint\">专业明细 · 气阳 §3.3 四象驱动算子 · 气候分位 P75/P90/P97（{} ±{} 天，n={}）</span></div>\n    <div>{}</div>\n  </section>\n",
        esc(&sval(clim, "years")),
        ival(clim, "half_window_days"),
        ival(clim, "n_days"),
        xiang_rows
    ));

    // 05 走势
    h.push_str(&format!(
        "\n  <section>\n    <div class=\"sec-head\"><span class=\"sec-num\">05</span><h2>近 {} 天走势 · 滞回与持续</h2><span class=\"hint\">专业明细 · 升级即时；降级需连续 n=2 次满足 GXI ≥ 阈值 + 0.02 且无越界</span></div>\n    <div class=\"card box\">{}</div>\n  </section>\n",
        window.len(),
        trend_svg(window)
    ));

    // 06 特化模块（2026-12-18/19）：华术五相 + 药疗六象 + 宋术消亡诊断（派生视图，读 result["specialize"]，不进哈希）
    let hs = jget(sp, "huashu");
    let yl = jget(sp, "yaoliao");
    let ss = jget(sp, "songshu");
    let yz = jget(sp, "yangzhai");
    h.push_str("\n  <section>\n    <div class=\"sec-head\"><span class=\"sec-num\">06</span><h2>特化模块 · 华术介入 · 药疗六象 · 宋术消亡诊断 · 阳宅体检</h2><span class=\"hint\">派生视图（不进哈希）· 华术 Φ₂ 外部（五相介入）· 药疗 Φ₂ 内部（六象辨证，只给需求声明）· 宋术 Φ₁ 内部（五维消亡诊断）· 阳宅 Φ₃ 外部（环境设计体检，部分 AHI 不评级）</span></div>\n    <div class=\"grid2\">");
    // 华术
    if hs.is_object() && !hs.get("error").is_some() {
        let cn = |k: &str| -> &'static str {
            match k {
                "hu" => "虎相·急救", "lu" => "鹿相·精准", "xiong" => "熊相·持续",
                "yuan" => "猿相·协同", "he" => "鹤相·调和", _ => "",
            }
        };
        let sa = jget(hs, "stage_alpha");
        let mut bars = String::new();
        for k in ["hu", "lu", "xiong", "yuan", "he"] {
            let v = fval(sa, k).unwrap_or(0.0);
            bars.push_str(&format!(
                "<div class=\"ch\"><div class=\"ch-name\">{}</div><div class=\"ch-s\" style=\"font-size:21px\">{:.2}</div><div class=\"ch-bar\"><div style=\"width:{:.0}%;background:#2e6b4f\"></div></div></div>",
                cn(k), v, v * 100.0
            ));
        }
        let mut gates = String::new();
        for g in jarr(hs, "gates") {
            gates.push_str(&format!("<li>{}</li>", esc(&sval(g, "rule"))));
        }
        if gates.is_empty() {
            gates.push_str("<li>无窗口门控触发</li>");
        }
        h.push_str(&format!(
            "<div class=\"card box\"><div class=\"k\">华术 · 五相介入（{}主导）</div><div class=\"chans\" style=\"grid-template-columns:repeat(5,1fr)\">{}</div><div class=\"routine\"><div class=\"k\">四象窗口门控（气阳→介入时机）</div><ul>{}</ul></div></div>",
            esc(&sval(hs, "dominant_phase_cn")), bars, gates
        ));
    } else {
        h.push_str("<div class=\"card box\"><div class=\"k\">华术</div><div class=\"muted\">华术未运行</div></div>");
    }
    // 药疗
    if yl.is_object() && !yl.get("error").is_some() {
        let six = jget(yl, "six");
        let cn6 = |k: &str| -> &'static str {
            match k {
                "cold" => "寒象", "heat" => "热象", "def" => "虚象", "exc" => "实象",
                "surf" => "表象", "inner" => "里象", _ => "",
            }
        };
        let mut bars = String::new();
        for k in ["cold", "heat", "def", "exc", "surf", "inner"] {
            let v = fval(six, k).unwrap_or(0.0);
            let col = if v < 0.5 { "#2e6b4f" } else if v < 1.0 { "#b07d12" } else { "#b3261e" };
            bars.push_str(&format!(
                "<div class=\"ch\"><div class=\"ch-name\">{}</div><div class=\"ch-s\" style=\"font-size:21px\">{:.2}</div><div class=\"ch-bar\"><div style=\"width:{:.0}%;background:{}\"></div></div></div>",
                cn6(k), v, v / 2.0 * 100.0, col
            ));
        }
        let mut mods = String::new();
        for m in jarr(yl, "modules") {
            mods.push_str(&format!("<li><b>{}</b> · {}：{}</li>", esc(&sval(m, "role")), esc(&sval(m, "target")), esc(&sval(m, "demand"))));
        }
        if mods.is_empty() {
            mods.push_str("<li>六象平衡，无需配伍</li>");
        }
        let mut hints = String::new();
        for hh in jarr(yl, "hints") {
            hints.push_str(&format!("<li>{}</li>", esc(&sval(hh, "text"))));
        }
        let hint_html = if hints.is_empty() { String::new() } else { format!("<div class=\"k\" style=\"margin-top:8px\">配伍提示</div><ul>{}</ul>", hints) };
        h.push_str(&format!(
            "<div class=\"card box\"><div class=\"k\">药疗 · 六象辨证（{} · 偏失度 {:.2} · {}）</div><div class=\"chans\" style=\"grid-template-columns:repeat(3,1fr)\">{}</div><div class=\"routine\"><div class=\"k\">君臣佐使 · 需求声明（不指定产品与剂量）</div><ul>{}</ul>{}</div></div>",
            esc(&sval(yl, "syndrome_cn")), fval(yl, "D").unwrap_or(0.0), esc(&sval(yl, "level")), bars, mods, hint_html
        ));
    } else {
        h.push_str("<div class=\"card box\"><div class=\"k\">药疗</div><div class=\"muted\">药疗未运行</div></div>");
    }
    h.push_str("</div>\n");
    // 宋术卡片（第三行，通栏）
    if ss.is_object() && !ss.get("error").is_some() {
        let d = jget(ss, "D");
        let w = jget(ss, "W");
        let e = jget(ss, "evidence");
        let rev = sval(ss, "reversibility");
        let rev_col = match rev.as_str() {
            "RESCUE" => "#2e7d54",
            "CONTAIN" => "#b07d12",
            "STOP" => "#b3261e",
            _ => "#6b6a60",
        };
        let mut cands = String::new();
        for c in jarr(d, "candidates").iter().take(3) {
            cands.push_str(&format!(
                "<li><b>{}</b> · 后验 {:.2} <span class=\"pnote\">{}</span></li>",
                esc(&sval(c, "name")), fval(c, "posterior").unwrap_or(0.0), esc(&sval(c, "evidence"))
            ));
        }
        if cands.is_empty() {
            cands.push_str("<li>无气象/土壤/光可推断的致死因子（证据不足）</li>");
        }
        let m = jget(ss, "M");
        let t = jget(ss, "T");
        let i = jget(ss, "I");
        h.push_str(&format!(
            "<div class=\"card box\" style=\"margin-top:12px\"><div class=\"k\">宋术 · 消亡诊断（V={:.3} · {} · 可逆性：<b style=\"color:{}\">{}</b>）</div><div class=\"chans\" style=\"grid-template-columns:repeat(3,1fr)\"><div class=\"ch\"><div class=\"ch-name\">死亡方式</div><div class=\"ch-s\" style=\"font-size:14px\">{}</div><div class=\"ch-meta\">{}</div></div><div class=\"ch\"><div class=\"ch-name\">时序</div><div class=\"ch-s\" style=\"font-size:14px\">Δ {:+.3}</div><div class=\"ch-meta\">{}</div></div><div class=\"ch\"><div class=\"ch-name\">损伤微观</div><div class=\"ch-s\" style=\"font-size:14px\">{:.2}</div><div class=\"ch-meta\">{} · 受害覆盖 {:.0}%</div></div></div><div class=\"routine\"><div class=\"k\">致死因子候选（后验 Top-3）</div><ul>{}</ul><div class=\"k\" style=\"margin-top:8px\">证据链 {:.2} · 置信度 {:.2} · {}</div><div class=\"pnote\">{}</div><div class=\"pnote\">A1 全量接入（2026-12-21）：可逆性已进 decide——RESCUE 全力抢救 / CONTAIN 局部止损（停止增量投入，投入品需求声明抑制）/ STOP 放弃改种（仅记录归档）；Alert 等级语义不变。</div></div></div>",
            fval(ss, "V").unwrap_or(0.0),
            esc(&sval(ss, "V_trend")),
            rev_col,
            esc(&sval(ss, "reversibility_cn")),
            esc(&sval(m, "name")), esc(&sval(m, "text")),
            fval(ss, "delta").unwrap_or(0.0), esc(&sval(t, "text")),
            fval(w, "max_ratio").unwrap_or(0.0),
            if bval(w, "any_beyond_crit") { "已达临界" } else { "未达临界" },
            fval(i, "coverage").unwrap_or(0.0) * 100.0,
            cands,
            fval(e, "chain").unwrap_or(0.0), fval(e, "confidence").unwrap_or(0.0), esc(&sval(e, "grade")),
            esc(&sval(ss, "note")),
        ));
    } else {
        h.push_str("<div class=\"card box\" style=\"margin-top:12px\"><div class=\"k\">宋术</div><div class=\"muted\">宋术未运行</div></div>");
    }
    // 阳宅卡片（第四行，通栏）
    if yz.is_object() && !yz.get("error").is_some() {
        let dims = jget(yz, "dims");
        let mut dbars = String::new();
        for (k, nm) in [("S", "空间秩序"), ("O", "环境适配"), ("Q", "气场流动"), ("M", "材质感知")] {
            let dd = jget(dims, k);
            let cv = fval(dd, "coverage").unwrap_or(0.0) * 100.0;
            if let Some(sc) = fval(dd, "score") {
                let col = if sc >= 78.0 { "#2e7d54" } else if sc >= 60.0 { "#b07d12" } else { "#b3261e" };
                dbars.push_str(&format!("<div class=\"ch\"><div class=\"ch-name\">{}</div><div class=\"ch-s\" style=\"font-size:21px\">{:.1}</div><div class=\"ch-bar\"><div style=\"width:{:.0}%;background:{}\"></div></div><div class=\"ch-meta\">覆盖 {:.0}%</div></div>", nm, sc, sc, col, cv));
            } else {
                dbars.push_str(&format!("<div class=\"ch\"><div class=\"ch-name\">{}</div><div class=\"ch-s\" style=\"font-size:14px;color:#6b6a60\">待录入</div><div class=\"ch-meta\">覆盖 {:.0}%</div></div>", nm, cv));
            }
        }
        let inds = jget(yz, "indicators");
        let mut irows = String::new();
        if let Some(obj) = inds.as_object() {
            for (_k, ind) in obj {
                let band = sval(ind, "band");
                let chip = if band == "适宜" { "chip-ok" } else if band == "临界" || band == "警戒" || band == "严重超限" { "chip-warn" } else { "chip-mute" };
                let val = ind.get("value").and_then(|v| v.as_f64()).map(|v| format!("{:.1}", v)).unwrap_or_else(|| "—".into());
                let sc = ind.get("score").and_then(|v| v.as_f64()).map(|v| format!("{:.0}", v)).unwrap_or_else(|| "—".into());
                irows.push_str(&format!("<tr><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td><span class=\"chip {}\">{}</span></td><td class=\"pnote\" style=\"text-align:left\">{}</td></tr>",
                    esc(&sval(ind, "name")), val, sc, chip, esc(&band), esc(&sval(ind, "source"))));
            }
        }
        let mut adv = String::new();
        for a in jarr(yz, "advice") {
            if let Some(t) = a.as_str() {
                adv.push_str(&format!("<li>{}</li>", esc(t)));
            }
        }
        if adv.is_empty() {
            adv.push_str("<li>暂无明显短板</li>");
        }
        let mut todo = String::new();
        for t in jarr(yz, "todo") {
            if !todo.is_empty() { todo.push('、'); }
            todo.push_str(&sval(t, "code"));
        }
        if todo.is_empty() { todo.push_str("无"); }
        let ahi_txt = fval(yz, "AHI").map(|v| format!("{:.1}", v)).unwrap_or_else(|| "—".into());
        let pn = sval(yz, "partial_note");
        h.push_str(&format!(
            "<div class=\"card box\" style=\"margin-top:12px\"><div class=\"k\">阳宅 · 环境设计体检（AHI {} · 覆盖 {:.0}% · {}）</div><div class=\"chans\" style=\"grid-template-columns:repeat(4,1fr)\">{}</div>{}<div class=\"routine\" style=\"margin-top:8px\"><div class=\"k\">一级指标（6 项代理 + 7 项小单）</div><div class=\"table-wrap\"><table class=\"ptable\" style=\"min-width:520px\"><thead><tr><th>指标</th><th class=\"num\">值</th><th class=\"num\">分</th><th>判定</th><th>来源</th></tr></thead><tbody>{}</tbody></table></div><div class=\"k\" style=\"margin-top:8px\">待录入（{} 项）</div><div class=\"pnote\">{}</div><div class=\"k\" style=\"margin-top:8px\">阳宅单建议</div><ul>{}</ul></div></div>",
            ahi_txt, fval(yz, "coverage").unwrap_or(0.0) * 100.0, esc(&sval(yz, "grade")), dbars,
            if pn.is_empty() { String::new() } else { format!("<div class=\"pnote\" style=\"margin-top:4px\">{}</div>", esc(&pn)) },
            irows, jarr(yz, "todo").len(), esc(&todo), adv
        ));
    } else {
        h.push_str("<div class=\"card box\" style=\"margin-top:12px\"><div class=\"k\">阳宅</div><div class=\"muted\">阳宅未运行</div></div>");
    }
    h.push_str("  </section>\n");

    // 05 动作状态机（执行链）— 与旧版 render 同内容（2026-12-16 状态机区块），用浅色表格样式
    let au = jget(result, "audit");
    let state_events: Vec<&Value> = jarr(au, "events")
        .iter()
        .filter(|e| {
            matches!(
                sval(e, "type").as_str(),
                "CMD_CONFIRMED" | "ACTION_EXECUTED" | "ACTION_CLOSED" | "CMD_EXPIRED"
            )
        })
        .collect();
    let chain_info = result.get("chain").and_then(|c| c.get("action_states")).and_then(|v| v.as_array());
    h.push_str("\n  <section>\n    <div class=\"sec-head\"><span class=\"sec-num\">07</span><h2>动作状态机（执行链）</h2><span class=\"hint\">DRAFT → CONFIRMED → EXECUTED → CLOSED / → EXPIRED · 状态事件追加到同一哈希链</span></div>\n    <div class=\"card box\">");
    if state_events.is_empty() && chain_info.is_none() {
        h.push_str("<div class=\"muted\">尚无状态事件：动作停留在 DRAFT（已签发待确认）。确认 / 执行 / 完结 / 过期会作为 CMD_CONFIRMED / ACTION_EXECUTED / ACTION_CLOSED / CMD_EXPIRED 事件追加到同一条哈希链。</div>");
    } else {
        if let Some(rows) = chain_info {
            h.push_str("<div class=\"table-wrap\"><table class=\"ptable\" style=\"min-width:760px\"><thead><tr><th>状态</th><th>动作键</th><th>动作</th><th>确认方式</th><th class=\"num\">响应时限</th><th>确认时限</th><th>最新事件</th></tr></thead><tbody>");
            for r in rows {
                let st = sval(r, "state");
                let cls = match st.as_str() {
                    "CLOSED" => "ok",
                    "EXECUTED" => "ok",
                    "CONFIRMED" => "warn",
                    "EXPIRED" => "bad",
                    _ => "mute",
                };
                let latest = match (r.get("latest_event_id").and_then(|v| v.as_str()), r.get("latest_seq").and_then(|v| v.as_i64())) {
                    (Some(e), Some(s)) => format!("#{} {}", s, e),
                    _ => "—".to_string(),
                };
                let resp_h = r.get("response_h").and_then(|v| v.as_i64()).map(|h| format!("{}h", h)).unwrap_or_else(|| "—".into());
                h.push_str(&format!(
                    "<tr><td><span class=\"chip chip-{}\">{}</span></td><td class=\"num\" style=\"text-align:left\">{}</td><td>{}</td><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"mono\" style=\"font-family:Consolas,Menlo,monospace;font-size:13px\">{}</td></tr>",
                    cls,
                    esc(&st),
                    esc(&sval(r, "key")),
                    esc(&sval(r, "name")),
                    esc(&sval(r, "confirm")),
                    esc(&resp_h),
                    esc(r.get("deadline_utc").and_then(|v| v.as_str()).unwrap_or("—")),
                    esc(&latest),
                ));
            }
            h.push_str("</tbody></table></div>");
        }
        if !state_events.is_empty() {
            h.push_str("<div class=\"table-wrap\" style=\"margin-top:10px\"><table class=\"ptable\" style=\"min-width:760px\"><thead><tr><th class=\"num\">seq</th><th>事件</th><th>类型</th><th>动作键</th><th>迁移</th><th>t_utc</th><th>parent_id</th></tr></thead><tbody>");
            for ev in &state_events {
                let pe = ev.get("payload").cloned().unwrap_or(Value::Null);
                h.push_str(&format!(
                    "<tr><td class=\"num\">{}</td><td>{}</td><td><span class=\"chip chip-warn\">{}</span></td><td>{}</td><td>{} → {}</td><td class=\"num\" style=\"text-align:left\">{}</td><td>{}</td></tr>",
                    ival(ev, "seq"),
                    esc(&sval(ev, "event_id")),
                    esc(&sval(ev, "type")),
                    esc(&sval(&pe, "action_key")),
                    esc(&sval(&pe, "from_state")),
                    esc(&sval(&pe, "to_state")),
                    esc(ev.get("t_utc").and_then(|v| v.as_str()).unwrap_or("—")),
                    esc(ev.get("parent_id").and_then(|v| v.as_str()).unwrap_or("—")),
                ));
            }
            h.push_str("</tbody></table></div>");
        }
        // 审计哈希链摘要（事件数/链头/时钟）
        h.push_str(&format!(
            "<div class=\"inputs\" style=\"margin-top:10px\">审计：事件 {} · 时钟 {}/{} · 链头 <span class=\"mono\" style=\"font-family:Consolas,Menlo,monospace\">{}</span></div>",
            ival(au, "event_count"),
            esc(&sval(jget(au, "clock"), "source")),
            esc(&sval(jget(au, "clock"), "quality")),
            esc(&sval(au, "head_hash")),
        ));
    }
    h.push_str("</div>\n  </section>\n");

    // footer
    h.push_str(&format!(
        "\n  <section class=\"foot\">\n    <div class=\"card notes\">\n      <h3>口径与出处</h3>\n      <ul>\n        <li>四象驱动算子：气阳 §3.3.1–§3.3.4；风象 u 取日最大风速，VPD 由日均温/日均 RH 计算；雨象 P(t) 取日均降水强度；雷象热害用日最高温、冷害用日最低温；电象 PAR 取当日峰值辐射换算。</li>\n        <li>预警分位：气阳 §I.4.1（&lt;P75→0；P75–P90→1；P90–P97→2；&gt;P97→3）；复合触发 +1（上限 3）且需持续 {} 个周期；源文阈值见 §I.4.2（S1）。</li>\n        <li>GXI：光相 §D.3.1 健康分（临界值处 h=0.5）→ §D.3.2 通道分与物候混合 α_k=(1−λ)W_k+λ·α_k^(s) → 分档 ≥0.85/0.70/0.50；Alert=max(Alert_GXI, Alert_D)。</li>\n        <li>动作：光相 §D.4 动作库；目标值 clip(v, lo+ρr, hi−ρr)，ρ={}；投入品只给“需求声明”，不指定产品与剂量。</li>\n        <li>单据与时限：气阳 §H.2（Y-F→Y-W→Y-O / Y-E）；Alert 2 响应时限取较严值 4h（光相 §D.3.4，气阳 ≤6h）。</li>\n      </ul>\n    </div>\n    <div class=\"card notes\">\n      <h3>气候分位与数据口径</h3>\n      <div class=\"table-wrap\" style=\"margin-bottom:8px\">\n        <table class=\"mini qtable\" style=\"min-width:0\">\n          <thead><tr><th>象</th><th class=\"num\">驱动值</th><th class=\"num\">P50</th><th class=\"num\">P75</th><th class=\"num\">P90</th><th class=\"num\">P97</th><th class=\"num\">样本<br>全/驱</th><th class=\"num\">判级</th></tr></thead>\n          <tbody>{}</tbody>\n        </table>\n      </div>\n      <ul>\n        <li>数据源：{}（Open-Meteo forecast / archive API），拉取时间 {}；评估窗口 {} 天。</li>\n        <li>零膨胀的象（旱季雨象/雷象）分位在“有驱动日”内计算；有驱动日样本 &lt; 10 时不启用分位判级，只用阈值判级。</li>\n        <li>缺测率 &gt; 20% 降级 S0 判定（QYP-L0-G-13）；本次缺测率 {:.1}%。</li>\n        <li>未观测参数（根际 NO₃⁻、根际 pH）不参与 GXI 加权；CO₂ 取大气本底 420 ppm；土壤含水量为 ERA5 0–7cm 折算的田间持水量百分比（代理）；UV 缺测时 UV 项按 0 计。{}</li>\n        <li>参数集群：{} · {}</li>\n      </ul>\n    </div>\n  </section>\n",
        persistence as i64,
        fval(prof, "rho").map(|v| format!("{:.2}", v)).unwrap_or_else(|| "0.25".into()),
        q_rows,
        esc(&sval(meta, "source_name")),
        esc(&sval(meta, "fetched_at")),
        window.len(),
        fval(snap, "missing_rate").unwrap_or(0.0) * 100.0,
        notes_extra,
        esc(&sval(prof, "pack_id")),
        esc(&sval(prof, "status")),
    ));

    h.push_str(&format!(
        "\n  <div class=\"footer\">\n    徐农分气阳 × 光相 · 植物版最小闭环引擎 v0 · 生成于 {} · 确定性纯函数链路（无大模型算数）<br>\n    原文依据：《徐农分气阳》§3.3 / §H.2 / §I.4 ·《徐农分光相》§D.3 / §D.4 / §E.4.3 / §E.5\n  </div>\n</div>\n</body>\n</html>\n",
        esc(&sval(meta, "generated_at"))
    ));
    h
}

/// 情景回放 + 动作回执 + SSE（同源相对路径；API 不可用时仅影响回放/状态文字，看板本体可读）。
const REPLAY_JS: &str = "  <script>\n  (function(){\n    var sel=document.getElementById('replay-select');\n    fetch('/api/runs').then(function(r){return r.json();}).then(function(j){\n      var runs=j.runs||[]; sel.innerHTML='';\n      runs.forEach(function(x){\n        var v='/runs/'+(x.assess_date||x.run_id)+'/index.html';\n        var o=document.createElement('option'); o.value=v; o.textContent=(x.assess_date||x.run_id)+'  '+x.hour+':00 · Alert '+x.alert+' · '+x.run_id;\n        sel.appendChild(o);\n      });\n      if(!runs.length){ sel.innerHTML='<option value=\"\">暂无历史 run</option>'; }\n    }).catch(function(){ sel.innerHTML='<option value=\"\">API 不可用</option>'; });\n    fetch('/api/receipts').then(function(r){return r.json();}).then(function(j){\n      var el=document.getElementById('receipts'); var rs=j.receipts||[];\n      if(!rs.length){ el.textContent='暂无回执（执行事件 CMD_ACK/ACTUATOR_ON/ACTUATOR_OFF/RECEIPT）'; return; }\n      el.textContent=rs.map(function(x){return x.assess_date+' '+x.type+' '+(x.event_id||'')+' '+x.action_key;}).join(' · ');\n    }).catch(function(){ document.getElementById('receipts').textContent='—'; });\n    if(window.EventSource){\n      var es=new EventSource('/api/stream');\n      var st=document.getElementById('sse-state');\n      es.onopen=function(){ st.textContent='SSE 在线'; st.className='replay-live ok'; };\n      es.onerror=function(){ st.textContent='SSE 断开'; st.className='replay-live bad'; };\n      es.onmessage=function(ev){ st.textContent='SSE 在线 · '+(ev.data||'').slice(0,80); };\n    } else { document.getElementById('sse-state').textContent='SSE 不支持'; }\n    // 2026-12-20：实时时钟（决策者看“现在几点”，不展示评估/观测时刻）\n    (function(){ var el=document.getElementById('liveclock'); if(!el) return; var p=function(n){return (n<10?'0':'')+n;}; var tick=function(){ var d=new Date(); el.textContent=d.getFullYear()+'-'+p(d.getMonth()+1)+'-'+p(d.getDate())+' '+p(d.getHours())+':'+p(d.getMinutes())+':'+p(d.getSeconds()); }; tick(); setInterval(tick,1000); })();\n    // 2026-12-20：动态感——每 60s 检查新评估、结论卡每 8s 呼吸一次\n    window.__qyGen='GENPH';\n    setInterval(function(){ fetch('/api/runs').then(function(r){return r.json();}).then(function(j){ var runs=j.runs||[]; if(!runs.length) return; var top=runs[0]; var cr=(top.created_at||'').replace(' ','T'); if(cr && window.__qyGen && cr > window.__qyGen.slice(0,19)){ var nd=document.getElementById('newdata'); if(nd) nd.className='newdata show'; } }).catch(function(){}); },60000);\n    setInterval(function(){ var el=document.querySelector('.hconcl'); if(el){ el.style.transition='box-shadow .6s'; el.style.boxShadow='0 0 0 6px rgba(46,125,84,.10)'; setTimeout(function(){ el.style.boxShadow=''; },900); } },8000);\n  })();\n  </script>\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn mini_result(realtime: bool) -> Value {
        use serde_json::json;
        let mut snap = json!({
            "site_name": "杭州", "date": "2026-12-18", "hour": 13, "assess_time": "2026-12-18 13:00",
            "stage_name": "分蘖期", "gdd_cum": 540.5, "vern_cdd": 120.0, "sowing_date": "2026-11-05",
            "data_quality": "正常", "missing_rate": 0.0, "notes": []
        });
        if realtime {
            snap["realtime"] = json!({"obs_time": "2026-12-18T13:30", "hour": 13, "fields": ["temperature_2m"]});
        }
        json!({
            "snapshot": snap,
            "drivers": {
                "alert_d": 2, "domast": 0, "dominant": "rain", "dominant_cn": "雨象",
                "xiang": {
                    "wind": {"value": 0.31, "pct": 4.0, "alert": 0, "alert_quantile": 0, "alert_threshold": 0, "quantile_enabled": true, "reason": "", "terms": [], "inputs": {}},
                    "rain": {"value": 0.32, "pct": 93.0, "alert": 2, "alert_quantile": 2, "alert_threshold": 0, "quantile_enabled": true, "reason": "", "terms": [], "inputs": {}},
                    "thunder": {"value": 0.0, "pct": 0.0, "alert": 0, "alert_quantile": 0, "alert_threshold": 0, "quantile_enabled": false, "reason": "", "terms": [], "inputs": {}},
                    "electric": {"value": 5.62, "pct": 29.7, "alert": 0, "alert_quantile": 0, "alert_threshold": 0, "quantile_enabled": true, "reason": "", "terms": [], "inputs": {}}
                }
            },
            "gxi": {
                "gxi": 0.735, "ddev": 0.44, "pwi": 0.84, "coverage": 0.78, "k_star": "L", "lambda": 0.5,
                "gx_stage_name": "营养生长期", "stage_name": "分蘖期",
                "alert_gxi": 2, "alert_gxi_band": 2, "alert_ddev": 1, "alert_override": 2,
                "channels": {
                    "L": {"S": 0.71, "W_stage": 0.3, "alpha": 0.29, "alpha_stage": 0.3, "coverage": 1.0, "n_active": 2, "n_obs": 2},
                    "C": {"S": 1.0, "W_stage": 0.3, "alpha": 0.28, "alpha_stage": 0.3, "coverage": 0.22, "n_active": 3, "n_obs": 1},
                    "M": {"S": 1.0, "W_stage": 0.15, "alpha": 0.15, "alpha_stage": 0.15, "coverage": 1.0, "n_active": 2, "n_obs": 2},
                    "T": {"S": 0.68, "W_stage": 0.25, "alpha": 0.27, "alpha_stage": 0.25, "coverage": 1.0, "n_active": 2, "n_obs": 2}
                },
                "params": [
                    {"id": "WHT-L1", "name": "PAR（冠层顶部）", "channel": "L", "value": 123.4, "unit": "μmol/m²/s", "lo": 600, "hi": 1400, "h": 0.46, "d": 1.06, "status": "越界", "status_note": null, "w_eff": 0.22, "provenance": "光相 §E.4.3 [原]", "proxy": false},
                    {"id": "WHT-L2", "name": "光周期（春化后）", "channel": "L", "value": null, "unit": "h", "lo": 12, "hi": null, "h": null, "d": null, "status": "不适用", "status_note": "短日正常", "w_eff": 0.0, "provenance": "S0", "proxy": false}
                ]
            },
            "decision": {
                "alert": 3, "raw_alert": 2, "state_cn": "严重胁迫", "priority": "P0", "response_h": 1,
                "confirm": "必须人工确认", "hysteresis": {"note": "降级滞回中：保留上一等级"},
                "actions": [{
                    "seq": "A-01", "code": "GX-ACT-T06", "name": "清沟排水（露地）", "kind": "field", "priority": "P0",
                    "reasons": ["土壤含水量 100.0 % 高于适宜范围 [60, 80]", "雨象预警 2 级"],
                    "targets": [{"name": "土壤含水量", "value": 100.0, "target": 77.5, "unit": "%"}],
                    "exec_h": 6, "confirm": "必须人工确认", "executor": "农事班组", "doc_type": "Y-E",
                    "guard": "避开暴雨时段", "acceptance": "回到目标 77.5 %", "side_effect": "降低渍害",
                    "demand": null
                }, {
                    "seq": "A-02", "code": "GX-ACT-C05", "name": "叶面喷施", "kind": "input_declaration", "priority": "P0",
                    "reasons": ["营养不足"], "targets": [], "exec_h": 6, "confirm": "必须人工确认",
                    "executor": "植保", "doc_type": "Y-E", "guard": "—", "acceptance": "—", "side_effect": "—",
                    "demand": "需求声明：冠层营养（不指定产品与剂量）"
                }],
                "routine": [], "suppressed_actions": [], "data_caveats": [],
                "orders": [{"order_id": "QY-Y-E-330-20261218-001", "type": "Y-E", "type_name": "应急单", "priority": "P0",
                    "alert_level": 3, "response_h": 1, "confirm": "必须人工确认", "target": "杭州·田块", "stage": "分蘖期",
                    "param_cluster": "GXC.WHT.HZ.v0.1", "parent_id": "QY-Y-W-330-20261218-001", "actions": ["GX-ACT-T06"]}]
            },
            "profile": {"crop_name": "冬小麦", "pack_id": "GXC.WHT.HZ.v0.1", "status": "测试", "rho": 0.25, "persistence": 2},
            "meta": {"source_name": "Open-Meteo（公开气象数据）", "fetched_at": "2026-12-18T13:35:00", "generated_at": "2026-12-18T13:35:05", "realtime": {"obs_time": "2026-12-18T13:30", "age_s": 300, "stale": false}},
            "climatology": {"years": "2016–2025", "half_window_days": 15, "n_days": 310,
                "quantiles": {
                    "wind": {"basis": "positive", "n_all": 310, "n_pos": 310, "n_neg": 0, "p50": 1.0, "p75": 2.0, "p90": 3.0, "p97": 4.0},
                    "rain": {"basis": "positive", "n_all": 310, "n_pos": 14, "n_neg": 0, "p50": 0.1, "p75": 0.2, "p90": 0.3, "p97": 0.4},
                    "thunder": {"basis": "all", "n_all": 310, "n_pos": 0, "n_neg": 310, "p50": 0.0, "p75": 0.0, "p90": 0.0, "p97": 0.0},
                    "electric": {"basis": "positive", "n_all": 310, "n_pos": 310, "n_neg": 0, "p50": 5.0, "p75": 6.0, "p90": 7.0, "p97": 8.0}
                }},
            "window": [{"date": "2026-12-17", "gxi": 0.80, "alert": 3, "dominant": "rain", "stage": "分蘖期"},
                       {"date": "2026-12-18", "gxi": 0.735, "alert": 3, "dominant": "rain", "stage": "分蘖期"}]
        })
    }

    #[test]
    fn light_theme_and_header() {
        let html = render_dashboard(&mini_result(true));
        assert!(html.contains("--bg:#f5f2ea"));           // 浅色主题
        assert!(!html.contains("0f1419"));
        assert!(!html.contains("评估时刻")); // 2026-12-20：决策者不看评估/观测时刻
        assert!(!html.contains("实时观测"));
        assert!(html.contains("id=\"liveclock\""));
        assert!(html.contains("setInterval(tick,1000)"));
        assert!(html.contains("<title>气阳 × 光相 · 植物版看板 · 杭州 冬小麦 2026-12-18</title>"));
    }

    #[test]
    fn reasons_not_escaped_br() {
        let html = render_dashboard(&mini_result(false));
        assert!(!html.contains("&lt;br&gt;"));
        assert!(html.contains("<li>土壤含水量 100.0 % 高于适宜范围 [60, 80]</li>"));
        assert!(html.contains("<li>雨象预警 2 级</li>"));
        assert!(!html.contains("实时观测")); // 不再显示观测时刻
    }

    #[test]
    fn replay_uses_date_and_sections_exist() {
        let html = render_dashboard(&mini_result(false));
        assert!(html.contains("(x.assess_date||x.run_id)+'/index.html'"));
        assert!(html.contains("x.assess_date||x.run_id"));
        for sec in ["四象驱动", "植物感受", "该做什么", "走势 · 滞回与持续", "情景回放", "SSE", "动作回执", "GXI 综合感知指数"] {
            assert!(html.contains(sec), "{sec}");
        }
        assert!(!html.contains("http://") && !html.contains("https://"));
    }

    #[test]
    fn plain_language_first_and_sphere_tornado() {
        let html = render_dashboard(&mini_result(false));
        assert!(html.contains("今天怎么样 · 一眼看懂"));
        assert!(html.contains("要不要担心") && html.contains("为什么") && html.contains("要做什么"));
        assert!(html.contains("class=\"sphere\"") && html.contains("class=\"tornado\""));
        assert!(html.contains("分位球形热力图") && html.contains("分项龙卷风图"));
        // 首页顺序：普通人三问在专业区块之前
        let i_plain = html.find("今天怎么样 · 一眼看懂").unwrap();
        let i_pro = html.find("植物感受 · 光相四维感知与 GXI").unwrap();
        let i_do = html.find("该做什么 · 动作清单与单据").unwrap();
        assert!(i_plain < i_do && i_do < i_pro);
    }

    #[test]
    fn param_range_no_null() {
        let html = render_dashboard(&mini_result(false));
        // 与 Python 看板一致：lo/hi 用 f(..,1) 格式化；hi 空 → ∞（不再出现 null）
        assert!(html.contains("[12.0, ∞]"));
        assert!(html.contains("[600.0, 1400.0]"));
        assert!(!html.contains("null"));
    }

    #[test]
    fn songshu_annotation_uses_decision_reversibility() {
        use serde_json::json;
        // A1 全量接入（2026-12-21）：标注按 decision.reversibility 渲染（不再是 specialize 影子）
        // 无 decision.reversibility（旧结果 JSON）→ 不出现标注，照常渲染
        let html = render_dashboard(&mini_result(false));
        assert!(!html.contains("<span class=\"k\">宋术建议</span>"));
        // decision.reversibility=CONTAIN → Alert 3 的 Y-E 单据出现标注
        let mut r = mini_result(false);
        r["decision"]["reversibility"] = json!({"code": "CONTAIN", "cn": "局部止损", "V": 0.748, "delta": -0.114, "source": "songshu"});
        let html = render_dashboard(&r);
        assert!(html.contains("<span class=\"k\">宋术建议</span>"));
        assert!(html.contains("<b>局部止损</b> · 停止增量投入"));
        assert!(html.contains("宋术闸门：V=0.748"));
        // 单据降到 Alert 2 → 不标注
        let mut r2 = r.clone();
        r2["decision"]["orders"][0]["alert_level"] = json!(2);
        let html2 = render_dashboard(&r2);
        assert!(!html2.contains("<span class=\"k\">宋术建议</span>"));
        // STOP → 放弃/改种；RESCUE → 全力抢救
        let mut r3 = r.clone();
        r3["decision"]["reversibility"]["code"] = json!("STOP");
        let html3 = render_dashboard(&r3);
        assert!(html3.contains("<b>放弃/改种</b> · 无介入，仅记录归档"));
        let mut r4 = r.clone();
        r4["decision"]["reversibility"]["code"] = json!("RESCUE");
        let html4 = render_dashboard(&r4);
        assert!(html4.contains("<b>全力抢救</b> · 维持现有 Alert 决策，动作/单据不变"));
    }

}
