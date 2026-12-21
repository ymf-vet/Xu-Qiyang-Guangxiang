"""单页看板生成器：把一次评估结果渲染成自包含 HTML（内联 CSS/SVG，无外部依赖、无 JS 依赖）。

看板回答三件事：今天驱动力在哪一象 / 植物感受如何 / 要做什么。
"""

from __future__ import annotations

import html
import math
from typing import Any

from .decide import SCENE_CN
from .drivers import XIANG, XIANG_CN
from .profiles import CHANNELS
from .specialize.huashu import PHASE_CN
from .specialize.yaoliao import SIX_CN

CH_CN = {"L": "光感知 L", "C": "化学感知 C", "M": "机械感知 M", "T": "物理感知 T"}
CH_SHORT = {"L": "光 L", "C": "化 C", "M": "机 M", "T": "物 T"}
ALERT_HEX = {0: "#2e7d54", 1: "#b07d12", 2: "#c2571a", 3: "#b3261e"}
ALERT_BG = {0: "#e7f3ec", 1: "#fbf1d9", 2: "#fbe7db", 3: "#f9e0dd"}


def e(s: Any) -> str:
    return html.escape(str(s), quote=True)


def f(v: Any, nd: int = 1) -> str:
    if v is None:
        return "—"
    if isinstance(v, bool):
        return "是" if v else "否"
    if isinstance(v, float):
        return f"{v:.{nd}f}"
    return str(v)


def pct_txt(v: Any) -> str:
    return "—" if v is None else f"{v:.0f}%"


def pill(alert: int, text: str | None = None) -> str:
    label = text if text is not None else f"Alert {alert}"
    return (
        f'<span class="pill" style="background:{ALERT_BG[alert]};color:{ALERT_HEX[alert]};'
        f'border-color:{ALERT_HEX[alert]}33">{e(label)}</span>'
    )


def xi_pill(alert: int) -> str:
    names = {0: "0 正常", 1: "1 偏强", 2: "2 异常", 3: "3 极端"}
    return pill(alert, names[alert])


# ---------------------------------------------------------------------------
# SVG 图表
# ---------------------------------------------------------------------------

def radar_svg(drv: dict[str, Any]) -> str:
    cx, cy, R = 170, 158, 106
    angles = {"wind": -90.0, "rain": 0.0, "thunder": 90.0, "electric": 180.0}

    def pt(x: str, r_frac: float) -> tuple[float, float]:
        a = math.radians(angles[x])
        return cx + R * r_frac * math.cos(a), cy + R * r_frac * math.sin(a)

    parts: list[str] = [f'<svg viewBox="0 0 340 300" class="chart" role="img" aria-label="四象气候分位雷达图">']
    # 环
    for frac in (0.25, 0.5, 0.75, 1.0):
        pts = " ".join(f"{pt(x, frac)[0]:.1f},{pt(x, frac)[1]:.1f}" for x in XIANG)
        parts.append(f'<polygon points="{pts}" fill="none" stroke="#d9d3c4" stroke-width="1" stroke-dasharray="{"" if frac == 1.0 else "3 3"}"/>')
        if frac < 1.0:
            lx, ly = pt("wind", frac)
            parts.append(f'<text x="{lx + 4:.1f}" y="{ly + 12:.1f}" class="axis-num">{int(frac * 100)}</text>')
    # 轴
    for x in XIANG:
        ex, ey = pt(x, 1.0)
        parts.append(f'<line x1="{cx}" y1="{cy}" x2="{ex:.1f}" y2="{ey:.1f}" stroke="#d9d3c4" stroke-width="1"/>')
    # 数据多边形（分位 / 100）
    vals = []
    for x in XIANG:
        info = drv["xiang"][x]
        vals.append((info["pct"] / 100.0) if info.get("quantile_enabled") else 0.0)
    pts = " ".join(f"{pt(x, max(v, 0.02))[0]:.1f},{pt(x, max(v, 0.02))[1]:.1f}" for x, v in zip(XIANG, vals))
    parts.append(f'<polygon points="{pts}" fill="#2e6b4f22" stroke="#2e6b4f" stroke-width="2" stroke-linejoin="round"/>')
    for x, v in zip(XIANG, vals):
        px, py = pt(x, max(v, 0.02))
        a = drv["xiang"][x]["alert"]
        parts.append(f'<circle cx="{px:.1f}" cy="{py:.1f}" r="4.5" fill="{ALERT_HEX[a]}" stroke="#fff" stroke-width="1.5"/>')
    # 轴标签
    labels = {"wind": ("风象", 0, -16), "rain": ("雨象", 30, 4), "thunder": ("雷象", 0, 24), "electric": ("电象", -30, 4)}
    for x, (name, dx, dy) in labels.items():
        ex, ey = pt(x, 1.0)
        dom = ' class="axis-label dom"' if drv["dominant"] == x else ' class="axis-label"'
        parts.append(f'<text x="{ex + dx:.1f}" y="{ey + dy:.1f}"{dom} text-anchor="middle">{name}</text>')
        info = drv["xiang"][x]
        pv = f"P{info['pct']:.0f}" if info.get("quantile_enabled") else "—"
        parts.append(f'<text x="{ex + dx:.1f}" y="{ey + dy + 14:.1f}" class="axis-sub" text-anchor="middle">{pv}</text>')
    parts.append("</svg>")
    return "".join(parts)


def gauge_svg(gxi: float, alert: int, bands: dict[str, float]) -> str:
    cx, cy, R, sw = 170, 168, 122, 17
    segs = [
        (0.0, bands["gxi_2"], ALERT_HEX[3]),
        (bands["gxi_2"], bands["gxi_1"], ALERT_HEX[2]),
        (bands["gxi_1"], bands["gxi_0"], ALERT_HEX[1]),
        (bands["gxi_0"], 1.0, ALERT_HEX[0]),
    ]

    def arc(g0: float, g1: float) -> str:
        a0, a1 = math.radians(180 - 180 * g0), math.radians(180 - 180 * g1)
        x0, y0 = cx + R * math.cos(a0), cy - R * math.sin(a0)
        x1, y1 = cx + R * math.cos(a1), cy - R * math.sin(a1)
        return f"M {x0:.1f} {y0:.1f} A {R} {R} 0 0 1 {x1:.1f} {y1:.1f}"

    parts = ['<svg viewBox="0 0 340 205" class="gauge" role="img" aria-label="GXI 仪表盘">']
    for g0, g1, col in segs:
        parts.append(f'<path d="{arc(g0, g1)}" fill="none" stroke="{col}" stroke-width="{sw}" stroke-linecap="butt" opacity="0.92"/>')
    # 刻度
    for g in (0.0, 0.5, 0.70, 0.85, 1.0):
        a = math.radians(180 - 180 * g)
        x0, y0 = cx + (R + sw / 2 + 4) * math.cos(a), cy - (R + sw / 2 + 4) * math.sin(a)
        x1, y1 = cx + (R + sw / 2 + 9) * math.cos(a), cy - (R + sw / 2 + 9) * math.sin(a)
        parts.append(f'<line x1="{x0:.1f}" y1="{y0:.1f}" x2="{x1:.1f}" y2="{y1:.1f}" stroke="#b9b2a1" stroke-width="1.5"/>')
        tx, ty = cx + (R + sw / 2 + 22) * math.cos(a), cy - (R + sw / 2 + 22) * math.sin(a) + 4
        parts.append(f'<text x="{tx:.1f}" y="{ty:.1f}" class="axis-num" text-anchor="middle">{g:.2f}</text>')
    # 指针（从内圈 r0 起画，避免压住中心文字）
    a = math.radians(180 - 180 * max(0.0, min(1.0, gxi)))
    r0 = 58
    x0, y0 = cx + r0 * math.cos(a), cy - r0 * math.sin(a)
    nx, ny = cx + (R - 6) * math.cos(a), cy - (R - 6) * math.sin(a)
    parts.append(f'<line x1="{x0:.1f}" y1="{y0:.1f}" x2="{nx:.1f}" y2="{ny:.1f}" stroke="#1f2a24" stroke-width="3" stroke-linecap="round"/>')
    parts.append(f'<circle cx="{nx:.1f}" cy="{ny:.1f}" r="4.5" fill="#1f2a24"/>')
    parts.append(f'<text x="{cx}" y="{cy - 34}" text-anchor="middle" class="gauge-num" style="fill:{ALERT_HEX[alert]}">{gxi:.3f}</text>')
    parts.append(f'<text x="{cx}" y="{cy - 12}" text-anchor="middle" class="gauge-cap">GXI 综合感知指数</text>')
    parts.append("</svg>")
    return "".join(parts)


