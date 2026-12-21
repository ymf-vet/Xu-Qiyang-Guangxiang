"""验收测试：逐条对照《00_立项与范围.md》§5 的五条成功标准。

运行：python -m unittest discover -s tests -v
（需要 data/raw/ 下已有缓存；联网跑过一次 `python -m engine.run` 即可生成）
"""

from __future__ import annotations

import copy
import datetime as dt
import json
import math
import sys
import unittest
from pathlib import Path

BASE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BASE))

from engine.audit import (  # noqa: E402
    GENESIS,
    decision_hash,
    event_hash,
    payload_hash,
    profile_hash,
    record_audit,
    snapshot_hash,
    verify_chain,
)
from engine.dashboard import render_dashboard  # noqa: E402
from engine.decide import (  # noqa: E402
    build_actions,
    build_orders,
    decide,
    hysteresis_step,
    target_value,
)
from engine.drivers import (  # noqa: E402
    XIANG,
    alert_from_quantile,
    compound_today,
    compute_drivers,
    evaluate_drivers,
    percentile_rank,
)
from engine.fetch import ensure_data  # noqa: E402
from engine.gxi import alert_from_ddev, alert_from_gxi, evaluate_gxi, param_health  # noqa: E402
from engine.pipeline import prepare_climatology, run_window  # noqa: E402
from engine.preprocess import build_snapshot  # noqa: E402
from engine.profiles import channel_weights, load_profile, normalized_weights  # noqa: E402

PROFILE_PATH = BASE / "profiles" / "wheat_zhengzhou.json"
TODAY = dt.date(2026, 12, 16)


def cached(profile, date: dt.date):
    try:
        return ensure_data(profile, date, window_days=7, offline=True)
    except Exception:  # noqa: BLE001
        return None


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.prof = load_profile(PROFILE_PATH)
        cls.today_data = cached(cls.prof, TODAY)
        if cls.today_data is None:
            raise unittest.SkipTest("缺少 data/raw 缓存：先联网运行一次 python -m engine.run")
        cls.result = run_window(cls.prof, cls.today_data, TODAY, hour=13, window_days=7)
        cls.snap = cls.result["snapshot"]


class TestA1FourDrivers(Base):
    """验收 1：四象驱动算子可对一组真实气象数据算出 4 个数值。"""

    def test_four_values_finite(self):
        x = self.result["drivers"]["xiang"]
        self.assertEqual(set(x.keys()), set(XIANG))
        for k in XIANG:
            self.assertIsInstance(x[k]["value"], float)
            self.assertTrue(math.isfinite(x[k]["value"]))

    def test_wind_formula_matches_source(self):
        """D_wind = c_trans·u·(es−ea) + c_gas·u·(Ca−Ci) − c_mech·max(u−u_crit,0)²"""
        s, cfg = self.snap, self.prof["drivers"]["wind"]
        es = 0.6108 * math.exp(17.27 * s["t_mean"] / (s["t_mean"] + 237.3))
        ea = es * s["rh_mean"] / 100.0
        u = s["wind_max"]
        expect = cfg["c_trans"] * u * max(es - ea, 0.0) + cfg["c_gas"] * u * (cfg["ca_ppm"] - cfg["ci_ppm"]) / 1000.0
        got = self.result["drivers"]["xiang"]["wind"]["value"]
        self.assertAlmostEqual(got, expect, places=9)

    def test_rain_and_thunder_and_electric_terms(self):
        """分项之和 = 驱动值；分项数正确。"""
        for k, n_terms in (("wind", 3), ("rain", 4), ("thunder", 3), ("electric", 4)):
            info = self.result["drivers"]["xiang"][k]
            self.assertEqual(len(info["terms"]), n_terms, k)
            self.assertAlmostEqual(sum(t["value"] for t in info["terms"]), info["value"], places=9, msg=k)

    def test_each_window_day_has_four_drivers(self):
        data = self.today_data
        snap0 = self.snap
        clim = prepare_climatology(self.prof, data["clim_raw"], snap0)
        for w in self.result["window"]:
            snap = build_snapshot(data["daily"], data["hourly"], self.prof, w["date"], 13)
            d = compute_drivers(snap, self.prof)
            self.assertEqual(set(d.keys()), set(XIANG))
            self.assertTrue(all(math.isfinite(d[k]["value"]) for k in XIANG))

    def test_real_data_values_are_plausible(self):
        """今日郑州真实数据：风/雨/雷/电 驱动值在合理量级（防公式量纲错误）。"""
        x = self.result["drivers"]["xiang"]
        self.assertGreater(x["wind"]["value"], 0)
        self.assertGreater(x["electric"]["value"], 0)
        self.assertLess(x["wind"]["value"], 50)
        self.assertLess(x["electric"]["value"], 100)


class TestA2GxiAndAlert(Base):
    """验收 2：GXI 四通道加权 → Alert 0–3，且与原文阈值/分位口径一致。"""

    def test_gxi_band_boundaries(self):
        bands = self.prof["gxi"]["bands"]
        self.assertEqual(alert_from_gxi(0.85, bands), 0)
        self.assertEqual(alert_from_gxi(1.0, bands), 0)
        self.assertEqual(alert_from_gxi(0.8499, bands), 1)
        self.assertEqual(alert_from_gxi(0.70, bands), 1)
        self.assertEqual(alert_from_gxi(0.6999, bands), 2)
        self.assertEqual(alert_from_gxi(0.50, bands), 2)
        self.assertEqual(alert_from_gxi(0.4999, bands), 3)
        self.assertEqual(alert_from_gxi(0.0, bands), 3)

    def test_ddev_band_boundaries(self):
        db = self.prof["gxi"]["ddev_bands"]
        self.assertEqual(alert_from_ddev(0.0, db), 0)
        self.assertEqual(alert_from_ddev(0.30, db), 1)
        self.assertEqual(alert_from_ddev(0.60, db), 2)
        self.assertEqual(alert_from_ddev(1.00, db), 3)

    def test_quantile_boundaries(self):
        q = self.prof["drivers"]["quantile_alert"]
        self.assertEqual(alert_from_quantile(0.0, q), 0)
        self.assertEqual(alert_from_quantile(74.9, q), 0)
        self.assertEqual(alert_from_quantile(75.0, q), 1)
        self.assertEqual(alert_from_quantile(89.9, q), 1)
        self.assertEqual(alert_from_quantile(90.0, q), 2)
        self.assertEqual(alert_from_quantile(96.9, q), 2)
        self.assertEqual(alert_from_quantile(97.0, q), 3)
        self.assertEqual(alert_from_quantile(100.0, q), 3)

    def test_percentile_rank(self):
        samples = [0.0, 1.0, 2.0, 3.0, 4.0]
        self.assertEqual(percentile_rank(samples, 0.0), 0.0)
        self.assertEqual(percentile_rank(samples, 2.0), 40.0)
        self.assertEqual(percentile_rank(samples, 5.0), 100.0)

    def test_health_at_critical_is_half(self):
        """光相 D.3.1：临界值处 h = h_c = 0.5。"""
        h = param_health(8, 20, 50, 8, 100, h_c=0.5)
        self.assertAlmostEqual(h["h"], 0.5, places=9)
        self.assertAlmostEqual(h["d"], 1.0, places=9)
        h2 = param_health(100, 20, 50, 8, 100, h_c=0.5)
        self.assertAlmostEqual(h2["h"], 0.5, places=9)
        self.assertAlmostEqual(h2["d"], 1.0, places=9)
        # 范围内 h=1
        h3 = param_health(35, 20, 50, 8, 100, h_c=0.5)
        self.assertEqual(h3["h"], 1.0)
        self.assertEqual(h3["d"], 0.0)

    def test_gxi_recomputable_from_explain(self):
        """GXI 可由解释字段复算：Σ w_eff·h / Σ w_eff。"""
        g = self.result["gxi"]
        num = sum(r["w_eff"] * r["h"] for r in g["params"] if r["h"] is not None)
        den = sum(r["w_eff"] for r in g["params"] if r["h"] is not None)
        self.assertAlmostEqual(g["gxi"], num / den, places=9)
        self.assertEqual(len(g["params"]), len(self.prof["params"]))

    def test_gxi_in_range_and_four_channels(self):
        g = self.result["gxi"]
        self.assertGreaterEqual(g["gxi"], 0.0)
        self.assertLessEqual(g["gxi"], 1.0)
        # 四个通道都参与（小麦 C 通道有 CO₂ 参考值）
        for k in ("L", "C", "M", "T"):
            self.assertIsNotNone(g["channels"][k]["S"], k)
        # 物候混合后 α 之和 = 1
        self.assertAlmostEqual(sum(g["channels"][k]["alpha"] for k in ("L", "C", "M", "T")), 1.0, places=9)

    def test_alert_is_max_of_gxi_and_drivers(self):
        for w in self.result["window"]:
            self.assertEqual(w["raw_alert"], max(w["alert_gxi"], w["alert_d"]), w["date"])

    def test_gxi_alert_bands_on_synthetic_stress(self):
        """合成高温干旱快照：GXI 降档，Alert_GXI 抬升，且 Alert = max(Alert_GXI, Alert_D)。"""
        s = copy.deepcopy(self.snap)
        s.update({
            "stage_code": "GF", "stage_name": "灌浆期", "gx_stage": "GX-S-05", "gx_stage_name": "果实/种子发育",
            "lai": 5.0, "t_air": 31.0, "t_max": 36.0, "t_min": 22.0, "t_mean": 31.0,
            "par_umol": 1800.0, "par_peak_umol": 1900.0, "precip_sum": 0.0, "rh_max": 30.0, "rh_mean": 30.0,
            "soil_moisture_pct": 35.0, "wind_ms": 11.0, "wind_max": 11.0, "vern_cdd": 520.0, "rh": 30.0,
        })
        g = evaluate_gxi(s, self.prof)
        d = evaluate_drivers(s, self.prof, None)
        dec, _ = decide(s, self.prof, g, d, None)
        self.assertLess(g["gxi"], 0.85)
        self.assertGreaterEqual(g["alert_gxi"], 2)
        self.assertEqual(d["alert_d"], 2)  # 风速 11 m/s ≥ 10 胁迫；日均温 31℃ ≥ 28 胁迫（未到致死 32）
        self.assertEqual(dec["raw_alert"], max(g["alert_gxi"], d["alert_d"]))
        self.assertGreaterEqual(dec["alert"], 2)
        self.assertTrue(dec["actions"])

    def test_hysteresis_rules(self):
        bands = self.prof["gxi"]["bands"]
        # 升级即时
        self.assertEqual(hysteresis_step(2, 0, 0.60, bands, 0, 0, n=2, margin=0.02), (2, 0))
        # 降级：第 1 次满足 → 保留，pending=1
        self.assertEqual(hysteresis_step(1, 2, 0.80, bands, 0, 0, n=2, margin=0.02, pending=0), (2, 1))
        # 第 2 次连续满足 → 降级
        self.assertEqual(hysteresis_step(1, 2, 0.80, bands, 0, 0, n=2, margin=0.02, pending=1), (1, 0))
        # 裕度不足（0.71 < 0.70+0.02）→ 不降级、计数清零
        self.assertEqual(hysteresis_step(1, 2, 0.71, bands, 0, 0, n=2, margin=0.02, pending=1), (2, 0))
        # 有越界覆盖 → 不降级
        self.assertEqual(hysteresis_step(1, 2, 0.90, bands, 2, 0, n=2, margin=0.02, pending=1), (2, 0))
        # 降 0 档需 GXI ≥ 0.85+0.02：0.86 不足裕度 → 不降级、计数清零
        self.assertEqual(hysteresis_step(0, 1, 0.86, bands, 0, 0, n=2, margin=0.02, pending=0), (1, 0))
        self.assertEqual(hysteresis_step(0, 1, 0.88, bands, 0, 0, n=2, margin=0.02, pending=0), (1, 1))
        self.assertEqual(hysteresis_step(0, 1, 0.88, bands, 0, 0, n=2, margin=0.02, pending=1), (0, 0))

    def test_window_hysteresis_never_below_raw(self):
        for w in self.result["window"]:
            self.assertGreaterEqual(w["alert"], w["raw_alert"], w["date"])

    def test_compound_persistence_bonus(self):
        """复合触发 +1（上限 3）且需持续 2 个周期。"""
        s = copy.deepcopy(self.snap)
        # 雨象：42mm 降水 → D_rain ≈ 0.945；雷象：t_max=29 → 热害项 -0.32；t_mean 保持低温避免阈值触发
        s.update({"precip_sum": 42.0, "t_max": 29.0, "t_mean": 5.0, "t_min": 0.0, "rh_max": 60.0, "stage_code": "WT"})
        clim = {
            "rain": [0.01 * i for i in range(1, 101)],       # 0.90 → P90（分位 90–97 → 2 级）
            "thunder": [0.004 * i for i in range(1, 101)],   # 0.32 → P80（分位 75–90 → 1 级）
            "wind": [0.1 * i for i in range(1, 101)],
            "electric": [0.1 * i for i in range(1, 101)],
        }
        n_pos = {k: len(v) for k, v in clim.items()}
        d1 = evaluate_drivers(s, self.prof, clim, prev_compound_ids=None, n_pos=n_pos)
        self.assertEqual(d1["xiang"]["rain"]["alert"], 2)
        self.assertEqual(d1["xiang"]["thunder"]["alert"], 1)
        ids = {c["id"] for c in d1["compound_today"]}
        self.assertIn("storm_convection", ids)
        self.assertEqual(d1["compound_bonus"], 0)
        self.assertEqual(d1["alert_d"], 2)
        # 连续第 2 个周期：bonus +1 → 3
        d2 = evaluate_drivers(s, self.prof, clim, prev_compound_ids=ids, n_pos=n_pos)
        self.assertEqual(d2["compound_sustained"], ["storm_convection"])
        self.assertEqual(d2["compound_bonus"], 1)
        self.assertEqual(d2["alert_d"], 3)

    def test_compound_today_cold_wave(self):
        pct = {"wind": 95, "rain": 0, "thunder": 0, "electric": 0}
        inp = {"stage_code": "WT", "t_min": -16.0}
        names = [c["id"] for c in compound_today(pct, inp, self.prof)]
        self.assertIn("cold_wave_wind", names)