def trend_svg(window: list[dict[str, Any]]) -> str:
    W, H = 1100, 224
    left, right, top, bottom = 48, 18, 30, 58
    pw, ph = W - left - right, H - top - bottom
    n = max(len(window), 1)

    def y(g: float) -> float:
        return top + (1.0 - g) * ph

    def x(i: int) -> float:
        return left + (pw * (i + 0.5) / n)

    parts = [f'<svg viewBox="0 0 {W} {H}" class="trend" role="img" aria-label="近 {n} 天 GXI 与 Alert 走势">']
    bands = [(0.0, 0.50, ALERT_HEX[3]), (0.50, 0.70, ALERT_HEX[2]), (0.70, 0.85, ALERT_HEX[1]), (0.85, 1.0, ALERT_HEX[0])]
    for g0, g1, col in bands:
        parts.append(f'<rect x="{left}" y="{y(g1):.1f}" width="{pw}" height="{y(g0) - y(g1):.1f}" fill="{col}" opacity="0.07"/>')
    for g in (0.50, 0.70, 0.85, 1.0):
        parts.append(f'<line x1="{left}" y1="{y(g):.1f}" x2="{W - right}" y2="{y(g):.1f}" stroke="#d9d3c4" stroke-width="1" stroke-dasharray="3 4"/>')
        parts.append(f'<text x="{left - 8}" y="{y(g) + 4:.1f}" class="axis-num" text-anchor="end">{g:.2f}</text>')
    parts.append(f'<line x1="{left}" y1="{y(0):.1f}" x2="{W - right}" y2="{y(0):.1f}" stroke="#c9c2b2" stroke-width="1"/>')
    pts = " ".join(f"{x(i):.1f},{y(d['gxi']):.1f}" for i, d in enumerate(window))
    parts.append(f'<polyline points="{pts}" fill="none" stroke="#2e6b4f" stroke-width="2.5" stroke-linejoin="round"/>')
    for i, d in enumerate(window):
        a = d["alert"]
        r = 6 if i == len(window) - 1 else 4.5
        parts.append(f'<circle cx="{x(i):.1f}" cy="{y(d["gxi"]):.1f}" r="{r}" fill="{ALERT_HEX[a]}" stroke="#fff" stroke-width="1.5"/>')
        parts.append(f'<text x="{x(i):.1f}" y="{y(d["gxi"]) - 11:.1f}" text-anchor="middle" class="trend-val">{d["gxi"]:.2f}</text>')
        # x 标签
        md = d["date"][5:]
        parts.append(f'<text x="{x(i):.1f}" y="{H - 34}" text-anchor="middle" class="trend-date">{md}{" · 今日" if i == len(window) - 1 else ""}</text>')
        parts.append(f'<rect x="{x(i) - 22:.1f}" y="{H - 26}" width="44" height="17" rx="8.5" fill="{ALERT_BG[a]}" stroke="{ALERT_HEX[a]}55"/>')
        parts.append(f'<text x="{x(i):.1f}" y="{H - 13.5}" text-anchor="middle" class="trend-chip" style="fill:{ALERT_HEX[a]}">A{a} · {XIANG_CN[d["dominant"]][0]}</text>')
    parts.append("</svg>")
    return "".join(parts)


# ---------------------------------------------------------------------------
# 2026-12-18：球形热力图 + 龙卷风图（首页给普通人看）
# ---------------------------------------------------------------------------

def pct_hex(p: float) -> str:
    """分位 0..100 → 深绿 #2e7d54 → 黄 #d6a828 → 深红 #b3261e 连续插值。"""
    p = max(0.0, min(100.0, float(p)))
    if p <= 50:
        a, b, t = (46, 125, 84), (214, 168, 40), p / 50.0
    else:
        a, b, t = (214, 168, 40), (179, 38, 30), (p - 50.0) / 50.0
    return "#{:02x}{:02x}{:02x}".format(*(round(a[i] + (b[i] - a[i]) * t) for i in range(3)))


def sphere_svg(window: list[dict[str, Any]], dominant: str) -> str:
    # 2026-12-20：字号整体放大后重排几何——球体上移、标题留出两行高度、图例分三行不重叠
    cx, cy, r0, r1 = 340.0, 360.0, 68.0, 196.0
    n = max(len(window), 1)
    th = (r1 - r0) / n
    gap, span = 3.0, 78.0
    XIANG_POS = [("wind", "风象", -90.0), ("rain", "雨象", 0.0), ("thunder", "雷象", 90.0), ("electric", "电象", 180.0)]

    def ann(rin: float, rout: float, a0: float, a1: float) -> str:
        a0r, a1r = math.radians(a0), math.radians(a1)
        x0, y0 = cx + rout * math.cos(a0r), cy + rout * math.sin(a0r)
        x1, y1 = cx + rout * math.cos(a1r), cy + rout * math.sin(a1r)
        x2, y2 = cx + rin * math.cos(a1r), cy + rin * math.sin(a1r)
        x3, y3 = cx + rin * math.cos(a0r), cy + rin * math.sin(a0r)
        return "M{:.0f} {:.0f}A{:.0f} {:.0f} 0 0 1 {:.0f} {:.0f}L{:.0f} {:.0f}A{:.0f} {:.0f} 0 0 0 {:.0f} {:.0f}Z".format(
            x0, y0, rout, rout, x1, y1, x2, y2, rin, rin, x3, y3)

    h = int(cy + r1 + 152)
    parts = ['<svg viewBox="0 0 680 {}" class="sphere" role="img" aria-label="四象分位球形热力图：近 {} 天 x 4 象">'.format(h, n)]
    parts.append("<title>四象分位球形热力图</title><desc>环形热力图：上风、右雨、下雷、左电四个象限；由内到外每一圈为近 {} 天的一天；底色深绿=低分位、黄=中位、深红=高分位。</desc>".format(n))
    parts.append('<defs><radialGradient id="sphg" cx="35%" cy="28%" r="78%"><stop offset="0" stop-color="#ffffff" stop-opacity=".50"/><stop offset=".55" stop-color="#ffffff" stop-opacity=".05"/><stop offset="1" stop-color="#000000" stop-opacity=".16"/></radialGradient><linearGradient id="cgrad" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#2e7d54"/><stop offset=".5" stop-color="#d6a828"/><stop offset="1" stop-color="#b3261e"/></linearGradient></defs>')
    parts.append('<text x="40" y="40" fill="#1f2a24" font-size="18" font-weight="600">四象 · 分位球形热力图（近 {} 天）</text>'.format(n))
    parts.append('<text x="40" y="68" fill="#6b6a60" font-size="13">上风 · 右雨 · 下雷 · 左电；由内到外 = 从最早到今日</text>')
    parts.append('<text x="40" y="92" fill="#6b6a60" font-size="13">底色：深绿低分位 → 黄 → 深红高分位</text>')
    for i, w in enumerate(window):
        rin = r0 + i * th + gap / 2
        rout = r0 + (i + 1) * th - gap / 2
        xm = w.get("xiang") or {}
        for x, _cn, ang in XIANG_POS:
            d = ann(rin, rout, ang - span / 2, ang + span / 2)
            xi = xm.get(x) or {}
            qen = bool(xi.get("quantile_enabled"))
            pct = float(xi.get("pct") or 0.0)
            fill = pct_hex(pct) if qen else "#e8e3d6"
            parts.append('<path d="{}" fill="{}" stroke="#fffdf8" stroke-width="1.2"/>'.format(d, fill))
            if i + 1 == n and qen:
                rm = (rin + rout) / 2
                tx, ty = cx + rm * math.cos(math.radians(ang)), cy + rm * math.sin(math.radians(ang)) + 5
                tc = "#ffffff" if (pct < 12 or pct > 78) else "#1f2a24"
                parts.append('<text x="{:.0f}" y="{:.0f}" text-anchor="middle" fill="{}" font-size="13" font-weight="600">P{:.0f}</text>'.format(tx, ty, tc, pct))
    parts.append('<circle cx="{:.0f}" cy="{:.0f}" r="{:.0f}" fill="url(#sphg)" pointer-events="none"/>'.format(cx, cy, r1 + 2))
    parts.append('<circle cx="{:.0f}" cy="{:.0f}" r="{:.0f}" fill="none" stroke="#e4ded0" stroke-width="0.5"/>'.format(cx, cy, r1 + 2))
    for x, cn, ang in XIANG_POS:
        a = math.radians(ang)
        lx, ly = cx + (r1 + 26) * math.cos(a), cy + (r1 + 26) * math.sin(a)
        parts.append('<text x="{:.0f}" y="{:.0f}" text-anchor="middle" fill="#1f2a24" font-size="13" font-weight="600">{}{}</text>'.format(lx, ly + 6, cn, " ★" if dominant == x else ""))
    parts.append('<circle cx="{:.0f}" cy="{:.0f}" r="{:.0f}" fill="#fffdf8" stroke="#e4ded0" stroke-width="0.5"/>'.format(cx, cy, r0 - 8))
    parts.append('<text x="{:.0f}" y="{:.0f}" text-anchor="middle" fill="#6b6a60" font-size="13">今日主导</text>'.format(cx, cy - 6))
    dom_cn = {"wind": "风象", "rain": "雨象", "thunder": "雷象", "electric": "电象"}.get(dominant, "—")
    parts.append('<text x="{:.0f}" y="{:.0f}" text-anchor="middle" fill="#1f2a24" font-size="19" font-weight="700">{}</text>'.format(cx, cy + 20, dom_cn))
    ly = cy + r1 + 58
    step = 540.0 / n
    for i, w in enumerate(window):
        xx = 100.0 + (i + 0.5) * step
        lbl = "今日" if i + 1 == n else str(w.get("date", ""))[5:]
        parts.append('<circle cx="{:.0f}" cy="{:.0f}" r="4" fill="#6b6a60" stroke="#e4ded0" stroke-width="0.5"/><text x="{:.0f}" y="{:.0f}" fill="#6b6a60" font-size="13">{}</text>'.format(xx - 16, ly - 6, xx - 6, ly, e(lbl)))
    ly2 = ly + 26
    parts.append('<text x="40" y="{:.0f}" fill="#6b6a60" font-size="13">深绿 · 低分位</text>'.format(ly2 + 6))
    parts.append('<text x="640" y="{:.0f}" text-anchor="end" fill="#6b6a60" font-size="13">高分位 · 深红</text>'.format(ly2 + 6))
    parts.append('<rect x="40" y="{:.0f}" width="600" height="16" rx="8" fill="url(#cgrad)"/>'.format(ly2 + 14))
    for tx, lab, anc in [(40.0, "P0", "start"), (340.0, "P50", "middle"), (490.0, "P75", "middle"), (580.0, "P90", "middle"), (640.0, "P100", "end")]:
        parts.append('<line x1="{:.1f}" y1="{:.0f}" x2="{:.1f}" y2="{:.0f}" stroke="#e4ded0" stroke-width="0.5"/><text x="{:.1f}" y="{:.0f}" text-anchor="{}" fill="#6b6a60" font-size="13">{}</text>'.format(tx, ly2 + 36, tx, ly2 + 42, tx, ly2 + 64, anc, lab))
    parts.append("</svg>")
    return "".join(parts)


def tornado_svg(drv: dict[str, Any], dominant: str) -> str:
    # 2026-12-20：字号放大后行高由 20→27，标题区加高，避免标签相碰
    xi = drv["xiang"]
    blocks = [("rain", "雨象"), ("electric", "电象"), ("wind", "风象"), ("thunder", "雷象")]
    cx, scale = 392.0, 118.0
    y = 0.0
    body: list[str] = []
    for x, cn in blocks:
        info = xi[x]
        terms = []
        for t in info["terms"]:
            raw = str(t["name"])
            short = raw.split(" ")[0].split("（")[0].strip()
            terms.append((short, float(t["value"])))
        terms.sort(key=lambda t: -abs(t[1]))
        mx = max([abs(v) for _, v in terms] + [1e-9])
        a = info["alert"]
        pbg, pfg = {0: ("#e7f0ea", "#2e7d54"), 1: ("#fbf1d9", "#b07d12"), 2: ("#f6ddd4", "#c2571a"), 3: ("#f9e0dd", "#b3261e")}[a]
        ok = bool(info.get("quantile_enabled"))
        qe = "P{:.0f}".format(info["pct"]) if ok else "分位未启用"
        body.append('<text x="40" y="{:.0f}" fill="#1f2a24" font-size="13" font-weight="700">{}</text>'.format(y + 18, cn))
        body.append('<text x="96" y="{:.0f}" fill="#6b6a60" font-size="13">{} · {}</text>'.format(y + 18, f(info["value"], 2), qe))
        pg = "Alert {} 主导".format(a) if dominant == x else "Alert {}".format(a)
        body.append('<rect x="540" y="{:.0f}" width="104" height="24" rx="12" fill="{}"/><text x="592" y="{:.0f}" text-anchor="middle" fill="{}" font-size="13" font-weight="600">{}</text>'.format(y + 1, pbg, y + 18, pfg, pg))
        y += 32
        if not ok and all(abs(v) < 1e-9 for _, v in terms):
            body.append('<rect x="40" y="{:.0f}" width="604" height="32" rx="6" fill="#f1ede2"/><text x="54" y="{:.0f}" fill="#6b6a60" font-size="13">本象分项均为 0（无驱动样本，仅阈值判级）</text>'.format(y + 2, y + 24))
            y += 42
            continue
        span_h = len(terms) * 27.0 + 3.0
        body.append('<line x1="{:.0f}" y1="{:.0f}" x2="{:.0f}" y2="{:.0f}" stroke="#e4ded0" stroke-width="0.5"/>'.format(cx, y, cx, y + span_h))
        for nm, v in terms:
            w = abs(v) / mx * scale
            if abs(v) < 1e-9:
                body.append('<text x="{:.0f}" y="{:.0f}" fill="#6b6a60" font-size="13" font-family="Consolas,monospace">0.000</text>'.format(cx + 6, y + 20))
            elif v > 0:
                body.append('<rect x="{:.0f}" y="{:.0f}" width="{:.1f}" height="18" rx="2" fill="#2e7d54" fill-opacity=".85"/><text x="{:.0f}" y="{:.0f}" fill="#1f2a24" font-size="13" font-family="Consolas,monospace">+{:.3f}</text>'.format(cx, y + 4, max(w, 2.5), cx + w + 6, y + 20, v))
            else:
                body.append('<rect x="{:.0f}" y="{:.0f}" width="{:.1f}" height="18" rx="2" fill="#b3261e" fill-opacity=".85"/><text x="{:.0f}" y="{:.0f}" text-anchor="end" fill="#1f2a24" font-size="13" font-family="Consolas,monospace">−{:.3f}</text>'.format(cx - w, y + 4, max(w, 2.5), cx - w - 6, y + 20, abs(v)))
            body.append('<text x="40" y="{:.0f}" fill="#6b6a60" font-size="13">{}</text>'.format(y + 20, e(nm)))
            y += 27
        y += 8
    head = (
        '<svg viewBox="0 0 680 {:.0f}" class="tornado" role="img" aria-label="四象驱动分项龙卷风图">'.format(y + 96)
        + "<title>四象驱动分项龙卷风图</title><desc>每个分项一条横向柱：绿色向右为推高驱动值的正贡献，红色向左为压低驱动值的负贡献。</desc>"
        + '<text x="40" y="34" fill="#1f2a24" font-size="18" font-weight="600">四象驱动 · 分项龙卷风图</text>'
        + '<text x="40" y="60" fill="#6b6a60" font-size="13">每行 = 一个分项贡献值；绿色向右推高驱动值，红色向左压低驱动值</text>'
    )
    return head + '<g transform="translate(0,78)">' + "".join(body) + "</g></svg>"


# ---------------------------------------------------------------------------
# 页面区块
# ---------------------------------------------------------------------------