class TestA3ActionsAndOrders(Base):
    """验收 3：输出一张“该做什么”的动作清单（含优先级/时限）+ 单据。"""

    def test_today_alert0_routine_and_yf(self):
        d = self.result["decision"]
        self.assertEqual(d["alert"], 0)
        self.assertEqual(d["priority"], "P3")
        self.assertIsNone(d["response_h"])
        self.assertEqual(d["confirm"], "自动")
        self.assertTrue(d["routine"])
        self.assertEqual([o["type"] for o in d["orders"]], ["Y-F"])
        self.assertEqual(d["orders"][0]["order_id"], "QY-Y-F-410-20261216-001")

    def test_target_clip_rho(self):
        # [60, 80]，ρ=0.25 → 目标区间 [62.5, 77.5]
        self.assertEqual(target_value(81.7, 60, 80, 40, 95, 0.25), 77.5)
        self.assertEqual(target_value(30.0, 60, 80, 40, 95, 0.25), 62.5)
        self.assertEqual(target_value(70.0, 60, 80, 40, 95, 0.25), 70.0)
        # 单侧 [12, ∞)，crit_lo=10 → 下界 12+0.25*2=12.5
        self.assertAlmostEqual(target_value(9.0, 12, None, 10, None, 0.25), 12.5)

    def test_stress_case_2026_05_17(self):
        data = cached(self.prof, dt.date(2026, 5, 17))
        if data is None:
            self.skipTest("缺少 2026-05-17 缓存")
        r = run_window(self.prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        d = r["decision"]
        self.assertEqual(d["alert"], 2)
        self.assertEqual(d["priority"], "P1")
        self.assertEqual(d["response_h"], 4)
        self.assertEqual(d["confirm"], "人工确认（可预授权）")
        self.assertTrue(d["actions"])
        codes = [a["code"] for a in d["actions"]]
        self.assertIn("GX-ACT-T06", codes)  # 清沟排水（露地）——由雨象 2 级预警驱动
        self.assertIn("GX-ACT-C03", codes)  # 根际增氧、排水晒田——由雨象 2 级预警驱动
        # 动作门限（d_min=0.30）：05-17 的 WHT-T2 83.8%（d=0.25）仅偏离、未达门限 → 不生成参数动作，只进监测提示
        t2 = next(r for r in r["gxi"]["params"] if r["id"] == "WHT-T2")
        self.assertEqual(t2["status"], "偏离")
        self.assertLess(t2["d"], 0.30)
        self.assertTrue(any(x["code"] == "PARAM-DEV" and "土壤含水量" in x["name"] for x in d["routine"]))
        t06 = next(a for a in d["actions"] if a["code"] == "GX-ACT-T06")
        self.assertEqual(t06["priority"], "P1")
        self.assertEqual(t06["doc_type"], "Y-O")
        self.assertTrue(t06["guard"])
        self.assertEqual([o["type"] for o in d["orders"]], ["Y-F", "Y-W", "Y-O"])
        # 派生链：Y-O 的 parent 是 Y-W
        self.assertEqual(d["orders"][2]["parent_id"], d["orders"][1]["order_id"])

    def test_severe_case_2026_06_03(self):
        """06-03 Alert 3（V=0.748 局部止损）：宋术闸门抑制投入品需求声明 C05（A1，2026-12-21）。"""
        data = cached(self.prof, dt.date(2026, 6, 3))
        if data is None:
            self.skipTest("缺少 2026-06-03 缓存")
        r = run_window(self.prof, data, dt.date(2026, 6, 3), hour=13, window_days=7)
        d = r["decision"]
        self.assertEqual(d["alert"], 3)
        self.assertEqual(d["priority"], "P0")
        self.assertEqual(d["response_h"], 1)
        self.assertEqual(d["confirm"], "必须人工确认")
        self.assertIn("Y-E", [o["type"] for o in d["orders"]])
        self.assertEqual(d["reversibility"]["code"], "CONTAIN")
        self.assertTrue(d["actions"])
        codes = [a["code"] for a in d["actions"]]
        self.assertIn("GX-ACT-T08", codes)
        # A1 宋术闸门：CONTAIN 局部止损 → 投入品需求声明 C05 被抑制（药疗 §7.3）
        self.assertNotIn("GX-ACT-C05", codes)
        sup = {x["code"]: x for x in d["suppressed_actions"]}
        self.assertIn("GX-ACT-C05", sup)
        self.assertIn("宋术可逆性=局部止损", sup["GX-ACT-C05"]["reason"])

    def test_input_declaration_has_no_product_or_dose(self):
        """投入品动作只生成需求声明，不指定产品与剂量。"""
        lib = self.prof["action_library"]
        decl = {k: v for k, v in lib.items() if v["kind"] == "input_declaration"}
        self.assertEqual(set(decl.keys()), {"GX-ACT-C01", "GX-ACT-C04", "GX-ACT-C05"})
        for k, v in decl.items():
            self.assertIn("需求声明", v["name"])
            self.assertIn("不指定产品与剂量", v["guard"])
        # 合成一个需要 C01 的场景（pH 偏低）——但 pH 未观测，这里验证动作构造器的 demand 字段
        s = copy.deepcopy(self.snap)
        g = evaluate_gxi(s, self.prof)
        # 手动把一条参数置为越界，验证 demand 文本
        for r in g["params"]:
            if r["id"] == "WHT-C2":
                r.update({"status": "偏离", "side": "low", "value": 5.5, "lo": 6.0, "hi": 7.5, "h": 0.9, "d": 0.33, "unit": "—", "name": "根际 pH"})
        acts = build_actions(s, self.prof, g, {"xiang": self.result["drivers"]["xiang"], "compound_today": [], "alert_d": 0}, 2, False)
        decls = acts["demand_declarations"]
        self.assertTrue(decls)
        for a in decls:
            self.assertIn("不指定产品与剂量", a["demand"])
            self.assertNotIn("kg/亩", a["demand"])
            self.assertNotIn("ml", a["demand"])

    def test_every_action_has_priority_and_time(self):
        data = cached(self.prof, dt.date(2026, 4, 8))
        if data is None:
            self.skipTest("缺少 2026-04-08 缓存")
        r = run_window(self.prof, data, dt.date(2026, 4, 8), hour=13, window_days=7)
        d = r["decision"]
        for a in d["actions"]:
            for key in ("priority", "response_h", "confirm", "doc_type", "reasons", "guard", "acceptance"):
                self.assertIn(key, a)
                self.assertIsNotNone(a[key])
            self.assertEqual(a["priority"], d["priority"])


class TestA4Dashboard(Base):
    """验收 4：有一页看板能看出“今天驱动力在哪一象、植物感受如何、要做什么”。"""

    def test_dashboard_contains_three_answers(self):
        html = render_dashboard(self.result)
        self.assertGreater(len(html), 20000)
        for needle in ("四象驱动", "植物感受", "该做什么", "今天驱动力在", "Alert 0", "郑州", "冬小麦", "GXI 综合感知指数", "近 7 天走势"):
            self.assertIn(needle, html, needle)
        # 自包含：无外部资源（CSS/SVG 内联，脚本仅同源 /api 的相对 fetch/EventSource，无外部 URL / <link / src=）
        self.assertNotIn("http://", html)
        self.assertNotIn("https://", html)
        self.assertNotIn("<link", html)
        self.assertNotIn("src=", html)
        # 情景回放 + 回执 + SSE 接线（2026-12-17）：同源相对路径，API 不可用时只影响回放/状态文字，看板本体可读
        self.assertIn("情景回放", html)
        self.assertIn("/api/runs", html)
        self.assertIn("/api/stream", html)
        self.assertIn("动作回执", html)

    def test_dashboard_alert2_has_actions(self):
        data = cached(self.prof, dt.date(2026, 5, 17))
        if data is None:
            self.skipTest("缺少 2026-05-17 缓存")
        r = run_window(self.prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        html = render_dashboard(r)
        self.assertIn("Alert 2", html)
        self.assertIn("GX-ACT-T06", html)
        self.assertIn("GX-ACT-C03", html)
        self.assertIn("QY-Y-W-410-20260517-001", html)
        self.assertIn("Y-O", html)

    def test_dashboard_plain_first_screen_and_live_cues(self):
        """2026-12-20：首屏结论明确 + 白话附注 + 动态感（自动检查新数据/动画），不写设计提示语、不重复显示时间。"""
        html = render_dashboard(self.result)
        for needle in ("今天的结论", "要不要担心", "为什么", "要做什么", "这几个数字是什么",
                       "newdata", "qypulse", "qygrow", "植物综合感受分"):
            self.assertIn(needle, html, needle)
        # 白话附注（悬停提示）存在
        self.assertIn('class="ann"', html)
        self.assertIn("积温：", html)
        # 不写设计说明类文案、不重复生成时间/时钟
        for banned in ("这就是今天的结论", "看不懂专业词", "会显示提示", "页面生成于", "评估时刻", "实时观测"):
            self.assertNotIn(banned, html, banned)
        # 2026-12-20：顶部改为实时时钟（浏览器本机时间，每秒刷新）
        self.assertIn('id="liveclock"', html)
        self.assertIn("setInterval(tick, 1000)", html)
        # 首屏顺序：结论卡在专业区块之前
        self.assertLess(html.find("今天的结论"), html.find("植物感受 · 光相四维感知与 GXI"))


class TestA5CropPack(Base):
    """验收 5：一个作物的参数包（含阈值、物候权重）可复算、可解释。"""

    def test_weights_normalized_and_match_source(self):
        nw = normalized_weights(self.prof)
        self.assertAlmostEqual(sum(nw.values()), 1.0, places=9)
        self.assertAlmostEqual(sum(p["weight"] for p in self.prof["params"]), 1.58, places=9)  # 原文原权重合计
        w = channel_weights(self.prof)
        self.assertAlmostEqual(w["L"], 0.329, places=3)
        self.assertAlmostEqual(w["C"], 0.228, places=3)
        self.assertAlmostEqual(w["M"], 0.127, places=3)
        self.assertAlmostEqual(w["T"], 0.316, places=3)

    def test_stage_weights_from_source(self):
        sw = self.prof["stage_weights"]
        for sid, row in sw.items():
            self.assertAlmostEqual(row["L"] + row["C"] + row["M"] + row["T"], 1.0, places=6, msg=sid)
        self.assertEqual(sw["GX-S-06"], {"name": "休眠期", "L": 0.15, "C": 0.20, "M": 0.15, "T": 0.50})

    def test_every_param_has_provenance(self):
        for p in self.prof["params"]:
            self.assertTrue(p.get("provenance"), p["id"])
            self.assertIn("obs", p)
            self.assertIn(p["channel"], ("L", "C", "M", "T"))

    def test_pack_explainable(self):
        g = self.result["gxi"]
        for r in g["params"]:
            self.assertTrue(r["provenance"])
            if r["status"] in ("正常", "偏离", "越界"):
                self.assertIsNotNone(r["h"])
                self.assertIsNotNone(r["d"])
                self.assertIsNotNone(r["value"])
            else:
                self.assertTrue(r.get("status_note"), r["id"])
        # 未观测/不适用必须写明原因
        self.assertTrue(g["unobserved"])
        for u in g["unobserved"]:
            self.assertTrue(u["reason"])
        # 复算：今天 GXI ≈ 1.0（水平衡含水率 82% 略偏离 80% 上限 → T2 h=0.93，GXI 0.998；其余参数均适宜）
        self.assertGreater(g["gxi"], 0.99)
        self.assertLessEqual(g["gxi"], 1.0)
        # 可由参数行 w_eff × h 复算（GXI = Σ w_eff·h / Σ w_eff）
        num = sum(r["w_eff"] * r["h"] for r in g["params"] if r.get("w_eff") and r.get("h") is not None)
        den = sum(r["w_eff"] for r in g["params"] if r.get("w_eff"))
        self.assertGreater(den, 0.5)
        self.assertAlmostEqual(g["gxi"], num / den, places=9)

    def test_gdd_and_stage(self):
        s = self.snap
        self.assertEqual(s["sowing_date"], "2026-10-12")
        self.assertEqual(s["stage_code"], "WT")
        self.assertEqual(s["days_since_sowing"], 66)
        self.assertGreater(s["gdd_cum"], 600)
        self.assertLess(s["gdd_cum"], 950)
        self.assertGreater(s["vern_cdd"], 100)


class TestS0Degrade(Base):
    """缺测率 > 20% → S0 降级判定（QYP-L0-G-13）。"""

    def test_missing_rate_triggers_s0(self):
        hourly = copy.deepcopy(self.today_data["hourly"])
        times = hourly["time"]
        idx = [i for i, t in enumerate(times) if t.startswith("2026-12-16T")]
        # 抹掉当天 30% 的核心变量
        n_blank = 0
        for var in ("temperature_2m", "relative_humidity_2m", "precipitation", "wind_speed_10m", "shortwave_radiation", "soil_moisture_0_to_7cm"):
            for i in idx[:7]:
                hourly[var][i] = None
                n_blank += 1
        snap = build_snapshot(self.today_data["daily"], hourly, self.prof, "2026-12-16", 13)
        self.assertGreater(snap["missing_rate"], 0.20)
        self.assertTrue(snap["degraded_s0"])
        g = evaluate_gxi(snap, self.prof)
        d = evaluate_drivers(snap, self.prof, None)
        dec, state = decide(snap, self.prof, g, d, None)
        self.assertEqual(dec["alert"], 0)
        self.assertTrue(dec["s0_degraded"])
        self.assertEqual(dec["orders"], [])
        self.assertEqual(dec["actions"], [])
        self.assertTrue(any(r["code"] == "S0-DEGRADED" for r in dec["routine"]))
        self.assertEqual(state["alert"], 0)


class TestSceneFilter(Base):
    """动作库场景字段：露地过滤设施专有动作，有替代的改用替代动作。"""

    def test_every_action_has_scene_and_valid_substitute(self):
        lib = self.prof["action_library"]
        for code, meta in lib.items():
            self.assertIn(meta.get("scene"), ("field", "facility", "both"), code)
            sub = meta.get("substitute")
            if sub is not None:
                self.assertIn(sub, lib, code)
        self.assertEqual(self.prof["site"]["scene"], "field")

    def test_field_filters_facility_actions_2026_05_17(self):
        data = cached(self.prof, dt.date(2026, 5, 17))
        if data is None:
            self.skipTest("缺少 2026-05-17 缓存")
        r = run_window(self.prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        d = r["decision"]
        codes = [a["code"] for a in d["actions"]]
        self.assertNotIn("GX-ACT-T03", codes)
        self.assertNotIn("GX-ACT-T01", codes)  # 露地不再用通用“灌溉、排水”，改用清沟排水 T06
        self.assertIn("GX-ACT-T06", codes)
        # 2026-12-17 动作门限：05-17 的 WHT-T1 26.6℃ 仅偏离 d=0.10（低于 0.30）→ 不再触发 T03→T08；
        # 原"温偏高→喷灌降温 T08"的替代路径改用合成参数验证（见下）
        self.assertNotIn("GX-ACT-T08", codes)
        for a in d["actions"]:
            self.assertIn(self.prof["action_library"][a["code"]]["scene"], ("field", "both"), a["code"])
        # 合成：把 WHT-T1 推过门限（28.5℃ > hi 26，d≈0.36）→ 设施 T03 在露地被替代为 T08
        s2 = copy.deepcopy(r["snapshot"])
        s2.update({"t_air": 28.5})
        g2 = evaluate_gxi(s2, self.prof)
        t1 = next(x for x in g2["params"] if x["id"] == "WHT-T1")
        self.assertGreaterEqual(t1["d"], 0.30)
        zero = {"alert": 0, "value": 0.0, "pct": 0.0, "alert_threshold": 0, "reason": "", "terms": []}
        drv = {"xiang": {"wind": dict(zero), "rain": dict(zero), "thunder": dict(zero), "electric": dict(zero)},
               "compound_today": [], "alert_d": 0}
        acts = build_actions(s2, self.prof, g2, drv, 1, False)
        codes2 = [a["code"] for a in acts["actions"]]
        self.assertIn("GX-ACT-T08", codes2)
        sup = {x["code"]: x for x in acts["suppressed"]}
        self.assertIn("GX-ACT-T03", sup)
        self.assertEqual(sup["GX-ACT-T03"]["substitute"], "GX-ACT-T08")
        t08 = next(a for a in acts["actions"] if a["code"] == "GX-ACT-T08")
        self.assertIn("GX-ACT-T03", t08.get("substituted_from", []))
        self.assertTrue(any("替代设施动作 GX-ACT-T03" in x for x in t08["reasons"]))

    def test_field_actions_in_library_and_mapped(self):
        """露地专有动作入动作库并挂到参数/驱动映射。"""
        lib = self.prof["action_library"]
        for code in ("GX-ACT-T06", "GX-ACT-T07", "GX-ACT-T08", "GX-ACT-C05"):
            self.assertIn(code, lib)
            self.assertEqual(lib[code]["scene"], "field", code)
        self.assertIn("GX-ACT-T06", self.prof["param_actions"]["WHT-T2"]["high"])
        self.assertIn("GX-ACT-T08", self.prof["param_actions"]["WHT-T1"]["high"])
        self.assertEqual(self.prof["driver_actions"]["rain"]["2"], ["GX-ACT-T06", "GX-ACT-C03"])
        self.assertIn("GX-ACT-T07", self.prof["driver_actions"]["thunder_cold"])

    def test_cold_wave_triggers_field_compaction(self):
        """寒潮/低温（雷象冷害）→ 覆盖保温 T02 + 露地镇压保墒 T07。"""
        s = copy.deepcopy(self.snap)
        s.update({"stage_code": "WT", "t_min": -16.0, "t_mean": 2.0})
        zero = {"alert": 0, "value": 0.0, "pct": 0.0, "alert_threshold": 0, "reason": "", "terms": []}
        drv = {
            "xiang": {
                "wind": dict(zero), "rain": dict(zero), "electric": dict(zero),
                "thunder": {
                    "alert": 1, "value": -0.5, "pct": 80.0, "alert_threshold": 0,
                    "reason": "冷害", "terms": [{"value": 0.0}, {"value": -0.5}],
                },
            },
            "compound_today": [], "alert_d": 1,
        }
        g = evaluate_gxi(s, self.prof)
        acts = build_actions(s, self.prof, g, drv, 1, False)
        codes = [a["code"] for a in acts["actions"]]
        self.assertIn("GX-ACT-T02", codes)
        self.assertIn("GX-ACT-T07", codes)

    def test_l02_substitutes_to_l03_in_field(self):
        """PAR 偏低 → 补光（facility）露地过滤 → 替代为冠层管理 L03。"""
        s = copy.deepcopy(self.snap)
        g = evaluate_gxi(s, self.prof)
        for r in g["params"]:
            if r["id"] == "WHT-L1":
                r.update({
                    "status": "偏离", "side": "low", "value": 400.0, "lo": 600, "hi": 1400,
                    "h": 0.8, "d": 0.33, "unit": "μmol/m²/s", "name": "PAR（冠层顶部）",
                })
        drv = {"xiang": self.result["drivers"]["xiang"], "compound_today": [], "alert_d": 0}
        acts = build_actions(s, self.prof, g, drv, 1, False)
        codes = [a["code"] for a in acts["actions"]]
        self.assertNotIn("GX-ACT-L02", codes)
        self.assertIn("GX-ACT-L03", codes)
        self.assertIn("GX-ACT-L02", [x["code"] for x in acts["suppressed"]])

    def test_facility_scene_keeps_facility_actions(self):
        prof = copy.deepcopy(self.prof)
        prof["site"]["scene"] = "facility"
        data = cached(prof, dt.date(2026, 5, 17))
        if data is None:
            self.skipTest("缺少 2026-05-17 缓存")
        r = run_window(prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        d = r["decision"]
        codes = [a["code"] for a in d["actions"]]
        # 雨象 2 级（与场景无关）：设施 T06 被设施 T01 替代
        self.assertIn("GX-ACT-T01", codes)
        for code in ("GX-ACT-T06", "GX-ACT-T07", "GX-ACT-T08", "GX-ACT-C05"):
            self.assertNotIn(code, codes)
        sup = {x["code"]: x for x in d["suppressed_actions"]}
        self.assertEqual(sup["GX-ACT-T06"]["substitute"], "GX-ACT-T01")
        # 合成温偏高（d≥0.30）→ 现场景保留设施 T03（原 T08→T03 替代链）
        s2 = copy.deepcopy(r["snapshot"])
        s2.update({"t_air": 28.5})
        g2 = evaluate_gxi(s2, prof)
        zero = {"alert": 0, "value": 0.0, "pct": 0.0, "alert_threshold": 0, "reason": "", "terms": []}
        drv = {"xiang": {"wind": dict(zero), "rain": dict(zero), "thunder": dict(zero), "electric": dict(zero)},
               "compound_today": [], "alert_d": 0}
        acts = build_actions(s2, prof, g2, drv, 1, False)
        codes2 = [a["code"] for a in acts["actions"]]
        self.assertIn("GX-ACT-T03", codes2)
        self.assertNotIn("GX-ACT-T08", codes2)


class TestAudit(Base):
    """审计事件表与重放哈希（03 §5.4 / §5.6 的前两件）。"""

    def test_audit_hashes_and_chain(self):
        au = self.result["audit"]
        for k in ("profile_hash", "snapshot_hash", "decision_hash", "head_hash"):
            self.assertRegex(au[k], r"^[0-9a-f]{64}$", k)
        ev = au["events"]
        self.assertEqual(au["event_count"], len(ev))
        self.assertEqual(ev[0]["type"], "DECISION")
        self.assertIsNone(ev[0]["parent_id"])
        self.assertEqual([x["seq"] for x in ev], list(range(1, len(ev) + 1)))
        self.assertEqual(ev[0]["prev_hash"], GENESIS)
        for x in ev[1:]:
            self.assertEqual(x["type"], "ORDER_ISSUED")
            self.assertEqual(x["parent_id"], ev[0]["event_id"])
        for x in ev:
            self.assertEqual(x["refs"]["decision_hash"], au["decision_hash"])
            self.assertEqual(x["refs"]["snapshot_hash"], au["snapshot_hash"])
            self.assertEqual(x["refs"]["profile_hash"], au["profile_hash"])
            self.assertEqual(x["payload_hash"], payload_hash(x["payload"]))
            for key in ("t_utc", "t_mono_ns", "clock_source", "clock_quality", "hash"):
                self.assertIn(key, x)
        self.assertEqual(au["head_hash"], ev[-1]["hash"])
        self.assertEqual(au["clock"]["quality"], "UNVERIFIED")
        self.assertTrue(verify_chain(ev))

    def test_tamper_breaks_chain(self):
        data = cached(self.prof, dt.date(2026, 5, 17))
        if data is None:
            self.skipTest("缺少 2026-05-17 缓存")
        r = run_window(self.prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        au = r["audit"]
        ev = copy.deepcopy(au["events"])
        self.assertGreaterEqual(len(ev), 3)  # DECISION + Y-F + Y-W + Y-O
        # 改 payload 不重算 hash → 本条 hash 校验失败
        ev[0]["payload"]["alert"] = 0
        self.assertFalse(verify_chain(ev))
        # 篡改中间事件并重算本条 hash → 下一条 prev_hash 对不上
        ev2 = copy.deepcopy(au["events"])
        ev2[1]["payload"]["order_id"] = "QY-Y-E-410-20260517-001"
        ev2[1]["hash"] = event_hash(ev2[1])
        self.assertFalse(verify_chain(ev2))
        # 只改尾事件并重算 hash：链内自洽，但链头哈希（对外锚定值）变了 → 靠 head_hash 发现
        ev3 = copy.deepcopy(au["events"])
        ev3[-1]["payload"]["order_id"] = "QY-Y-E-410-20260517-999"
        ev3[-1]["hash"] = event_hash(ev3[-1])
        self.assertTrue(verify_chain(ev3))
        self.assertNotEqual(ev3[-1]["hash"], au["head_hash"])
        # 删中间事件 → seq 不连续
        ev4 = copy.deepcopy(au["events"])
        del ev4[1]
        self.assertFalse(verify_chain(ev4))
        # 删尾事件 → 前缀链仍自洽，靠 event_count / head_hash 锚定发现
        ev5 = copy.deepcopy(au["events"])[:-1]
        self.assertTrue(verify_chain(ev5))
        self.assertNotEqual(len(ev5), au["event_count"])

    def test_replay_same_hash(self):
        a = run_window(self.prof, self.today_data, TODAY, hour=13, window_days=7)
        b = run_window(self.prof, self.today_data, TODAY, hour=13, window_days=7)
        self.assertEqual(a["audit"]["decision_hash"], b["audit"]["decision_hash"])
        self.assertEqual(a["audit"]["snapshot_hash"], b["audit"]["snapshot_hash"])
        self.assertEqual(a["audit"]["head_hash"], b["audit"]["head_hash"])

    def test_hash_changes_with_input_or_profile(self):
        prof2 = copy.deepcopy(self.prof)
        prof2["gxi"]["rho"] = 0.30
        self.assertNotEqual(profile_hash(self.prof), profile_hash(prof2))
        snap2 = copy.deepcopy(self.snap)
        snap2["t_air"] = (snap2["t_air"] or 0.0) + 1.0
        self.assertNotEqual(snapshot_hash(self.snap), snapshot_hash(snap2))
        dec2 = copy.deepcopy(self.result["decision"])
        dec2["alert"] = 3
        self.assertNotEqual(decision_hash(self.result["decision"]), decision_hash(dec2))
        # 取数时刻不参与快照哈希：重新拉数不应改变重放哈希
        snap3 = copy.deepcopy(self.snap)
        snap3["fetched_at"] = "2099-01-01T00:00:00"
        self.assertEqual(snapshot_hash(self.snap), snapshot_hash(snap3))

    def test_injected_clock_fields(self):
        base = 1_700_000_000_000_000_000

        def clock(seq):
            return {
                "t_utc": f"2026-12-16T13:00:00.{seq:03d}Z",
                "t_mono_ns": base + seq * 12_000_000,
                "clock_source": "ptp0",
                "clock_quality": "OK",
            }

        au = record_audit(self.result, self.prof, clock=clock)
        ev = au["events"]
        self.assertEqual(
            [x["t_mono_ns"] for x in ev],
            [base + i * 12_000_000 for i in range(1, len(ev) + 1)],
        )
        self.assertTrue(all(x["clock_source"] == "ptp0" and x["clock_quality"] == "OK" for x in ev))
        self.assertEqual(au["clock"], {"source": "ptp0", "quality": "OK"})
        self.assertTrue(verify_chain(ev))


class TestSoilProxy(Base):
    """土壤水分数据源：已换源为水平衡模型（03 §10）；ERA5 代理路径与越界降级逻辑保留可用。"""

    @staticmethod
    def _zero_drivers():
        zero = {"alert": 0, "value": 0.0, "pct": 0.0, "alert_threshold": 0, "reason": "", "terms": []}
        return {
            "xiang": {"wind": dict(zero), "rain": dict(zero), "thunder": dict(zero), "electric": dict(zero)},
            "compound_today": [], "alert_d": 0,
        }

    def test_snapshot_and_profile_now_soil_balance(self):
        """换源后：快照来源 = soil_balance、非代理、无 SOIL_MOISTURE_PROXY 标记；WHT-T2 数据源同步。"""
        s = self.snap
        self.assertEqual(s["soil_moisture_source"], "soil_balance")
        self.assertFalse(s["soil_moisture_proxy"])
        self.assertNotIn("SOIL_MOISTURE_PROXY", s["data_flags"])
        wb = s.get("soil_balance")
        self.assertIsInstance(wb, dict)
        self.assertEqual(wb["status"], "ok")
        self.assertEqual(wb["method"], "fao56_single_layer")
        self.assertGreater(wb["days_simulated"], 30)
        self.assertAlmostEqual(s["soil_moisture_pct"], wb["pct_fc"], places=9)
        self.assertAlmostEqual(s["soil_moisture_vol"], wb["vol"], places=12)
        t2 = next(p for p in self.prof["params"] if p["id"] == "WHT-T2")
        self.assertFalse(t2["proxy"])
        self.assertEqual(t2["data_source"], "soil_balance")
        # 全局水平衡参数（base.json 注入）含 provenance
        self.assertIn("soil_balance", self.prof)
        self.assertIn("_provenance", self.prof["soil_balance"])

    def test_gxi_param_row_source(self):
        rows = {r["id"]: r for r in self.result["gxi"]["params"]}
        self.assertFalse(rows["WHT-T2"]["proxy"])
        self.assertEqual(rows["WHT-T2"]["data_source"], "soil_balance")
        self.assertNotIn("WHT-T2", self.result["gxi"]["proxy_params"])
        for pid, r in rows.items():
            self.assertFalse(r["proxy"], pid)

    def test_soil_balance_three_assessment_days(self):
        """三评估日水平衡含水率落在适宜区间 ±偏离、不越界；06-03 由四象（37.4℃/电象）支撑 Alert 3。"""
        prof = self.prof
        expect = {"2026-05-17": (83.0, 85.0), "2026-06-03": (73.0, 75.0), "2026-12-16": (81.0, 83.0)}
        for ds, (lo, hi) in expect.items():
            with self.subTest(date=ds):
                data = cached(prof, dt.date.fromisoformat(ds))
                if data is None:
                    self.skipTest(f"缺少 {ds} 缓存")
                r = run_window(prof, data, dt.date.fromisoformat(ds), hour=13, window_days=7)
                pct = r["snapshot"]["soil_moisture_pct"]
                self.assertGreaterEqual(pct, lo, f"{ds} pct={pct}")
                self.assertLessEqual(pct, hi, f"{ds} pct={pct}")
                t2 = next(x for x in r["gxi"]["params"] if x["id"] == "WHT-T2")
                self.assertIn(t2["status"], ("正常", "偏离"))
                self.assertLessEqual(t2["d"], 1.0)
                self.assertNotIn("WHT-T2", r["gxi"]["override_params"])

    def test_06_03_alert_still_3_from_drivers(self):
        """06-03：土壤水分正常（不再靠代理越界），Alert 3 由电象/高温支撑；确认方式仍为必须人工确认。"""
        data = cached(self.prof, dt.date(2026, 6, 3))
        if data is None:
            self.skipTest("缺少 2026-06-03 缓存")
        r = run_window(self.prof, data, dt.date(2026, 6, 3), hour=13, window_days=7)
        d = r["decision"]
        self.assertEqual(d["alert"], 3)
        self.assertEqual(r["drivers"]["alert_d"], 3)  # 四象支撑
        self.assertEqual(d["confirm"], "必须人工确认")
        self.assertFalse(d.get("proxy_limited"))
        self.assertEqual(d.get("data_caveats"), [])

    def test_demand_declaration_schema(self):
        """需求声明 demand_schema（2026-12-17）：投入品动作带结构化字段（光相 D.4.5 → 药疗 Φ₂）。

        2026-12-21（A1）：06-03 走宋术 CONTAIN 闸门会抑制 C05，这里用 build_actions(默认 RESCUE) 验证 schema 本体。
        """
        data = cached(self.prof, dt.date(2026, 6, 3))
        if data is None:
            self.skipTest("缺少 2026-06-03 缓存")
        r = run_window(self.prof, data, dt.date(2026, 6, 3), hour=13, window_days=7)
        acts = build_actions(r["snapshot"], self.prof, r["gxi"], r["drivers"], 3, False)
        c05 = next(a for a in acts["actions"] if a["code"] == "GX-ACT-C05")
        ds = c05.get("demand_schema")
        self.assertIsInstance(ds, dict)
        for k in ("demand_id", "target_param", "param_name", "observed_value", "target_value", "unit",
                  "side", "constraint", "requested_by", "deadline", "status", "route"):
            self.assertIn(k, ds, k)
        self.assertEqual(ds["demand_id"], "DM-410-20260603-GX-ACT-C05")
        self.assertEqual(ds["status"], "OPEN")
        self.assertEqual(ds["requested_by"], "GXD-zhengzhou-20260603-001")
        self.assertIn("constraint", ds)
        self.assertIn("药疗", ds["route"])
        # 非投入品动作不带 demand_schema
        for a in acts["actions"]:
            if a["kind"] != "input_declaration":
                self.assertNotIn("demand_schema", a, a["code"])

    def test_solar_term_orders(self):
        """节气单 Y-S（气阳 §H.2）：节气交接日附加在最前；非交接日不出现。"""
        from engine.decide import is_solar_term_day, solar_term_for
        self.assertEqual(solar_term_for("2026-12-17"), "大雪")
        self.assertEqual(solar_term_for("2026-12-22"), "冬至")
        self.assertTrue(is_solar_term_day("2026-12-22"))
        self.assertFalse(is_solar_term_day("2026-12-17"))
        snap = copy.deepcopy(self.snap)
        snap.update({"date": "2026-12-22"})
        orders = build_orders(snap, self.prof, 0, [], False, snap["assess_time"], is_solar_term=True)
        self.assertEqual(orders[0]["type"], "Y-S")
        self.assertEqual(orders[0]["solar_term"], "冬至")
        self.assertTrue(orders[0]["is_solar_term"])
        self.assertEqual(orders[1]["type"], "Y-F")

    def test_warning_value_override(self):
        """越警戒（G 节警戒值列，2026-12-17）：参数带 warn_lo/warn_hi 且观测越警戒 → status=越警戒、alert_override=3。"""
        s = copy.deepcopy(self.snap)
        s["soil_moisture_pct"] = 20.0
        prof = copy.deepcopy(self.prof)
        for p in prof["params"]:
            if p["id"] == "WHT-T2":
                p["warn_lo"] = 30.0
        g = evaluate_gxi(s, prof)
        t2 = next(x for x in g["params"] if x["id"] == "WHT-T2")
        self.assertEqual(t2["status"], "越警戒")
        self.assertEqual(g["alert_override"], 3)
        self.assertGreaterEqual(g["alert_gxi"], 3)

    def test_review_order_after_downgrade(self):
        """复盘单 Y-R：前一日 Alert≥1 且今日降为 0（滞回第 2 次）→ 追加 Y-R，parent 指向 Y-W。"""
        g = copy.deepcopy(self.result["gxi"])
        g.update({"alert_gxi": 0, "alert_override": 0, "alert_gxi_band": 0, "alert_ddev": 0})
        drv = copy.deepcopy(self.result["drivers"])
        drv.update({"alert_d": 0, "alert_base": 0, "compound_bonus": 0})
        for k in ("wind", "rain", "thunder", "electric"):
            drv["xiang"][k].update({"alert": 0, "alert_quantile": 0, "alert_threshold": 0})
        dec, st = decide(self.snap, self.prof, g, drv, {"alert": 2, "pending_downgrade": 1, "compound_ids": []})
        self.assertEqual(dec["alert"], 0)
        types = [o["type"] for o in dec["orders"]]
        self.assertIn("Y-R", types)
        yr = next(o for o in dec["orders"] if o["type"] == "Y-R")
        self.assertEqual(yr["parent_id"], f"QY-Y-W-{self.snap['region_code']}-{self.snap['date'].replace('-', '')}-001")
        self.assertEqual(yr["prev_alert"], 2)
        self.assertIsNone(yr["response_h"])

    def test_action_gate_blocks_mild_deviation(self):
        """偏离动作门限（2026-12-17 约定）：0<d<d_min=0.30 只进 PARAM-DEV 提示，不生成农事动作；d≥门限才动作。"""
        # 今天（12-16）WHT-T2 82.0% 仅偏离 d=0.13 → 无动作、有 PARAM-DEV 提示
        d1 = self.result["decision"]
        self.assertEqual(d1["actions"], [])
        self.assertTrue(any(x["code"] == "PARAM-DEV" and "土壤含水量" in x["name"] for x in d1["routine"]))
        # 合成：T2 偏离到 85%（hi 80，crit 95 → d=5/15=0.33 ≥ 0.30）→ 生成动作
        s = copy.deepcopy(self.snap)
        s["soil_moisture_pct"] = 85.0
        g = evaluate_gxi(s, self.prof)
        t2 = next(x for x in g["params"] if x["id"] == "WHT-T2")
        self.assertGreaterEqual(t2["d"], 0.30)
        self.assertEqual(t2["status"], "偏离")
        zero = {"alert": 0, "value": 0.0, "pct": 0.0, "alert_threshold": 0, "reason": "", "terms": []}
        drv = {"xiang": {"wind": dict(zero), "rain": dict(zero), "thunder": dict(zero), "electric": dict(zero)},
               "compound_today": [], "alert_d": 0}
        acts = build_actions(s, self.prof, g, drv, 1, False)
        codes = [a["code"] for a in acts["actions"]]
        self.assertIn("GX-ACT-T06", codes)
        self.assertIn("GX-ACT-C03", codes)
        # 门限来自作物包 gxi.action_gate.d_min
        self.assertEqual(self.prof["gxi"]["action_gate"]["d_min"], 0.3)

    def test_era5_proxy_path_still_supported(self):
        """旧数据源路径保留：site.soil_moisture 改回 era5_0_7cm + WHT-T2 proxy=true 时，越界封顶/确认升级仍生效。"""
        prof = copy.deepcopy(self.prof)
        prof["site"]["soil_moisture"] = {"source": "era5_0_7cm", "proxy": True}
        for p in prof["params"]:
            if p["id"] == "WHT-T2":
                p["proxy"] = True
                p["data_source"] = "era5_0_7cm"
        s = copy.deepcopy(self.snap)
        s["soil_moisture_source"] = "era5_0_7cm"
        s["soil_moisture_proxy"] = True
        s["data_flags"] = ["SOIL_MOISTURE_PROXY"]
        s["soil_moisture_pct"] = 2.4
        s["soil_moisture_vol"] = 0.01
        g = evaluate_gxi(s, prof)
        t2 = next(x for x in g["params"] if x["id"] == "WHT-T2")
        self.assertTrue(t2["proxy"])
        self.assertTrue(t2["proxy_capped"])
        self.assertEqual(t2["d"], 1.0)
        self.assertGreater(t2["d_raw"], 2.0)
        self.assertNotIn("WHT-T2", g["override_params"])
        dec, _ = decide(s, prof, g, self._zero_drivers(), None)
        self.assertLessEqual(dec["alert"], 2)
        self.assertTrue(dec["proxy_limited"])
        self.assertTrue(dec["confirm_upgraded"])
        self.assertEqual(dec["confirm"], "人工确认（可预授权）")
        self.assertIn("DATA-CHECK-SOIL", [x["code"] for x in dec["routine"]])


class TestDeterminism(unittest.TestCase):
    def test_same_input_same_output(self):
        prof = load_profile(PROFILE_PATH)
        data = cached(prof, TODAY)
        if data is None:
            self.skipTest("缺少缓存")
        a = run_window(prof, data, TODAY, hour=13, window_days=7)
        b = run_window(prof, data, TODAY, hour=13, window_days=7)
        for r in (a, b):
            r["meta"]["generated_at"] = ""
        self.assertEqual(a, b)


class TestGoldenCrossRuntime(unittest.TestCase):
    """与 Rust 运行时共用的 golden 基准：四个哈希逐位一致（见 rust/tests/golden.rs）。"""

    GOLDEN = {
        "2026-12-16": {
            "alert": 0,
            "profile_hash": "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470",
            "snapshot_hash": "b0088ce64801036c5accd7cc83df7d2f553eac415e4f939d30ba08883d097461",
            "decision_hash": "9150f01e92ad14fa9468b1bcd7ae3aaac9f93dd960bed045fcd04a96f3a636a1",
            "head_hash": "ace89518f3b0c9a78d181806137ff22c9802f5a45d96a6e6398c3b4500ca2401",
        },
        "2026-05-17": {
            "alert": 2,
            "profile_hash": "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470",
            "snapshot_hash": "9419b361e2443fab4bd37df3d102b3247438622e320f3ccda205e6241b8612e5",
            "decision_hash": "f7647fb8274de167b5ab1224cd9f1417582c2cd59e1a08d49129e776e1ae772b",
            "head_hash": "368e87c4607211dfa1a02664bdf5ab6296ce034bb4ec1f4475f84dbaa4079c2a",
        },
        "2026-06-03": {
            "alert": 3,
            "profile_hash": "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470",
            "snapshot_hash": "3bcc8c5a334e70b8289d46ccb0f0b172375086461cdc21ab3735ac4f3cc5ef81",
            "decision_hash": "a08093e49aa3fddac67cb52530fbd479ea05d3535b9b8fc7a5d16430e502f31c",
            "head_hash": "5e3ba80f17a6c0e6d5e063dd49e10a59a2495ca21c0a0a055c4dee5062ec28a3",
        },
    }

    @staticmethod
    def _bundle_data(ds: str):
        """离线兜底：与 Rust golden 共用 rust/data/bundle_<date>.json（缓存被上游回填漂移时用）。"""
        p = BASE / "rust" / "data" / f"bundle_{ds}.json"
        if not p.exists():
            return None
        b = json.loads(p.read_text(encoding="utf-8"))
        return {"daily": b["daily"], "hourly": b["hourly"], "clim_raw": b["clim_raw"], "fetched_at": b.get("fetched_at", ""), "sources": []}

    def test_golden_hashes(self):
        prof = load_profile(PROFILE_PATH)
        for ds, expected in self.GOLDEN.items():
            with self.subTest(date=ds):
                data = cached(prof, dt.date.fromisoformat(ds))
                if data is None:
                    self.skipTest(f"缺少 {ds} 缓存")
                r = run_window(prof, data, dt.date.fromisoformat(ds), hour=13, window_days=7)
                if r["audit"]["snapshot_hash"] != expected["snapshot_hash"]:
                    # 上游（Open-Meteo）对 5 天内日值会回填，缓存重拉后与冻结的 golden 基准不一致 → 用离线 bundle 复算
                    alt = self._bundle_data(ds)
                    if alt is None:
                        self.fail(f"{ds}: 缓存与 golden 基准不一致且无离线 bundle 可对照")
                    r = run_window(prof, alt, dt.date.fromisoformat(ds), hour=13, window_days=7)
                self.assertEqual(r["decision"]["alert"], expected["alert"])
                for k in ("profile_hash", "snapshot_hash", "decision_hash", "head_hash"):
                    self.assertEqual(r["audit"][k], expected[k], f"{ds} {k}")
                self.assertTrue(verify_chain(r["audit"]["events"]))


class TestOfflineCacheDiscovery(unittest.TestCase):
    """离线缓存按“实际覆盖区间”发现，不依赖 date.today()（2026-12-18 修复）。

    回归背景：旧实现用「今天往前 6 天」拼归档缓存文件名，缓存跨日即失配
    （如 12-18 找 ..._2026-12-12.json，而缓存只到 12-11），整组测试被 skip。
    """

    def _write(self, raw: Path, name: str, payload: dict) -> None:
        (raw / name).write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")

    def _profile(self, td: str) -> dict:
        # 最小作物包：只需 site.id / sowing_md / _path（fetch 用 _path 定位 data/raw）
        base = Path(td) / "p"
        base.mkdir(parents=True, exist_ok=True)
        (base / "data" / "raw").mkdir(parents=True, exist_ok=True)
        prof = load_profile(PROFILE_PATH)
        prof = copy.deepcopy(prof)
        prof["_path"] = str(base / "profiles" / "x.json")
        (base / "profiles").mkdir(parents=True, exist_ok=True)
        return prof

    def _write_clim(self, raw: Path, mmdd: str) -> None:
        """10 年气候窗口缓存（离线评估的第 3 段输入）。"""
        for y in range(2016, 2026):
            self._write(raw, f"zhengzhou_clim_{y}_{mmdd}.json", {
                "year": y,
                "daily": {"time": [], "temperature_2m_max": []},
                "hourly": {"time": []},
                "fetched_at": "2026-12-17T00:00:00",
            })

    @staticmethod
    def _days(start: str, end: str) -> list[str]:
        s, e = dt.date.fromisoformat(start), dt.date.fromisoformat(end)
        return [(s + dt.timedelta(days=i)).isoformat() for i in range((e - s).days + 1)]

    @staticmethod
    def _hours(start: str, end: str) -> list[str]:
        s, e = dt.datetime.fromisoformat(start), dt.datetime.fromisoformat(end)
        n = int((e - s).total_seconds() // 3600) + 1
        return [(s + dt.timedelta(hours=i)).strftime("%Y-%m-%dT%H:%M") for i in range(n)]

    def test_offline_daily_discovers_stale_archive_and_newest_forecast(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            prof = self._profile(td)
            raw = Path(td) / "p" / "data" / "raw"
            d_arch = self._days("2026-10-12", "2026-12-11")
            d_fc = self._days("2026-10-12", "2026-12-12")  # 覆盖到 12-12（旧代码在 12-18 会找 ..._12-12.json 失败）
            h_fc = self._hours("2026-12-06T00:00", "2026-12-12T23:00")
            self._write(raw, "zhengzhou_daily_2026-10-12_2026-12-11.json", {
                "daily": {"time": d_arch, "temperature_2m_max": [10.0] * len(d_arch)},
                "fetched_at": "2026-12-17T00:00:00",
            })
            self._write(raw, "zhengzhou_forecast_daily_p5.json", {
                "daily": {"time": d_fc, "temperature_2m_max": [10.0] * (len(d_fc) - 1) + [20.0]},
                "hourly": {"time": h_fc, "temperature_2m": [1.0] * len(h_fc)},
                "fetched_at": "2026-12-17T00:00:00",
            })
            self._write_clim(raw, "1212")
            d = ensure_data(prof, dt.date(2026, 12, 12), window_days=7, offline=True)
            self.assertEqual(d["daily"]["time"][-1], "2026-12-12")
            # 预报缓存覆盖 12-12（20.0），归档只到 12-11（10.0）
            self.assertEqual(d["daily"]["temperature_2m_max"][-1], 20.0)
            self.assertEqual(d["daily"]["temperature_2m_max"][0], 10.0)

    def test_offline_hourly_falls_back_to_covering_forecast(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            prof = self._profile(td)
            raw = Path(td) / "p" / "data" / "raw"
            d_all = self._days("2026-10-12", "2026-12-12")
            h_all = self._hours("2026-12-06T00:00", "2026-12-12T23:00")
            self._write(raw, "zhengzhou_forecast_daily7.json", {
                "daily": {"time": d_all, "temperature_2m_max": [1.0] * len(d_all)},
                "hourly": {"time": h_all, "temperature_2m": [2.0] * len(h_all)},
                "fetched_at": "2026-12-17T00:00:00",
            })
            self._write_clim(raw, "1212")
            d = ensure_data(prof, dt.date(2026, 12, 12), window_days=7, offline=True)
            self.assertEqual(len(d["hourly"]["time"]), len(h_all))
            self.assertEqual(d["hourly"]["temperature_2m"][0], 2.0)
            # 无覆盖缓存 → FetchError（不静默降级）
            from engine.fetch import FetchError
            with self.assertRaises(FetchError):
                ensure_data(prof, dt.date(2026, 12, 20), window_days=7, offline=True)


class TestHangzhouSite(unittest.TestCase):
    """杭州实测包（2026-12-18）：冬小麦当季 + 单季晚稻对照；共用 data/raw 时水平衡从播种日起算。"""

    def test_profiles_load_and_inherit(self):
        w = load_profile(BASE / "profiles" / "wheat_hangzhou.json")
        r = load_profile(BASE / "profiles" / "rice_hangzhou.json")
        wz = load_profile(BASE / "profiles" / "wheat_zhengzhou.json")
        rw = load_profile(BASE / "profiles" / "rice_wuhan.json")
        self.assertEqual(w["pack_id"], "GXC.WHT.HZ.v0.1")
        self.assertEqual(w["site"]["id"], "hangzhou")
        self.assertEqual(w["site"]["name"], "杭州")
        self.assertEqual(w["site"]["region_code"], "330")
        self.assertEqual(w["sowing_md"], "11-05")
        self.assertEqual(w["params"], wz["params"])   # 物种层参数不动
        self.assertEqual(w["stages"], wz["stages"])
        self.assertEqual(r["pack_id"], "GXC.RIC.HZ.v0.1")
        self.assertEqual(r["params"], rw["params"])
        self.assertEqual(r["sowing_md"], "05-15")

    def test_soil_balance_starts_at_sowing_date(self):
        """水平衡模拟从播种日起算：签到前（< sowing）的日值行不得计入（2026-12-18 修复）。"""
        prof = load_profile(BASE / "profiles" / "wheat_hangzhou.json")
        D = dt.date(2026, 12, 18)
        data = cached(prof, D)
        if data is None:
            self.skipTest("缺少杭州 2026-12-18 缓存")
        full = run_window(prof, data, D, hour=13, window_days=7)
        # 去掉播种日前的日值行（模拟另一作物包先拉了 05-15 起的归档）
        d2 = copy.deepcopy(data)
        dd = d2["daily"]
        keep = [i for i, t in enumerate(dd["time"]) if t >= "2026-11-05"]
        d2["daily"] = {k: [v[i] for i in keep] for k, v in dd.items()}
        trunc = run_window(prof, d2, D, hour=13, window_days=7)
        sb_full = full["snapshot"]["soil_balance"]
        sb_trunc = trunc["snapshot"]["soil_balance"]
        self.assertEqual(sb_full["first_day"], "2026-11-05")
        self.assertEqual(sb_full["first_day"], sb_trunc["first_day"])
        self.assertEqual(sb_full["days_simulated"], sb_trunc["days_simulated"])
        self.assertEqual(full["audit"]["snapshot_hash"], trunc["audit"]["snapshot_hash"])
        self.assertEqual(full["snapshot"]["soil_moisture_pct"], trunc["snapshot"]["soil_moisture_pct"])

    def test_hangzhou_wheat_live_result(self):
        """杭州冬小麦实时结果（out/hangzhou_live/result.json，--realtime）：Alert 3、P0、Y-E、带 realtime 溯源块。"""
        p = BASE / "out" / "hangzhou_live" / "result.json"
        if not p.exists():
            self.skipTest("缺少 out/hangzhou_live/result.json")
        r = json.loads(p.read_text(encoding="utf-8"))
        self.assertEqual(r["snapshot"]["site_name"], "杭州")
        self.assertEqual(r["decision"]["alert"], 3)
        self.assertEqual(r["decision"]["priority"], "P0")
        codes = [a["code"] for a in r["decision"]["actions"]]
        for c in ("GX-ACT-T06", "GX-ACT-C03", "GX-ACT-L03"):
            self.assertIn(c, codes)
        self.assertIn("Y-E", [o["type"] for o in r["decision"]["orders"]])
        # 实时观测溯源块：评估日/时刻随观测时刻（current.time），快照带 realtime 块
        rt = r["snapshot"].get("realtime")
        self.assertIsInstance(rt, dict)
        self.assertEqual(rt["obs_time"][:10], r["snapshot"]["date"])
        self.assertEqual(int(rt["obs_time"][11:13]), r["hour"])
        self.assertTrue(r["meta"].get("realtime", {}).get("obs_time"))
        # 同一 current 缓存 + 同一天缓存 → 离线复算逐位一致（Python 离线 / Rust 运行时共用 bundle）
        prof = load_profile(BASE / "profiles" / "wheat_hangzhou.json")
        data = cached(prof, dt.date.today())
        if data is not None:
            data = dict(data)
            cur = data.get("current")
            if cur is not None:
                from engine.realtime import obs_slot
                ds, hh = obs_slot(cur)
                rr = run_window(prof, data, dt.date.fromisoformat(ds), hour=hh, window_days=7, realtime=True)
                for k in ("profile_hash", "snapshot_hash", "decision_hash", "head_hash"):
                    self.assertEqual(rr["audit"][k], r["audit"][k], k)


class TestRealtimeObs(unittest.TestCase):
    """实时观测接入（2026-12-18）：Open-Meteo current → 评估时刻小时槽；只改小时值，不改历史口径。"""

    CUR = {
        "time": "2026-12-18T10:30", "interval": 900,
        "temperature_2m": 5.1, "relative_humidity_2m": 95, "precipitation": 0.88,
        "wind_speed_10m": 2.56, "shortwave_radiation": 52.0, "diffuse_radiation": 48.0,
        "soil_moisture_0_to_7cm": 0.441, "uv_index": 0.15,
    }

    def test_slot_precip_stale(self):
        from engine.realtime import obs_slot, precip_hourly_mm, obs_age_s, is_stale
        self.assertEqual(obs_slot(self.CUR), ("2026-12-18", 10))
        self.assertAlmostEqual(precip_hourly_mm(self.CUR), 3.52, places=9)  # 0.88mm/15min → 3.52 mm/h
        now = dt.datetime(2026, 12, 18, 10, 45)
        self.assertEqual(obs_age_s(self.CUR, now), 900)
        self.assertFalse(is_stale(self.CUR, now))
        self.assertTrue(is_stale(self.CUR, dt.datetime(2026, 12, 18, 13, 0)))

    def test_overlay_replaces_only_slot(self):
        from engine.realtime import overlay_current
        h = {"time": ["2026-12-18T09:00", "2026-12-18T10:00", "2026-12-18T11:00"],
             "temperature_2m": [4.5, 4.9, 5.3], "precipitation": [2.5, 2.5, 3.5]}
        o = overlay_current(h, self.CUR)
        self.assertEqual(o["temperature_2m"], [4.5, 5.1, 5.3])
        self.assertAlmostEqual(o["precipitation"][1], 3.52, places=9)
        self.assertEqual(o["temperature_2m"][0], 4.5)
        self.assertEqual(h["temperature_2m"][1], 4.9)  # 入参不变
        # 缺槽 → 按时间序插入一行
        h2 = {"time": ["2026-12-18T09:00"], "temperature_2m": [4.5]}
        o2 = overlay_current(h2, self.CUR)
        self.assertEqual(o2["time"], ["2026-12-18T09:00", "2026-12-18T10:00"])
        self.assertEqual(o2["temperature_2m"][1], 5.1)

    def test_realtime_changes_snapshot_not_history(self):
        """带 current 的窗口：评估日快照带 realtime 块、小时值取观测；窗口历史日不带；关闭 realtime 与旧口径一致。"""
        import copy
        prof = load_profile(PROFILE_PATH)
        data = cached(prof, TODAY)
        if data is None:
            self.skipTest("缺少 2026-12-16 缓存")
        base = run_window(prof, copy.deepcopy(data), TODAY, hour=13, window_days=7, realtime=False)
        # 构造 current：观测时刻 = 2026-12-16T13:20（城市本地时区），覆盖 13:00 槽
        d2 = copy.deepcopy(data)
        d2["current"] = {"time": "2026-12-16T13:20", "interval": 900, "temperature_2m": 9.9,
                         "relative_humidity_2m": 55, "precipitation": 0.0, "wind_speed_10m": 6.0,
                         "shortwave_radiation": 300.0, "diffuse_radiation": 100.0,
                         "soil_moisture_0_to_7cm": 0.34, "uv_index": 1.0}
        rt = run_window(prof, d2, TODAY, hour=13, window_days=7, realtime=True)
        self.assertNotIn("realtime", base["snapshot"])
        self.assertNotIn("realtime", rt["window"][0])  # window 只存摘要，不含 snapshot
        self.assertEqual(rt["snapshot"]["realtime"]["obs_time"], "2026-12-16T13:20")
        self.assertEqual(rt["snapshot"]["realtime"]["hour"], 13)
        self.assertAlmostEqual(rt["snapshot"]["t_air"], 9.9, places=9)
        self.assertAlmostEqual(rt["snapshot"]["wind_ms"], 6.0, places=9)
        self.assertAlmostEqual(rt["snapshot"]["shortwave_wm2"], 300.0, places=9)
        self.assertAlmostEqual(rt["snapshot"]["par_umol"], 300.0 * 4.57 * 0.45, places=6)  # 由覆盖后的短波重算
        # 日值 / 水平衡不受 current 覆盖
        self.assertEqual(rt["snapshot"]["t_max"], base["snapshot"]["t_max"])
        self.assertEqual(rt["snapshot"]["soil_moisture_pct"], base["snapshot"]["soil_moisture_pct"])
        # 快照哈希变、决策哈希可同可异（观测确实变了）；链仍可校验
        self.assertNotEqual(rt["audit"]["snapshot_hash"], base["audit"]["snapshot_hash"])
        self.assertTrue(verify_chain(rt["audit"]["events"]))
        # 同一 current 再跑一次 → 逐位一致（确定性）
        rt2 = run_window(prof, copy.deepcopy(d2), TODAY, hour=13, window_days=7, realtime=True)
        self.assertEqual(rt["audit"]["head_hash"], rt2["audit"]["head_hash"])

    def test_golden_unchanged_without_realtime(self):
        """未启用实时（data 无 current）时，golden 四哈希不变（回归保障）。"""
        prof = load_profile(PROFILE_PATH)
        data = TestGoldenCrossRuntime._bundle_data("2026-12-16")
        if data is None:
            self.skipTest("缺少 rust/data/bundle_2026-12-16.json")
        self.assertNotIn("current", data)
        r = run_window(prof, data, TODAY, hour=13, window_days=7)
        exp = TestGoldenCrossRuntime.GOLDEN["2026-12-16"]
        for k in ("profile_hash", "snapshot_hash", "decision_hash", "head_hash"):
            self.assertEqual(r["audit"][k], exp[k], k)


class TestProfileInheritance(unittest.TestCase):
    """作物包继承：全局 base ≺ 物种 ≺ 地块；小麦 golden 不漂移，水稻包可用。"""

    def test_wheat_hash_unchanged(self):
        prof = load_profile(PROFILE_PATH)
        self.assertEqual(
            profile_hash(prof),
            "736d3e6c8dd0bafdd12fdb09d1c65d5f11a83cc9950075b16faa286c0ac22470",
        )
        self.assertNotIn("_extends", prof)  # 继承元数据不进入有效包

    def test_deep_merge_precedence(self):
        from engine.profiles import _deep_merge
        # 地块 ≻ 物种 ≻ 全局；dict 递归、list 整体替换
        g = {"gxi": {"rho": 0.25, "h_c": 0.5}, "stages": [{"code": "A"}], "site": {"lat": 1}}
        s = {"gxi": {"rho": 0.30}, "stages": [{"code": "B"}]}
        plot = {"site": {"lat": 2}, "stages": [{"code": "C"}]}
        m = _deep_merge(_deep_merge(g, s), plot)
        self.assertEqual(m["gxi"], {"rho": 0.30, "h_c": 0.5})  # 递归合并保留 h_c
        self.assertEqual(m["stages"], [{"code": "C"}])          # list 整体替换
        self.assertEqual(m["site"]["lat"], 2)                   # 地块覆盖
        # 继承元数据被剔除
        m2 = _deep_merge({"a": 1}, {"a": 2, "_extends": "x", "_path": "y"})
        self.assertEqual(m2, {"a": 2})

    def test_rice_profile(self):
        prof = load_profile(BASE / "profiles" / "rice_wuhan.json")
        self.assertEqual(prof["crop"], "rice")
        self.assertEqual(prof["pack_id"], "GXC.RIC.WH.v0.1")
        self.assertEqual(len(prof["params"]), 11)
        self.assertGreaterEqual(len(prof["action_library"]), 18)  # 继承通用动作库
        self.assertAlmostEqual(sum(p["weight"] for p in prof["params"]), 1.80, places=9)
        cw = channel_weights(prof)
        for k, v in {"L": 0.306, "C": 0.250, "M": 0.139, "T": 0.306}.items():
            self.assertAlmostEqual(cw[k], v, places=3)
        self.assertEqual(
            profile_hash(prof),
            "0466f411438b2ad033d9cce19428d3a67e33837ba19d3a1f3fc3fef9a0c27c26",
        )

    def test_rice_pipeline_runs(self):
        """水稻包能走完整四步链路（复用 rust 离线 bundle 验证结构兼容，不校验农艺数值）。"""
        import json
        prof = load_profile(BASE / "profiles" / "rice_wuhan.json")
        bundle = BASE / "rust" / "data" / "bundle_2026-06-03.json"
        if not bundle.exists():
            self.skipTest("缺少 rust/data/bundle_2026-06-03.json")
        data = json.loads(bundle.read_text(encoding="utf-8"))
        r = run_window(prof, data, dt.date(2026, 6, 3), hour=13, window_days=7)
        self.assertIn(r["decision"]["alert"], (0, 1, 2, 3))
        self.assertTrue(verify_chain(r["audit"]["events"]))
        self.assertEqual(r["snapshot"]["stage_code"], "TP")  # 分蘖期（GDD base 10）

    def test_cycle_detected(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            a = Path(td) / "a.json"
            b = Path(td) / "b.json"
            a.write_text('{"_extends": "b.json", "x": 1}', encoding="utf-8")
            b.write_text('{"_extends": "a.json", "y": 2}', encoding="utf-8")
            from engine.profiles import ProfileError
            with self.assertRaises(ProfileError):
                load_profile(a)


if __name__ == "__main__":
    unittest.main(verbosity=2)


class TestSpecializeModules(unittest.TestCase):
    """特化模块（2026-12-18）：华术五相 + 药疗六象，派生视图不进哈希、高内聚低耦合。"""

    @classmethod
    def setUpClass(cls):
        import json as _json
        from engine.pipeline import run_window as _rw
        b = _json.loads((BASE / "rust" / "data" / "bundle_2026-06-03.json").read_text(encoding="utf-8"))
        data = {"daily": b["daily"], "hourly": b["hourly"], "clim_raw": b["clim_raw"], "fetched_at": b.get("fetched_at", ""), "sources": []}
        cls.prof = load_profile(BASE / "profiles" / "wheat_zhengzhou.json")
        cls.r = _rw(cls.prof, data, dt.date(2026, 6, 3), hour=13, window_days=7)

    def test_specialize_present_and_hashes_unchanged(self):
        sp = self.r.get("specialize")
        self.assertIsNotNone(sp)
        self.assertEqual(sp["modules"], ["huashu", "yaoliao", "songshu", "yangzhai"])
        # 06-03 golden 四哈希保持原值（specialize 不进哈希）
        self.assertEqual(self.r["audit"]["snapshot_hash"], TestGoldenCrossRuntime.GOLDEN["2026-06-03"]["snapshot_hash"])
        self.assertEqual(self.r["audit"]["decision_hash"], TestGoldenCrossRuntime.GOLDEN["2026-06-03"]["decision_hash"])
        self.assertEqual(self.r["audit"]["head_hash"], TestGoldenCrossRuntime.GOLDEN["2026-06-03"]["head_hash"])
        self.assertTrue(verify_chain(self.r["audit"]["events"]))

    def test_huashu_five_phases_and_rhythm(self):
        hs = self.r["specialize"]["huashu"]
        self.assertEqual(set(hs["stage_alpha"].keys()), {"hu", "lu", "xiong", "yuan", "he"})
        self.assertAlmostEqual(sum(hs["stage_alpha"].values()), 1.0, places=3)
        self.assertTrue(hs["dominant_phase_cn"].startswith(("虎相", "鹿相", "熊相", "猿相", "鹤相")))
        self.assertEqual(len(hs["actions"]), len(self.r["decision"]["actions"]))
        for a in hs["actions"]:
            self.assertIn("rhythm", a)
            self.assertIn("path", a)
            self.assertIn("follow_phase_cn", a)
            self.assertAlmostEqual(sum(a["alpha"].values()), 1.0, places=3)

    def test_yaoliao_six_states_and_modules(self):
        yl = self.r["specialize"]["yaoliao"]
        self.assertEqual(set(yl["six"].keys()), {"cold", "heat", "def", "exc", "surf", "inner"})
        self.assertGreaterEqual(yl["D"], 0.0)
        self.assertIn(yl["level"], ("平衡", "轻度", "中度", "重度"))
        # 06-03 高温 37.4℃ + 电象极端 → 热象、重度、必须开方
        self.assertGreater(yl["six"]["heat"], 1.0)
        self.assertEqual(yl["level"], "重度")
        self.assertTrue(yl["need_prescription"])
        roles = [m["role"] for m in yl["modules"]]
        self.assertIn("君", roles)
        self.assertIn("佐", roles)
        # 只给需求声明，不指定产品与剂量
        for m in yl["modules"]:
            self.assertNotIn("ml", m["demand"].lower())
            self.assertNotIn("kg", m["demand"].lower())

    def test_songshu_five_dimensions_and_reversibility(self):
        ss = self.r["specialize"]["songshu"]
        # V 映射 + 趋势 + 可逆性 + 证据链
        self.assertGreater(ss["V"], 0.0)
        self.assertLessEqual(ss["V"], 1.0)
        self.assertIn(ss["V_trend"], ("下降", "上升", "持平"))
        self.assertIn(ss["reversibility_cn"], ("全力抢救", "局部止损", "放弃/改种"))
        for k in ("D", "M", "T", "I", "W", "evidence"):
            self.assertIn(k, ss)
        self.assertTrue(ss["D"]["candidates"])       # 06-03 有热害候选
        self.assertEqual(ss["D"]["top"], "热害")
        self.assertEqual(ss["M"]["code"], "M-CHRONIC")  # 连续 3 天 Alert≥2 + GXI 下降
        self.assertIn(ss["evidence"]["grade"], ("标准签发", "暂定签发", "仅取证"))
        # 证据链不完整（无田间调查/施药记录）→ 置信度受限，不得谎报标准签发
        self.assertLess(ss["evidence"]["confidence"], 0.60)
        self.assertEqual(ss["evidence"]["grade"], "仅取证")

    def test_songshu_normal_case_not_overdiagnosed(self):
        """05-17 Alert 2、GXI 0.996：不应被判死亡/止损。"""
        import json as _json
        from engine.pipeline import run_window as _rw
        b = _json.loads((BASE / "rust" / "data" / "bundle_2026-05-17.json").read_text(encoding="utf-8"))
        data = {"daily": b["daily"], "hourly": b["hourly"], "clim_raw": b["clim_raw"], "fetched_at": b.get("fetched_at", ""), "sources": []}
        r = _rw(self.prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        ss = r["specialize"]["songshu"]
        self.assertEqual(ss["reversibility"], "RESCUE")
        self.assertEqual(ss["M"]["code"], "M-SUBACUTE")
        self.assertEqual(ss["evidence"]["got"]["D"], 0)

    def test_songshu_annotation_on_alert3_orders(self):
        """A1 全量接入（2026-12-21）：Alert 3 单据「宋术建议」按 decision.reversibility 渲染；可逆性进 decision_hash。"""
        from engine.dashboard import render_dashboard as _rd
        ss = self.r["specialize"]["songshu"]
        self.assertEqual(ss["reversibility"], "CONTAIN")
        self.assertEqual(self.r["decision"]["reversibility"]["code"], "CONTAIN")
        html = _rd(self.r)
        self.assertIn('<span class="k">宋术建议</span>', html)
        self.assertEqual(html.count('<span class="k">宋术建议</span>'), 1)  # 只标 Y-E 应急单，Y-F/Y-W 不重复标
        self.assertIn("<b>局部止损</b> · 停止增量投入", html)
        self.assertIn("宋术闸门：V=0.748", html)
        self.assertIn("A1 全量接入", html)
        ye = [o for o in self.r["decision"]["orders"] if o["type"] == "Y-E"]
        self.assertTrue(ye and ye[0]["alert_level"] == 3)
        self.assertIn("宋术：局部止损", ye[0]["trigger"])

    def test_songshu_annotation_absent_below_alert3(self):
        """Alert 2（05-17，RESCUE）不出现单据标注；缺 specialize（旧结果）也照常渲染；旧冻结结果无 decision.reversibility 不标注。"""
        import json as _json
        from engine.pipeline import run_window as _rw
        from engine.dashboard import render_dashboard as _rd
        b = _json.loads((BASE / "rust" / "data" / "bundle_2026-05-17.json").read_text(encoding="utf-8"))
        data = {"daily": b["daily"], "hourly": b["hourly"], "clim_raw": b["clim_raw"], "fetched_at": b.get("fetched_at", ""), "sources": []}
        r = _rw(self.prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        html = _rd(r)
        self.assertNotIn('<span class="k">宋术建议</span>', html)
        r2 = _json.loads(_json.dumps(r))
        r2.pop("specialize", None)
        html2 = _rd(r2)
        self.assertNotIn('<span class="k">宋术建议</span>', html2)
        self.assertIn("宋术未运行", html2)
        # 向后兼容：旧冻结结果（无 decision.reversibility）即使 Alert 3 也不标注、不崩
        r3 = _json.loads(_json.dumps(self.r))
        r3["decision"].pop("reversibility", None)
        html3 = _rd(r3)
        self.assertNotIn('<span class="k">宋术建议</span>', html3)

    def test_yangzhai_partial_ahi_and_site_scores(self):
        yz = self.r["specialize"]["yangzhai"]
        # 无小单录入 → 只有 6 项代理，覆盖率低 → 部分 AHI 不评级
        self.assertFalse(yz["full"])
        self.assertIn("部分 AHI", yz["grade"])
        self.assertLess(yz["coverage"], 0.75)
        self.assertIsNone(yz["dims"]["S"]["score"])          # 空间秩序全待录入
        self.assertEqual(yz["dims"]["S"]["coverage"], 0.0)
        self.assertIsNotNone(yz["dims"]["Q"]["score"])       # 气场流动有代理
        self.assertEqual(yz["dims"]["Q"]["coverage"], 0.75)
        self.assertGreater(yz["AHI"], 0.0)
        self.assertLessEqual(yz["AHI"], 100.0)
        self.assertEqual(yz["todo"][0]["code"], "S1")
        self.assertTrue(any("O1" in a or "O3" in a or "Q3" in a or "M4" in a for a in yz["advice"]))

    def test_yangzhai_with_manual_site_scores(self):
        """注入小单分数：覆盖率提升 → 四维齐全可评级；高分给出卓越级。"""
        import json as _json
        from engine.specialize.yangzhai import build_yangzhai
        p = _json.loads((BASE / "profiles" / "specialize.json").read_text(encoding="utf-8"))["yangzhai"]
        p = _json.loads(_json.dumps(p))
        p["sites"]["zhengzhou"]["scores"] = {"S1": 90, "S2": 88, "S3": 85, "S4": 92, "M1": 86, "M2": 84, "M3": 88}
        # 同时把 6 个代理值调到适宜带（临时改 result 副本）
        r = _json.loads(_json.dumps(self.r))
        r["profile"]["site"]["id"] = "zhengzhou"
        r["snapshot"].update({"par_umol": 900.0, "soil_moisture_pct": 70.0, "wind_ms": 1.5, "co2_ppm": 420.0, "vpd_kpa": 0.8, "rh_mean": 65.0})
        yz = build_yangzhai(r, p)
        self.assertTrue(yz["full"])
        self.assertGreaterEqual(yz["coverage"], 0.75)
        self.assertIn(yz["grade"], ("卓越级", "优秀级", "良好级", "合格级", "不合格"))
        self.assertGreater(yz["AHI"], 80)
        self.assertEqual(len(yz["todo"]), 0)

    def test_module_failure_is_isolated(self):
        """单个模块抛错不能阻断主链/其他模块。"""
        from engine.specialize import run as srun
        orig = srun.__dict__["build_yaoliao"]

        def boom(result, params=None):
            raise RuntimeError("boom")

        srun.build_yaoliao = boom
        try:
            out = srun.build_specialize(self.r, self.prof)
            self.assertIn("error", out["yaoliao"])
            self.assertNotIn("error", out["huashu"])
        finally:
            srun.build_yaoliao = orig

class TestSongshuA1Gate(unittest.TestCase):
    """A1 全量接入（2026-12-21）：宋术可逆性成为 decide 的输入（动作/单据闸门），进 decision_hash。"""

    @classmethod
    def setUpClass(cls):
        import json as _json
        from engine.pipeline import run_window as _rw
        b = _json.loads((BASE / "rust" / "data" / "bundle_2026-06-03.json").read_text(encoding="utf-8"))
        data = {"daily": b["daily"], "hourly": b["hourly"], "clim_raw": b["clim_raw"], "fetched_at": b.get("fetched_at", ""), "sources": []}
        cls.prof = load_profile(BASE / "profiles" / "wheat_zhengzhou.json")
        cls.data = data
        cls.r = _rw(cls.prof, data, dt.date(2026, 6, 3), hour=13, window_days=7)

    def test_evaluate_reversibility_thresholds(self):
        """纯函数：V/ΔV/W 临界 → RESCUE / CONTAIN / STOP（宋术 §6.2.2）。"""
        from engine.songshu_rev import evaluate_reversibility
        g = {"gxi": 0.99, "params": []}
        # GXI 0.99 → V≈0.98 > V_rescue 0.35 → RESCUE
        self.assertEqual(evaluate_reversibility(g, 0, [{"gxi": 0.99}, {"gxi": 0.99}])["code"], "RESCUE")
        # GXI 0.60 → V≈0.375（0.5→0.25,0.7→0.5 线性：0.60→0.375）略高于 0.35；GXI 0.55 → V≈0.3125 < 0.35 → CONTAIN
        self.assertEqual(evaluate_reversibility({"gxi": 0.55, "params": []}, 2, [{"gxi": 0.55}])["code"], "CONTAIN")
        # V 单调下降且 V<V_crit：GXI 0.50 → V=0.25 < 默认 V_crit 0.20? 否；用 v_crit=0.26 使其成立
        st = evaluate_reversibility({"gxi": 0.50, "params": []}, 3, [{"gxi": 0.8}, {"gxi": 0.50}], {"v_crit": 0.26})
        self.assertEqual(st["code"], "STOP")
        self.assertLess(st["delta"], 0)
        # 同样 V 但 ΔV ≥ 0 → 不判 STOP（宋术 §2 定义 2.2 需同时满足）
        st2 = evaluate_reversibility({"gxi": 0.50, "params": []}, 3, [{"gxi": 0.40}, {"gxi": 0.50}], {"v_crit": 0.26})
        self.assertEqual(st2["code"], "CONTAIN")
        # W 达临界 + Alert 3 → CONTAIN（即使 V 高），用构造参数验证
        g2 = {"gxi": 0.99, "params": [{"status": "越界", "value": 40.0, "lo": 15, "hi": 28, "crit_lo": 5, "crit_hi": 35}]}
        self.assertEqual(evaluate_reversibility(g2, 3, [{"gxi": 0.99}])["code"], "CONTAIN")
        self.assertEqual(evaluate_reversibility(g2, 2, [{"gxi": 0.99}])["code"], "RESCUE")

    def test_06_03_contain_suppresses_input_declaration_only(self):
        """06-03 CONTAIN：C05 需求声明被抑制；现场动作 T08/L01/M01/T01 保留；Alert 等级语义不变。"""
        d = self.r["decision"]
        self.assertEqual(d["alert"], 3)
        self.assertEqual(d["priority"], "P0")
        self.assertEqual(d["confirm"], "必须人工确认")
        self.assertEqual(d["reversibility"], {"code": "CONTAIN", "cn": "局部止损", "V": 0.7483, "delta": -0.114, "source": "songshu"})
        codes = [a["code"] for a in d["actions"]]
        self.assertEqual(codes, ["GX-ACT-L01", "GX-ACT-T08", "GX-ACT-M01", "GX-ACT-T01"])
        self.assertEqual(d["demand_declarations"], [])
        sup = {x["code"]: x for x in d["suppressed_actions"]}
        self.assertIn("GX-ACT-C05", sup)
        self.assertIn("宋术可逆性=局部止损", sup["GX-ACT-C05"]["reason"])
        ye = next(o for o in d["orders"] if o["type"] == "Y-E")
        self.assertIn("宋术：局部止损", ye["trigger"])
        # decision_hash 覆盖 reversibility：改动该字段 → 哈希变化
        from engine.audit import decision_hash
        d2 = copy.deepcopy(d)
        d2["reversibility"]["code"] = "RESCUE"
        self.assertNotEqual(decision_hash(d), decision_hash(d2))

    def test_stop_suppresses_all_and_adds_routine(self):
        """STOP（不可逆）→ 全部动作抑制 + SONGSHU-STOP 归档项 + Y-E 标注「放弃/改种」。"""
        from engine.decide import build_actions, build_orders
        acts = build_actions(self.r["snapshot"], self.prof, self.r["gxi"], self.r["drivers"], 3, False, reversibility="STOP")
        self.assertEqual(acts["actions"], [])
        codes = {x["code"] for x in acts["suppressed"]}
        self.assertTrue({"GX-ACT-L01", "GX-ACT-T08", "GX-ACT-M01", "GX-ACT-T01", "GX-ACT-C05"} <= codes)
        self.assertTrue(all("宋术可逆性=放弃/改种" in x["reason"] for x in acts["suppressed"]))
        orders = build_orders(self.r["snapshot"], self.prof, 3, [], False, self.r["snapshot"]["assess_time"], reversibility="STOP")
        ye = next(o for o in orders if o["type"] == "Y-E")
        self.assertIn("宋术：放弃/改种", ye["trigger"])

    def test_rescue_path_unchanged(self):
        """RESCUE（05-17，V≈0.99）→ 不出现任何宋术抑制，动作与告警前一致。"""
        import json as _json
        from engine.pipeline import run_window as _rw
        b = _json.loads((BASE / "rust" / "data" / "bundle_2026-05-17.json").read_text(encoding="utf-8"))
        data = {"daily": b["daily"], "hourly": b["hourly"], "clim_raw": b["clim_raw"], "fetched_at": b.get("fetched_at", ""), "sources": []}
        r = _rw(self.prof, data, dt.date(2026, 5, 17), hour=13, window_days=7)
        d = r["decision"]
        self.assertEqual(d["reversibility"]["code"], "RESCUE")
        self.assertEqual([a["code"] for a in d["actions"]], ["GX-ACT-T06", "GX-ACT-C03"])
        self.assertFalse(any("宋术可逆性" in x["reason"] for x in d["suppressed_actions"]))
        yo = next(o for o in d["orders"] if o["type"] == "Y-O")
        self.assertNotIn("宋术：", yo["trigger"])

    def test_alert0_rescue(self):
        """Alert 0（12-16）→ RESCUE，无动作无抑制，decision 仍带 reversibility 字段。"""
        from engine.pipeline import run_window as _rw
        import json as _json
        b = _json.loads((BASE / "rust" / "data" / "bundle_2026-12-16.json").read_text(encoding="utf-8"))
        data = {"daily": b["daily"], "hourly": b["hourly"], "clim_raw": b["clim_raw"], "fetched_at": b.get("fetched_at", ""), "sources": []}
        r = _rw(self.prof, data, dt.date(2026, 12, 16), hour=13, window_days=7)
        d = r["decision"]
        self.assertEqual(d["alert"], 0)
        self.assertEqual(d["reversibility"]["code"], "RESCUE")
        self.assertEqual(d["actions"], [])
        self.assertEqual([x["code"] for x in d["suppressed_actions"]], [])