def render_dashboard(result: dict[str, Any]) -> str:
    snap = result["snapshot"]
    drv = result["drivers"]
    gxi = result["gxi"]
    dec = result["decision"]
    prof = result["profile"]
    meta = result["meta"]
    clim = result["climatology"]
    window = result["window"]
    alert = dec["alert"]
    bands = {"gxi_0": 0.85, "gxi_1": 0.70, "gxi_2": 0.50}

    resp = f"≤ {dec['response_h']} h" if dec["response_h"] is not None else "周期性（按农事历）"
    headline_tail = "，需立即处置" if alert == 3 else ("，需按方案处置" if alert == 2 else ("，加密监测即可" if alert == 1 else ""))
    headline = f"今天驱动力在<b>{e(drv['dominant_cn'])}</b>，植物<b>{e(dec['state_cn'])}</b>{headline_tail}"

    # ---------- 四象行 ----------
    xiang_rows = []
    for x in XIANG:
        info = drv["xiang"][x]
        a = info["alert"]
        dom = drv["dominant"] == x
        pct = info["pct"]
        pct_label = f"P{pct:.0f}" if info.get("quantile_enabled") else "样本不足"
        q = clim["quantiles"][x]
        terms = "".join(
            f'<tr><td>{e(t["name"])}</td><td class="num">{f(t["value"], 3)}</td></tr>' for t in info["terms"]
        )
        inputs = " · ".join(f"{e(k)}={f(v, 3) if isinstance(v, float) else e(v)}" for k, v in info["inputs"].items())
        reasons = []
        if info["alert_quantile"] > 0:
            reasons.append(f"气候分位 {pct_label}（P75={f(q['p75'], 2)} / P90={f(q['p90'], 2)} / P97={f(q['p97'], 2)}，n={q['n_all']}{'，有驱动日 ' + str(q['n_pos']) if q['basis'] == 'positive' else ''}）")
        if info["alert_threshold"] > 0:
            reasons.append(info["reason"])
        reason_txt = "；".join(reasons) if reasons else "未触发分位/阈值预警"
        xiang_rows.append(f"""
        <div class="xiang{' dom' if dom else ''}">
          <div class="xiang-head">
            <div class="xiang-name">{e(XIANG_CN[x])}{'<span class="dom-badge">主导</span>' if dom else ''}</div>
            <div class="xiang-val"><span class="num-lg">{f(info['value'], 2)}</span><span class="unit">驱动值</span></div>
            {xi_pill(a)}
          </div>
          <div class="pbar" title="气候分位 {pct:.0f}%">
            <div class="pbar-track">
              <span class="ptick" style="left:75%"></span><span class="ptick" style="left:90%"></span><span class="ptick" style="left:97%"></span>
              <div class="pbar-fill" style="width:{max(0.0, min(100.0, pct)):.1f}%;background:{ALERT_HEX[a]}"></div>
            </div>
            <div class="pbar-cap"><span>气候分位 <b>{pct_label}</b></span><span>分位判级 {info['alert_quantile']} · 阈值判级 {info['alert_threshold']}</span></div>
          </div>
          <div class="xiang-reason">{e(reason_txt)}</div>
          <details class="xiang-det"><summary>分项拆解与输入</summary>
            <table class="mini"><thead><tr><th>分项</th><th class="num">数值</th></tr></thead><tbody>{terms}</tbody></table>
            <div class="inputs">{inputs}</div>
          </details>
        </div>""")

    # ---------- 通道卡片 ----------
    ch_cards = []
    for k in CHANNELS:
        c = gxi["channels"][k]
        s = c["S"]
        if s is None:
            ch_cards.append(f'<div class="ch none"><div class="ch-name">{CH_CN[k]}</div><div class="ch-s">—</div><div class="ch-meta">无可用观测</div></div>')
            continue
        col = ALERT_HEX[0] if s >= 0.85 else (ALERT_HEX[1] if s >= 0.70 else (ALERT_HEX[2] if s >= 0.50 else ALERT_HEX[3]))
        star = " ★" if gxi["k_star"] == k else ""
        ch_cards.append(f"""
        <div class="ch{' star' if gxi['k_star'] == k else ''}">
          <div class="ch-name">{CH_CN[k]}{'<span class="star" title="主导通道（拉低 GXI 最多）">主导</span>' if gxi['k_star'] == k else ''}</div>
          <div class="ch-s" style="color:{col}">{s:.2f}</div>
          <div class="ch-bar"><div style="width:{s * 100:.1f}%;background:{col}"></div></div>
          <div class="ch-meta">有效权重 α {c['alpha']:.2f}（原 {c['W_stage']:.2f} · 阶段 {c['alpha_stage']:.2f}）<br>观测覆盖 {c['coverage'] * 100:.0f}%（{c['n_obs']}/{c['n_active']} 参数）</div>
        </div>""")

    # ---------- 参数表 ----------
    param_rows = []
    for r in gxi["params"]:
        st = r["status"]
        cls = {"正常": "ok", "偏离": "warn", "越界": "bad", "未观测": "mute", "不适用": "mute", "缺测": "mute"}.get(st, "mute")
        if r["value"] is None:
            val_txt = "—"
            h_txt = "—"
            bar = ""
            d_txt = "—"
            note = r.get("status_note", "")
        else:
            val_txt = f"{f(r['value'])}{' ' + e(r['unit']) if r['unit'] not in ('—', '') else ''}"
            h = r["h"]
            h_txt = f"{h:.2f}"
            col = ALERT_HEX[0] if h >= 0.85 else (ALERT_HEX[1] if h >= 0.70 else (ALERT_HEX[2] if h >= 0.50 else ALERT_HEX[3]))
            bar = f'<div class="hbar"><div style="width:{max(0.0, min(1.0, h)) * 100:.0f}%;background:{col}"></div></div>'
            d_txt = f"{r['d']:.2f}"
            note = r.get("status_note", "") or (f"阶段覆盖 {r['override_stage']}" if r.get("override_stage") else "")
            if r.get("proxy"):
                note = (note + "；" if note else "") + f"代理数据（{r.get('data_source', '')}）"
            if r.get("proxy_capped"):
                note += f"；越界偏差封顶 d={r['d']:.1f}（原始 {r['d_raw']:.2f}）"
        rng = f"[{f(r['lo'])}, {f(r['hi']) if r['hi'] is not None else '∞'}]"
        w_eff = f(r.get('w_eff') or 0.0, 3)
        param_rows.append(f"""
        <tr class="p-{cls}">
          <td><span class="pid">{e(r['id'])}</span><div class="pname">{e(r['name'])}<span class="ch-tag ch-{r['channel']}">{r['channel']}</span></div><div class="pnote">{e(r.get('provenance', ''))}</div></td>
          <td class="num">{val_txt}</td>
          <td class="num">{rng}</td>
          <td><div class="hcell"><span class="num">{h_txt}</span>{bar}</div></td>
          <td class="num">{d_txt}</td>
          <td><span class="chip chip-{cls}">{e(st)}</span>{'<div class="pnote">' + e(note) + '</div>' if note else ''}</td>
          <td class="num">{w_eff}</td>
        </tr>""")

    # ---------- 动作 ----------
    sp = result.get("specialize") or {}
    hs_by_seq = {x.get("seq"): x for x in (sp.get("huashu") or {}).get("actions", [])}
    yl = sp.get("yaoliao") or {}
    action_cards = []
    for a in dec["actions"]:
        kind = "需求声明 → 药疗" if a["kind"] == "input_declaration" else "田间动作"
        kind_cls = "decl" if a["kind"] == "input_declaration" else "field"
        reasons = "".join(f"<li>{e(x)}</li>" for x in a["reasons"])
        targets = ""
        if a["targets"]:
            trs = "".join(
                f"<tr><td>{e(t['name'])}</td><td class='num'>{f(t['value'])} {e(t['unit'])}</td><td class='num'><b>→ {f(t['target'])} {e(t['unit'])}</b></td></tr>"
                for t in a["targets"]
            )
            targets = f"<table class='mini'><thead><tr><th>靶参数</th><th class='num'>当前</th><th class='num'>目标（ρ=0.25）</th></tr></thead><tbody>{trs}</tbody></table>"
        demand = f'<div class="demand">{e(a["demand"])}</div>' if a.get("demand") else ""
        _hs = hs_by_seq.get(a.get("seq"))
        hs_html = ""
        if _hs:
            _al = _hs.get("alpha") or {}
            _al_txt = " · ".join(f"{PHASE_CN.get(k,k)} {v:.2f}" for k, v in _al.items())
            hs_html = (f'<div class="act-foot" style="border-top-style:solid"><span class="k">华术</span>'
                       f'<b>{e(_hs.get("phase_cn",""))}</b> · {e(_hs.get("rhythm",{}).get("mode",""))} '
                       f'· 路径 {e(_hs.get("path",""))} · 后续 {e(_hs.get("follow_phase_cn",""))}'
                       f'<div class="pnote">五相权重 {e(_al_txt)}</div></div>')
        action_cards.append(f"""
        <div class="act {kind_cls}">
          <div class="act-head">
            <span class="seq">{e(a['seq'])}</span>
            <span class="code">{e(a['code'])}</span>
            <span class="act-name">{e(a['name'])}</span>
            <span class="kind {kind_cls}">{e(kind)}</span>
            {pill(alert, a['priority'])}
          </div>
          <div class="act-grid">
            <div><span class="k">触发依据</span><ul class="reasons">{reasons}</ul></div>
            <div><span class="k">目标 / 执行</span>{targets or '<div class="muted">按动作库目标执行（无单参数靶值）</div>'}</div>
            <div class="act-meta">
              <div><span class="k">响应时限</span><b>{resp}</b></div>
              <div><span class="k">执行完成</span><b>{'≤ ' + str(a['exec_h']) + ' h' if a['exec_h'] else '—'}</b></div>
              <div><span class="k">确认方式</span><b>{e(a['confirm'])}</b></div>
              <div><span class="k">执行者</span><b>{e(a['executor'])}</b></div>
              <div><span class="k">单据</span><b>{e(a['doc_type'])}</b></div>
            </div>
          </div>
          {demand}
          <div class="act-foot"><span class="k">守卫</span>{e(a['guard'])}<span class="sep">·</span><span class="k">验收</span>{e(a['acceptance'])}<span class="sep">·</span><span class="k">副作用</span>{e(a['side_effect'])}</div>
        {hs_html}
        </div>""")

    routine_items = "".join(f"<li><b>{e(r['name'])}</b><span>{e(r['note'])}</span></li>" for r in dec["routine"])
    actions_block = ""
    if action_cards:
        actions_block += f'<div class="acts">{"".join(action_cards)}</div>'
    if routine_items:
        actions_block += f'<div class="routine"><div class="k">常规 / 归档项</div><ul>{routine_items}</ul></div>'
    suppressed = dec.get("suppressed_actions") or []
    # 2026-12-21（A1）：抑制原因分两组——宋术可逆性闸门（reason 以「宋术可逆性=」开头）单独成组；
    # 其余仍按场景过滤展示（地块 scene 过滤设施专有动作）。
    _rev_sup = [s for s in suppressed if str(s.get("reason", "")).startswith("宋术可逆性=")]
    _scene_sup = [s for s in suppressed if not str(s.get("reason", "")).startswith("宋术可逆性=")]
    if _scene_sup:
        sup_items = "".join(
            f"<li><b>{e(s['code'])} {e(s['name'])}</b><span>{e(SCENE_CN.get(s['scene'], s['scene']))}专有 → "
            + (f"改用 {e(s['substitute'])}" if s["substitute"] else "当前场景不适用，已过滤")
            + "</span></li>"
            for s in _scene_sup
        )
        actions_block += f'<div class="routine"><div class="k">场景过滤（按地块 scene 过滤设施专有动作）</div><ul>{sup_items}</ul></div>'
    if _rev_sup:
        rev_items = "".join(
            f"<li><b>{e(s['code'])} {e(s['name'])}</b><span>{e(s.get('reason', ''))}</span></li>"
            for s in _rev_sup
        )
        actions_block += f'<div class="routine"><div class="k">宋术闸门（可逆性=局部止损/放弃改种 → 停止增量投入或仅归档）</div><ul>{rev_items}</ul></div>'
    caveats = dec.get("data_caveats") or []
    if caveats:
        cav_items = "".join(
            f"<li><b>{e(c['name'])}</b><span>代理数据 {e(c['data_source'])}：{e(c['status'])}（"
            + (f"d 原始 {c['d_raw']:.2f} → 封顶 {c['d_used']:.1f}" if c["proxy_capped"] else f"d={c['d_used']:.2f}")
            + "）；确认前请现场实测复核</span></li>"
            for c in caveats
        )
        actions_block += f'<div class="routine"><div class="k">数据口径提示（代理数据降级）</div><ul>{cav_items}</ul></div>'
    if not action_cards and not routine_items and not suppressed and not caveats and not _rev_sup:
        actions_block = '<div class="muted">无动作</div>'

    # ---------- 单据 ----------
    # A1 全量接入（2026-12-21）：decide() 已读宋术可逆性（动作/单据闸门），decision["reversibility"] 进哈希；
    # 单据卡按 decision.reversibility 渲染（宋术 §6.2.2 / 药疗 §7.3 / 华术 §7.3）：
    #   RESCUE 全力抢救——维持抢救动作；CONTAIN 局部止损——停止增量投入（投入品需求声明已抑制）；
    #   STOP 放弃/改种——无介入，仅记录归档。
    _rev = dec.get("reversibility") or {}
    _rev_map = {
        "RESCUE": (ALERT_HEX[0], "全力抢救", "维持现有 Alert 决策，动作/单据不变"),
        "CONTAIN": (ALERT_HEX[1], "局部止损", "停止增量投入；投入品需求声明已抑制，止损与改种并行"),
        "STOP": (ALERT_HEX[3], "放弃/改种", "无介入，仅记录归档（华术 A 单口径）"),
    }
    _sh = _rev_map.get(_rev.get("code", "")) if _rev else None
    order_cards = []
    for o in dec["orders"]:
        rev_line = ""
        if _sh and o.get("type") == "Y-E" and int(o.get("alert_level") or 0) >= 3:
            rev_line = (
                f'<div class="order-meta" style="color:{_sh[0]}"><span class="k">宋术建议</span>'
                f'<b>{e(_sh[1])}</b> · {e(_sh[2])}'
                f' <span class="pnote">（宋术闸门：V={_rev.get("V", 0):.3f}，ΔV={_rev.get("delta", 0):+.3f}）</span></div>'
            )
        order_cards.append(f"""
        <div class="order">
          <div class="order-top"><span class="otype">{e(o['type'])}</span><span class="oname">{e(o['type_name'])}</span><span class="oid">{e(o['order_id'])}</span></div>
          <div class="order-meta">优先级 <b>{e(o['priority'])}</b> · Alert <b>{o['alert_level']}</b> · 响应 {('≤ ' + str(o['response_h']) + ' h') if o['response_h'] else '周期性'} · 确认 {e(o['confirm'])}</div>
          <div class="order-meta">对象 {e(o['target'])} · {e(o['stage'])} · 参数集群 {e(o['param_cluster'])}</div>
          <div class="order-meta">上级单 {e(o['parent_id'] or '—')} {'· 动作 ' + ', '.join(o['actions']) if o['actions'] else ''}</div>{rev_line}
        </div>""")
    orders_block = "".join(order_cards) if order_cards else '<div class="muted">S0 降级：不签发单据</div>'

    # ---------- 气候分位表 ----------
    q_rows = []
    for x in XIANG:
        q = clim["quantiles"][x]
        info = drv["xiang"][x]
        basis = "有驱动日" if q["basis"] == "positive" else "全部日"
        q_rows.append(
            f"<tr><td>{e(XIANG_CN[x])}</td><td class='num'>{f(info['value'], 2)}</td>"
            f"<td class='num'>{f(q['p50'], 2)}</td><td class='num'>{f(q['p75'], 2)}</td><td class='num'>{f(q['p90'], 2)}</td><td class='num'>{f(q['p97'], 2)}</td>"
            f"<td class='num'>{q['n_all']} / {q['n_pos']}（{basis}）</td><td class='num'>{info['alert_quantile']}</td></tr>"
        )

    # ---------- 页面 ----------
    css = """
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
.mini td:first-child,.mini th:first-child{white-space:nowrap}
.gloss-tbl td:nth-child(2),.gloss-tbl th:nth-child(2){white-space:nowrap;padding-left:10px;padding-right:8px}
.qtable th,.qtable td{white-space:nowrap}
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
.foot>div,.grid2>div,.hero-layout>div{min-width:0}
@media (max-width:640px){.wrap{padding:16px 12px 48px}.hconcl-v{font-size:27px}.hero h1{font-size:21px}.top{font-size:13px}.chans{grid-template-columns:1fr}.hconcl-row{grid-template-columns:1fr}.orders{grid-template-columns:1fr}.replay{display:block}.replay select{max-width:100%}.replay-receipts{max-width:100%}.hero-layout>div{min-width:0}.card.box{overflow-x:auto}}
.pie{display:grid;grid-template-columns:1fr 1.2fr 1.2fr;gap:10px}
@media (max-width:900px){.pie{grid-template-columns:1fr}}
.pcard{border:1px solid var(--line);border-radius:14px;padding:12px 14px;background:var(--card)}
.pcard-k{font-size:13px;color:var(--muted);letter-spacing:.5px;font-weight:600;margin-bottom:4px}
.pcard-v{font-size:24px;font-weight:700;line-height:1.2}
.pcard-s{font-size:14px;color:#3f3e37;line-height:1.6;margin-top:3px}
.sphere,.tornado{width:100%;height:auto;display:block}
.replay{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin:0 0 14px;padding:9px 12px;background:var(--card);border:1px solid var(--line);border-radius:12px;font-size:13px;color:var(--muted)}
.replay-label{font-weight:600;color:var(--ink)}
.replay select{padding:4px 8px;background:#fff;color:var(--ink);border:1px solid var(--line);border-radius:8px;font-size:13px;max-width:340px}
.replay-btn{color:var(--green);text-decoration:none;padding:2px 9px;border:1px solid var(--line);border-radius:8px;background:#fff}
.replay-live{padding:1px 9px;border-radius:999px;background:#efede6;color:var(--muted)}
.replay-live.ok{background:#e7f3ec;color:#2e7d54}
.replay-live.bad{background:#f9e0dd;color:#b3261e}
.replay-receipts{font-size:13px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:420px}
/* 2026-12-20：动态效果 + 小白友好附注 + 首屏结论 */
@keyframes qypulse{0%{box-shadow:0 0 0 0 #2e7d5477}70%{box-shadow:0 0 0 9px #2e7d5400}100%{box-shadow:0 0 0 0 #2e7d5400}}
@keyframes qygrow{from{transform:scaleX(0)}to{transform:scaleX(1)}}
@keyframes qyfade{from{opacity:0;transform:translateY(6px)}to{opacity:1;transform:none}}
.dot{animation:qypulse 2.4s ease-out infinite}
.card.box,.pcard,.ch{animation:qyfade .5s ease-out both}
.pbar-fill,.ch-bar>div,.hbar>div{transform-origin:left;animation:qygrow .9s cubic-bezier(.22,.8,.3,1) both}
.live-badge{display:inline-flex;align-items:center;gap:6px;padding:2px 10px;border-radius:999px;font-size:13px;background:#e7f0ea;color:#2e6b4f;border:1px solid #2e6b4f33}
.live-badge b{font-weight:700}
.live-badge .ldot{width:7px;height:7px;border-radius:50%;background:#2e7d54;display:inline-block;animation:qypulse 1.8s ease-out infinite}
.hero-verdict{display:inline-flex;align-items:center;gap:8px;padding:6px 14px;border-radius:999px;font-size:14px;font-weight:700;margin:2px 0 8px}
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
.num-ann{display:inline-block;margin-left:6px;font-size:13px;font-weight:400;color:var(--muted);border-bottom:1px dotted #b9b2a1;cursor:help;font-family:"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif}
.sec-ann{color:var(--muted);font-weight:400;font-size:13px;margin-left:8px}
.gloss{font-size:13px;text-align:left}
.hero-note{font-size:13px;color:var(--muted);margin-top:8px;line-height:1.6}
.tag small{font-weight:400;color:var(--muted);margin-left:4px;font-size:13px}
.ann{display:inline-block;font-size:13px;line-height:1.35;color:#6b6a60;border:1px solid #cfc8b8;border-radius:999px;padding:0 6px;margin-left:5px;cursor:help;vertical-align:1px;background:#fff}
.ann-b{font-size:13px;color:var(--muted);font-weight:400;margin-left:6px;letter-spacing:0}
.newdata{display:none;align-items:center;gap:10px;margin:0 0 12px;padding:9px 14px;border-radius:12px;background:#e7f0ea;border:1px solid #2e6b4f55;color:#1f4d38;font-size:14px}
.newdata.show{display:flex}
.newdata button{padding:3px 14px;border-radius:999px;border:1px solid #2e6b4f66;background:#fff;color:#2e6b4f;font-size:13px;cursor:pointer}
.hero h1 .h-ann{font-size:13px;font-family:"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;font-weight:400;color:var(--muted);margin-left:8px}
"""

    # 2026-12-18：大白话三句（首页给普通人看）
    _dom = drv["dominant"]
    _dom_pct = drv["xiang"][_dom].get("pct", 0.0)
    _dom_reason = drv["xiang"][_dom].get("reason") or "近期同期少见（气象分位 P{:.0f}）".format(_dom_pct)
    plain_why = "外部环境主要在<b>{}</b>上异常：{}。作物当前<b>{}</b>（综合感受分 {}，满分 1）。".format(
        e(drv["dominant_cn"]), e(_dom_reason), e(dec["state_cn"]), f(gxi["gxi"], 2))
    if not dec["actions"]:
        if not dec["routine"]:
            plain_do = "暂无必须处理的动作，按常规农事安排即可。"
        else:
            plain_do = "没有紧急动作；按常规做：" + e("、".join(r["name"] for r in dec["routine"][:3]))
    else:
        names = "、".join(a["name"] for a in dec["actions"][:3])
        plain_do = "今天建议做 {} 件事：<b>{}</b>。响应时限 <b>{}</b>，{}。".format(
            len(dec["actions"]), e(names), e(resp), e(dec["confirm"]))
    worry_txt, worry_hex, worry_bg = {3: ("立刻处理", "#b3261e", "#f9e0dd"), 2: ("需要处理", "#c2571a", "#f6ddd4"), 1: ("留意观察", "#b07d12", "#fbf1d9")}.get(alert, ("不用担心", "#2e7d54", "#e7f0ea"))

    # 2026-12-19：阳宅（环境设计体检）
    yz = sp.get("yangzhai") or {}
    if yz and not yz.get("error"):
        _dims = yz.get("dims") or {}
        _dorder = [("S", "空间秩序"), ("O", "环境适配"), ("Q", "气场流动"), ("M", "材质感知")]
        _dbars = ""
        for k, nm in _dorder:
            dd = _dims.get(k) or {}
            sc = dd.get("score")
            cv = dd.get("coverage", 0)
            if sc is None:
                _dbars += (f'<div class="ch"><div class="ch-name">{nm}</div><div class="ch-s" style="font-size:14px;color:var(--muted)">待录入</div>'
                           f'<div class="ch-meta">覆盖 {cv*100:.0f}%</div></div>')
            else:
                col = ALERT_HEX[0] if sc >= 78 else (ALERT_HEX[1] if sc >= 60 else ALERT_HEX[3])
                _dbars += (f'<div class="ch"><div class="ch-name">{nm}</div><div class="ch-s" style="font-size:21px">{sc:.1f}</div>'
                           f'<div class="ch-bar"><div style="width:{sc:.0f}%;background:{col}"></div></div>'
                           f'<div class="ch-meta">覆盖 {cv*100:.0f}%</div></div>')
        _inds = "".join(
            f'<tr><td>{e(ind.get("name",""))}</td><td class="num">{e(ind.get("value","—") if ind.get("value") is not None else "—")}</td>'
            f'<td class="num">{ind.get("score") if ind.get("score") is not None else "—"}</td>'
            f'<td><span class="chip {"chip-ok" if ind.get("band")=="适宜" else ("chip-warn" if ind.get("band") in ("临界","警戒") else "chip-mute")}">{e(ind.get("band",""))}</span></td>'
            f'<td class="pnote" style="text-align:left">{e(ind.get("source",""))}</td></tr>'
            for ind in (yz.get("indicators") or {}).values())
        _adv = "".join(f"<li>{e(a)}</li>" for a in yz.get("advice", [])) or "<li>暂无明显短板</li>"
        _todo = "、".join(t.get("code","") for t in yz.get("todo", []))
        _grade = yz.get("grade") or "—"
        yangzhai_html = (
            f'<div class="k">阳宅 · 环境设计体检（AHI {yz.get("AHI") if yz.get("AHI") is not None else "—"} · 覆盖 {yz.get("coverage",0)*100:.0f}% · {e(_grade)}）</div>'
            f'<div class="chans" style="grid-template-columns:repeat(4,1fr)">{_dbars}</div>'
            + (f'<div class="pnote" style="margin-top:4px">{e(yz.get("partial_note",""))}</div>' if yz.get("partial_note") else "")
            + f'<div class="routine" style="margin-top:8px"><div class="k">一级指标（6 项代理 + 7 项小单）</div>'
            f'<div class="table-wrap"><table class="ptable" style="min-width:520px"><thead><tr><th>指标</th><th class="num">值</th><th class="num">分</th><th>判定</th><th>来源</th></tr></thead><tbody>{_inds}</tbody></table></div>'
            f'<div class="k" style="margin-top:8px">待录入（{len(yz.get("todo",[]))} 项）</div><div class="pnote">{e(_todo) or "无"}</div>'
            f'<div class="k" style="margin-top:8px">阳宅单建议</div><ul>{_adv}</ul></div>'
        )
    else:
        yangzhai_html = '<div class="muted">阳宅未运行</div>'

    # 2026-12-19：宋术（消亡五维诊断）
    ss = sp.get("songshu") or {}
    if ss and not ss.get("error"):
        _d = ss.get("D") or {}
        _w = ss.get("W") or {}
        _e = ss.get("evidence") or {}
        _cands = "".join(
            f'<li><b>{e(c.get("name",""))}</b> · 后验 {c.get("posterior",0):.2f} <span class="pnote">{e(c.get("evidence",""))}</span></li>'
            for c in (_d.get("candidates") or [])[:3]) or "<li>无气象/土壤/光可推断的致死因子（证据不足）</li>"
        _rev_col = {"RESCUE": ALERT_HEX[0], "CONTAIN": ALERT_HEX[1], "STOP": ALERT_HEX[3]}.get(ss.get("reversibility",""), "var(--muted)")
        songshu_html = (
            f'<div class="k">宋术 · 消亡诊断（V={ss.get("V",0):.3f} · {e(ss.get("V_trend",""))} · 可逆性：<b style="color:{_rev_col}">{e(ss.get("reversibility_cn",""))}</b>）</div>'
            f'<div class="chans" style="grid-template-columns:repeat(3,1fr)">'
            f'<div class="ch"><div class="ch-name">死亡方式</div><div class="ch-s" style="font-size:14px">{e((ss.get("M") or {}).get("name",""))}</div><div class="ch-meta">{(ss.get("M") or {}).get("text","")}</div></div>'
            f'<div class="ch"><div class="ch-name">时序</div><div class="ch-s" style="font-size:14px">Δ {ss.get("delta",0):+.3f}</div><div class="ch-meta">{e((ss.get("T") or {}).get("text",""))}</div></div>'
            f'<div class="ch"><div class="ch-name">损伤微观</div><div class="ch-s" style="font-size:14px">{_w.get("max_ratio",0):.2f}</div><div class="ch-meta">{"已达临界" if _w.get("any_beyond_crit") else "未达临界"} · 受害覆盖 {((ss.get("I") or {}).get("coverage",0))*100:.0f}%</div></div>'
            f'</div>'
            f'<div class="routine"><div class="k">致死因子候选（后验 Top-3）</div><ul>{_cands}</ul>'
            f'<div class="k" style="margin-top:8px">证据链 {_e.get("chain",0):.2f} · 置信度 {_e.get("confidence",0):.2f} · {e(_e.get("grade",""))}</div>'
            f'<div class="pnote">{e(ss.get("note",""))}</div>'
            f'<div class="pnote">A1 全量接入（2026-12-21）：可逆性已进 decide——RESCUE 全力抢救 / CONTAIN 局部止损（停止增量投入，投入品需求声明抑制）/ STOP 放弃改种（仅记录归档）；Alert 等级语义不变。</div></div>'
        )
    else:
        songshu_html = '<div class="muted">宋术未运行</div>'

    # 2026-12-18：特化模块展示（华术五相 + 药疗六象）
    hs = sp.get("huashu") or {}
    yl = yl if 'yl' in dir() else (sp.get("yaoliao") or {})
    if hs and not hs.get("error"):
        _sa = hs.get("stage_alpha") or {}
        _bars = "".join(
            f'<div class="ch"><div class="ch-name">{e(PHASE_CN.get(k,k))}</div>'
            f'<div class="ch-s" style="font-size:21px">{v:.2f}</div>'
            f'<div class="ch-bar"><div style="width:{v*100:.0f}%;background:var(--green)"></div></div></div>'
            for k, v in _sa.items())
        _gates = "".join(f'<li>{e(g["rule"])}</li>' for g in hs.get("gates", [])) or "<li>无窗口门控触发</li>"
        huashu_html = (f'<div class="k">华术 · 五相介入（{e(hs.get("dominant_phase_cn",""))}主导）</div>'
                       f'<div class="chans" style="grid-template-columns:repeat(5,1fr)">{_bars}</div>'
                       f'<div class="routine"><div class="k">四象窗口门控（气阳→介入时机）</div><ul>{_gates}</ul></div>')
    else:
        huashu_html = '<div class="muted">华术未运行</div>'
    if yl and not yl.get("error"):
        _six = yl.get("six") or {}
        _six_bars = "".join(
            f'<div class="ch"><div class="ch-name">{e(SIX_CN.get(k,k))}</div>'
            f'<div class="ch-s" style="font-size:21px">{v:.2f}</div>'
            f'<div class="ch-bar"><div style="width:{v/2*100:.0f}%;background:{ALERT_HEX[0] if v<0.5 else (ALERT_HEX[1] if v<1.0 else ALERT_HEX[3])}"></div></div></div>'
            for k, v in _six.items())
        _mods = "".join(f'<li><b>{e(m["role"])}</b> · {e(m["target"])}：{e(m["demand"])}</li>' for m in yl.get("modules", [])) or "<li>六象平衡，无需配伍</li>"
        _hints = "".join(f'<li>{e(h["text"])}</li>' for h in yl.get("hints", []))
        yaoliao_html = (f'<div class="k">药疗 · 六象辨证（{e(yl.get("syndrome_cn",""))} · 偏失度 {yl.get("D",0):.2f} · {e(yl.get("level",""))}）</div>'
                        f'<div class="chans" style="grid-template-columns:repeat(3,1fr)">{_six_bars}</div>'
                        f'<div class="routine"><div class="k">君臣佐使 · 需求声明（不指定产品与剂量）</div><ul>{_mods}</ul>'
                        + (f'<div class="k" style="margin-top:8px">配伍提示</div><ul>{_hints}</ul>' if _hints else '')
                        + '</div>')
    else:
        yaoliao_html = '<div class="muted">药疗未运行</div>'

    html_doc = f"""<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>气阳 × 光相 · 植物版看板 · {e(snap['site_name'])} {e(prof['crop_name'])} {e(snap['date'])}</title>
<style>{css}</style>
</head>
<body>
<div class="wrap">
  <header class="top">
    <div class="brand"><span class="dot"></span>徐农分气阳 × 光相<em>植物版最小闭环引擎 v0</em></div>
    <div class="meta"><span id="liveclock" class="liveclock" title="本机实时时间">--:--:--</span> · 数据源 {e(meta['source_name'])} · 作物包 {e(prof['pack_id'])}</div>
  </header>
  <nav class="replay" aria-label="情景回放">
    <span class="replay-label">情景回放</span>
    <select id="replay-select" title="选择历史评估日回放（读 /api/runs）"><option value="">加载中…</option></select>
    <a class="replay-btn" id="replay-go" href="#" onclick="var v=document.getElementById('replay-select').value;if(v)location.href=v;return false;">回放</a>
    <a class="replay-btn" href="/">回到最新</a>
    <a class="replay-btn" href="/api/backup?download=1" title="在线备份 SQLite 到本地并校验哈希链">备份 DB</a>
    <span class="replay-live" id="sse-state" title="SSE 实时状态">SSE 连接中…</span>
    <span class="replay-label" style="margin-left:auto">动作回执</span>
    <span id="receipts" class="replay-receipts">—</span>
  </nav>
  <script>
  (function(){{
    var sel=document.getElementById('replay-select');
    fetch('/api/runs').then(function(r){{return r.json();}}).then(function(j){{
      var runs=j.runs||[]; sel.innerHTML='';
      runs.forEach(function(x){{
        var v='/runs/'+(x.assess_date||x.run_id)+'/index.html'; var o=document.createElement('option'); o.value=v; o.textContent=(x.assess_date||x.run_id)+'  '+x.hour+':00 · Alert '+x.alert+' · '+x.run_id;
        sel.appendChild(o);
      }});
      if(!runs.length){{ sel.innerHTML='<option value="">暂无历史 run</option>'; }}
    }}).catch(function(){{ sel.innerHTML='<option value="">API 不可用</option>'; }});
    fetch('/api/receipts').then(function(r){{return r.json();}}).then(function(j){{
      var el=document.getElementById('receipts'); var rs=j.receipts||[];
      if(!rs.length){{ el.textContent='暂无回执（执行事件 CMD_ACK/ACTUATOR_ON/ACTUATOR_OFF/RECEIPT）'; return; }}
      el.textContent=rs.map(function(x){{return x.assess_date+' '+x.type+' '+(x.event_id||'')+' '+x.action_key;}}).join(' · ');
    }}).catch(function(){{ document.getElementById('receipts').textContent='—'; }});
    if(window.EventSource){{
      var es=new EventSource('/api/stream');
      var st=document.getElementById('sse-state');
      es.onopen=function(){{ st.textContent='SSE 在线'; st.className='replay-live ok'; }};
      es.onerror=function(){{ st.textContent='SSE 断开'; st.className='replay-live bad'; }};
      es.onmessage=function(ev){{ st.textContent='SSE 在线 · '+(ev.data||'').slice(0,80); }};
    }} else {{ document.getElementById('sse-state').textContent='SSE 不支持'; }}
    // 2026-12-20：实时时钟（决策者看“现在几点”，不展示评估/观测时刻）
    (function(){{
      var el=document.getElementById('liveclock');
      if(!el) return;
      var p=function(n){{return (n<10?'0':'')+n;}};
      var tick=function(){{
        var d=new Date();
        el.textContent=d.getFullYear()+'-'+p(d.getMonth()+1)+'-'+p(d.getDate())+' '+p(d.getHours())+':'+p(d.getMinutes())+':'+p(d.getSeconds());
      }};
      tick(); setInterval(tick, 1000);
    }})();
    // 2026-12-20：动态感 —— 每 60s 检查新评估、结论卡轻呼吸
    var _gen='{e(meta.get("generated_at",""))}';
    setInterval(function(){{
      fetch('/api/runs').then(function(r){{return r.json();}}).then(function(j){{
        var runs=j.runs||[]; if(!runs.length) return;
        var top=runs[0]; var cr=(top.created_at||'').replace(' ','T');
        if(cr && _gen && cr > _gen.slice(0,19)){{ var nd=document.getElementById('newdata'); if(nd) nd.className='newdata show'; }}
      }}).catch(function(){{}});
    }}, 60000);
    var _pulse=function(){{ var el=document.querySelector('.pcard[style*="border-color"]'); if(el){{ el.style.transition='box-shadow .6s'; el.style.boxShadow='0 0 0 6px #2e7d5422'; setTimeout(function(){{ el.style.boxShadow=''; }}, 900); }} }};
    setInterval(_pulse, 8000);
  }})();
  </script>

  <div class="newdata" id="newdata"><span>有新数据，页面可刷新。</span><button type="button" onclick="location.reload()">刷新</button></div>

  <section class="hero card">
    <div class="hero-main">
      <div class="eyebrow">{e(snap['site_name'])} · {e(prof['crop_name'])} · {e(snap['stage_name'])}（GDD {f(snap['gdd_cum'], 0)} ℃·d <span class="ann" title="积温：把每天高于作物起点的温度累加起来，用来看作物长到哪一步">?</span>）</div>
      <h1>{headline}</h1>
      <p class="sub">播种 {e(snap['sowing_date'])} · 春化累积 {f(snap['vern_cdd'], 0)} ℃·d <span class="ann" title="春化：冬小麦需要经历一段低温才能正常抽穗开花">?</span> · 数据质量 {e(snap['data_quality'])}（缺测率 {snap['missing_rate'] * 100:.1f}%）</p>
      <div class="hero-tags">
        <span class="tag" style="background:{ALERT_BG[alert]};color:{ALERT_HEX[alert]};border-color:{ALERT_HEX[alert]}55;font-weight:700">Alert {alert} · {e(dec['state_cn'])}<small>体系等级 0–3</small></span>
        <span class="tag">优先级 <b>{e(dec['priority'])}</b><small>P0 最急</small></span>
        <span class="tag">响应时限 <b>{e(resp)}</b><small>多久内要动</small></span>
        <span class="tag">确认 <b>{e(dec['confirm'])}</b><small>谁拍板</small></span>
        <span class="tag mono">{e(dec['orders'][0]['order_id']) if dec['orders'] else 'S0 降级 · 无单据'}<small>单据号</small></span>
      </div>
    </div>
    <div class="hero-gauge">{gauge_svg(gxi['gxi'], alert, bands)}</div>
  </section>

  <section>
    <div class="sec-head"><span class="sec-num">01</span><h2>今天怎么样 · 一眼看懂</h2><span class="hint">先看结论，再看图；专业明细在下方 03–06 节</span></div>
    <div class="hero-layout">
      <div class="hconcl" style="border:1px solid {worry_hex}66;background:{worry_bg}">
        <div class="hconcl-k" style="color:{worry_hex}">今天的结论</div>
        <div class="hconcl-v" style="color:{worry_hex}">{worry_txt}</div>
        <div class="hconcl-s">{plain_why}</div>
        <div class="hconcl-s">{plain_do}</div>
        <div class="hconcl-row">
          <div class="pcard" style="border-color:{worry_hex}33;background:#ffffffcc">
            <div class="pcard-k">要不要担心</div>
            <div class="pcard-v" style="color:{worry_hex};font-size:21px">{worry_txt}</div>
            <div class="pcard-s">当前等级：{alert} 级 · {e(dec['state_cn'])}</div>
          </div>
          <div class="pcard" style="border-color:var(--line);background:#ffffffcc">
            <div class="pcard-k">为什么</div>
            <div class="pcard-s">{plain_why}</div>
          </div>
          <div class="pcard" style="border-color:var(--line);background:#ffffffcc;grid-column:1 / -1">
            <div class="pcard-k">要做什么</div>
            <div class="pcard-s">{plain_do}</div>
          </div>
        </div>
      </div>
      <div class="card box" style="padding:10px">{sphere_svg(window, drv['dominant'])}</div>
    </div>
    <div class="grid2" style="margin-top:12px">
      <div class="card box">{tornado_svg(drv, drv['dominant'])}</div>
      <div class="card box">
        <div class="k">这几个数字是什么？<span class="ann" title="把专业指标翻译成人话：越靠上越接近“正常”，越靠下越要留意">?</span></div>
        <table class="mini gloss-tbl" style="min-width:0">
          <thead><tr><th>指标</th><th class="num">当前</th><th>白话解释</th></tr></thead>
          <tbody>
            <tr><td><b>GXI</b> <span class="ann" title="植物综合感受分，0–1，越高越舒服">?</span></td><td class="num"><b>{gxi['gxi']:.2f}</b></td><td class="pnote gloss">植物的综合舒服程度（0–1），≥0.85 舒服，0.70–0.85 偏强，0.50–0.70 异常，&lt;0.50 严重</td></tr>
            <tr><td><b>Alert</b> <span class="ann" title="预警等级：取驱动、GXI、越界三者里最严重的">?</span></td><td class="num"><b>{alert} 级</b></td><td class="pnote gloss">综合预警：0 正常 / 1 偏强 / 2 异常 / 3 极端</td></tr>
            <tr><td><b>气候分位</b> <span class="ann" title="今年今天的值和过去 10 年同期比，排在什么位置；P90 表示比九成的年份都强">?</span></td><td class="num"><b>{e(drv['dominant_cn'])} P{drv['xiang'][drv['dominant']]['pct']:.0f}</b></td><td class="pnote gloss">和过去十年同期比排在哪：P75 以上算偏强，P90 以上异常，P97 以上极端</td></tr>
            <tr><td><b>响应时限</b> <span class="ann" title="从出结果起，多久之内要动手">?</span></td><td class="num"><b>{e(resp)}</b></td><td class="pnote gloss">从出结果起多久内要做完（越急时限越短）</td></tr>
          </tbody>
        </table>
      </div>
    </div>
  </section>

  <section>
    <div class="sec-head"><span class="sec-num">02</span><h2>该做什么 · 动作清单与单据</h2><span class="hint">Alert = max(Alert_QiYang, Alert_GXI, Alert_override) = max({drv['alert_d']}, {gxi['alert_gxi']}, {gxi.get('alert_override', 0)}) → <b>{alert}</b> · {e(dec['hysteresis']['note'])}</span></div>
    <div class="card box">
      {actions_block}
      <div class="k" style="margin-top:16px">单据（气阳 §H.2 派生链）</div>
      <div class="orders">{orders_block}</div>
    </div>
  </section>

  <section>
    <div class="sec-head"><span class="sec-num">03</span><h2>植物感受 · 光相四维感知与 GXI</h2><span class="hint">专业明细 · 光相 §D.3 健康分 → 通道分 → 物候加权 GXI · λ={gxi['lambda']}（{e(gxi['gx_stage_name'])}）</span></div>
    <div class="card box gxi-wrap">
      <div class="chans">{''.join(ch_cards)}</div>
      <div class="table-wrap">
        <table class="ptable">
          <thead><tr><th>参数（出处）</th><th class="num">观测值</th><th class="num">适宜范围</th><th class="num">健康分 h</th><th class="num">偏离度 d</th><th>状态</th><th class="num">有效权重</th></tr></thead>
          <tbody>{''.join(param_rows)}</tbody>
        </table>
      </div>
      <div class="inputs">D_dev（加权偏离度）= <b>{gxi['ddev']:.3f}</b> · PWI（植物福利指数）= <b>{gxi['pwi']:.3f}</b> · 观测覆盖（α 权重口径）= <b>{gxi['coverage'] * 100:.1f}%</b> · 主导通道 = <b>{e(gxi['k_star'] or '无（各通道均无拉低）')}</b> · 分档：Alert_GXI={gxi['alert_gxi']}（GXI 分档 {gxi['alert_gxi_band']} / D_dev 分档 {gxi['alert_ddev']} / 越界覆盖 {gxi['alert_override']}）</div>
    </div>
  </section>

  <section>
    <div class="sec-head"><span class="sec-num">04</span><h2>四象驱动 · 今天驱动力在哪一象</h2><span class="hint">专业明细 · 气阳 §3.3 四象驱动算子 · 气候分位 P75/P90/P97（{e(clim['years'])} ±{clim['half_window_days']} 天，n={clim['n_days']}）</span></div>
    <div>{''.join(xiang_rows)}</div>
  </section>

  <section>
    <div class="sec-head"><span class="sec-num">05</span><h2>近 {len(window)} 天走势 · 滞回与持续</h2><span class="hint">专业明细 · 升级即时；降级需连续 n=2 次满足 GXI ≥ 阈值 + 0.02 且无越界</span></div>
    <div class="card box">{trend_svg(window)}</div>
  </section>

  <section>
    <div class="sec-head"><span class="sec-num">06</span><h2>特化模块 · 华术介入 · 药疗六象 · 宋术消亡诊断 · 阳宅体检</h2><span class="hint">派生视图（不进哈希）· 华术 Φ₂ 外部（五相介入）· 药疗 Φ₂ 内部（六象辨证，只给需求声明）· 宋术 Φ₁ 内部（五维消亡诊断）· 阳宅 Φ₃ 外部（环境设计体检，部分 AHI 不评级）</span></div>
    <div class="grid2">
      <div class="card box">{huashu_html}</div>
      <div class="card box">{yaoliao_html}</div>
    </div>
    <div class="card box" style="margin-top:12px">{songshu_html}</div>
    <div class="card box" style="margin-top:12px">{yangzhai_html}</div>
  </section>

  <section class="foot">
    <div class="card notes">
      <h3>口径与出处</h3>
      <ul>
        <li>四象驱动算子：气阳 §3.3.1–§3.3.4；风象 u 取日最大风速，VPD 由日均温/日均 RH 计算；雨象 P(t) 取日均降水强度；雷象热害用日最高温、冷害用日最低温；电象 PAR 取当日峰值辐射换算。</li>
        <li>预警分位：气阳 §I.4.1（&lt;P75→0；P75–P90→1；P90–P97→2；&gt;P97→3）；复合触发 +1（上限 3）且需持续 {int(prof.get('persistence', 2))} 个周期；源文阈值见 §I.4.2（S1）。</li>
        <li>GXI：光相 §D.3.1 健康分（临界值处 h=0.5）→ §D.3.2 通道分与物候混合 α_k=(1−λ)W_k+λ·α_k^(s) → 分档 ≥0.85/0.70/0.50；Alert=max(Alert_GXI, Alert_D)。</li>
        <li>动作：光相 §D.4 动作库；目标值 clip(v, lo+ρr, hi−ρr)，ρ={f(prof['rho'], 2)}；投入品只给“需求声明”，不指定产品与剂量。</li>
        <li>单据与时限：气阳 §H.2（Y-F→Y-W→Y-O / Y-E）；Alert 2 响应时限取较严值 4h（光相 §D.3.4，气阳 ≤6h）。</li>
      </ul>
    </div>
    <div class="card notes">
      <h3>气候分位与数据口径</h3>
      <div class="table-wrap" style="margin-bottom:8px">
        <table class="mini qtable" style="min-width:0">
          <thead><tr><th>象</th><th class="num">驱动值</th><th class="num">P50</th><th class="num">P75</th><th class="num">P90</th><th class="num">P97</th><th class="num">样本<br>全/驱</th><th class="num">判级</th></tr></thead>
          <tbody>{''.join(q_rows)}</tbody>
        </table>
      </div>
      <ul>
        <li>数据源：{e(meta['source_name'])}（Open-Meteo forecast / archive API），拉取时间 {e(meta['fetched_at'])}；评估窗口 {len(window)} 天。</li>
        <li>零膨胀的象（旱季雨象/雷象）分位在“有驱动日”内计算；有驱动日样本 &lt; 10 时不启用分位判级，只用阈值判级。</li>
        <li>缺测率 &gt; 20% 降级 S0 判定（QYP-L0-G-13）；本次缺测率 {snap['missing_rate'] * 100:.1f}%。</li>
        <li>未观测参数（根际 NO₃⁻、根际 pH）不参与 GXI 加权；CO₂ 取大气本底 420 ppm；土壤含水量为 ERA5 0–7cm 折算的田间持水量百分比（代理）；UV 缺测时 UV 项按 0 计。{(' 备注：' + e('；'.join(snap['notes']))) if snap['notes'] else ''}</li>
        <li>参数集群：{e(prof['pack_id'])} · {e(prof['status'])}</li>
      </ul>
    </div>
  </section>

  <div class="footer">
    徐农分气阳 × 光相 · 植物版最小闭环引擎 v0 · 生成于 {e(meta['generated_at'])} · 确定性纯函数链路（无大模型算数）<br>
    原文依据：《徐农分气阳》§3.3 / §H.2 / §I.4 ·《徐农分光相》§D.3 / §D.4 / §E.4.3 / §E.5
  </div>
</div>
</body>
</html>
"""
    return html_doc
