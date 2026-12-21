"""生成水稻物种包 + 地块包（走 base.json 继承）。

参数来源：
- 光相 §E.4.2 水稻 RIC.* 11 参数（原权重合计 1.80，归一化后
  W_L=0.306 / W_C=0.250 / W_M=0.139 / W_T=0.306）
- 气阳 §9.1 水稻驱动参数 + §I.4.2 S1 阈值表：风速 >8/>17、日降水 >50/>100、
  连阴雨 >5d/>8d、低温 <12/<5、高温 >35/>40、日辐射 <8/<5
- 物候 GDD 阈值（§6.4.3 水稻）：播种→出苗 80-120、出苗→分蘖 200-350、
  分蘖→拔节 400-550、拔节→抽穗 600-800、抽穗→成熟 800-1100
公开气象数据不可得的参数（R:FR / 根际O₂ / 乙烯 / 茎秆应变 / 土壤水势）obs=null，
与小麦 C1/C2 口径一致，不参与 GXI 加权但仍保留权重与出处（可解释）。
"""
from __future__ import annotations

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PDIR = ROOT / "profiles"


def P(pid, channel, name, unit, lo, hi, crit_lo, crit_hi, weight, obs, obs_note, prov, **extra):
    return {
        "id": pid, "channel": channel, "name": name, "unit": unit,
        "lo": lo, "hi": hi, "crit_lo": crit_lo, "crit_hi": crit_hi,
        "weight": weight, "obs": obs, "obs_note": obs_note,
        "provenance": prov, **extra,
    }


def main() -> None:
    rice = {
        "_extends": ["base.json"],
        "crop": "rice",
        "crop_name": "水稻",
        "gdd": {"base": 10.0, "vern_lo": 0.0, "vern_hi": 0.0},
        "stages": [
            {"code": "SE", "name": "出苗期", "gdd_from": 0, "gx_stage": "GX-S-02", "gx_stage_name": "苗期", "lai": 0.3},
            {"code": "TP", "name": "分蘖期", "gdd_from": 100, "gx_stage": "GX-S-03", "gx_stage_name": "营养生长期", "lai": 1.5},
            {"code": "JT", "name": "拔节期", "gdd_from": 470, "gx_stage": "GX-S-03", "gx_stage_name": "营养生长期", "lai": 3.5},
            {"code": "HD", "name": "抽穗扬花期", "gdd_from": 700, "gx_stage": "GX-S-04", "gx_stage_name": "开花期", "lai": 6.0},
            {"code": "GF", "name": "灌浆期", "gdd_from": 900, "gx_stage": "GX-S-05", "gx_stage_name": "果实/种子发育", "lai": 5.5},
            {"code": "MT", "name": "成熟期", "gdd_from": 1100, "gx_stage": "GX-S-05", "gx_stage_name": "果实/种子发育", "lai": 3.0},
        ],
        "params": [
            P("RIC-L1", "L", "PAR（冠层顶部）", "μmol/m²/s", 800, 1500, 200, 2200, 0.30,
              "par_umol", "短波辐射换算：PAR ≈ 短波 W/m² × 0.45 × 4.57", "光相 §E.4.2 [原]"),
            P("RIC-L2", "L", "R:FR 比", "—", 1.0, 1.3, 0.7, None, 0.15,
              None, "公开气象数据不可得，未参与 GXI 加权", "光相 §E.4.2 [原]"),
            P("RIC-L3", "L", "日长（幼穗分化期）", "h", 12, 14, 10, 16, 0.10,
              "day_length_h", "天文日长计算（纬度按地块）", "光相 §E.4.2 [原]"),
            P("RIC-C1", "C", "根际 NO₃⁻", "mg/kg", 15, 40, 5, 80, 0.20,
              None, "公开气象数据不可得，未参与 GXI 加权", "光相 §E.4.2 [原]"),
            P("RIC-C2", "C", "根际 O₂（水层下）", "mg/L", 2, 6, 0.5, None, 0.15,
              None, "公开气象数据不可得，未参与 GXI 加权", "光相 §E.4.2 [原]"),
            P("RIC-C3", "C", "乙烯浓度（淹水时）", "ppm", 0, 1, None, 5, 0.10,
              None, "公开气象数据不可得，未参与 GXI 加权", "光相 §E.4.2 [原]（越低越好，下界为物理下限）"),
            P("RIC-M1", "M", "风速", "m/s", 0, 3, None, 8, 0.15,
              "wind_ms", "评估时刻小时风速；>8 m/s 倒伏风险", "光相 §E.4.2 [原]"),
            P("RIC-M2", "M", "茎秆应变", "με", 0, 500, None, 2000, 0.10,
              None, "公开气象数据不可得，未参与 GXI 加权", "光相 §E.4.2 [原]"),
            P("RIC-T1", "T", "水温（分蘖期）", "℃", 25, 32, 15, 38, 0.25,
              "t_air", "公开数据无水温，暂以气温代理（S0，待标定）", "光相 §E.4.2 [原]；水温代理为 v0 口径（S0）"),
            P("RIC-T2", "T", "土壤水势", "kPa", -30, -5, -100, None, 0.20,
              None, "公开气象数据不可得，未参与 GXI 加权", "光相 §E.4.2 [原]（值越负越干）"),
            P("RIC-T3", "T", "VPD", "kPa", 0.8, 2.0, None, 3.5, 0.10,
              "vpd_kpa", "由日均温+日均 RH 近似（同小麦口径）", "光相 §E.4.2 [原]"),
        ],
        "drivers": {
            "wind": {"c_trans": 1.00, "c_gas": 0.15, "c_mech": 0.03, "u_crit": 5.0, "ca_ppm": 420.0, "ci_ppm": 280.0},
            "rain": {"c_infil": 0.55, "I_soil": 0.80, "c_waterlog": 0.60, "c_nutri": 0.20,
                     "N_soil": 0.60, "c_disease": 0.50, "theta_rain": 0.90, "P_pathogen": 0.55},
            "thunder": {
                "c_heat": 0.10, "c_cold": 0.12, "c_Nfix": 0.04, "delta_NOx": 0.50, "L_lightning": 0.0,
                "stage_crit": {
                    "SE": {"t_heat": 35, "t_low": 12}, "TP": {"t_heat": 35, "t_low": 12},
                    "JT": {"t_heat": 35, "t_low": 12}, "HD": {"t_heat": 35, "t_low": 15},
                    "GF": {"t_heat": 35, "t_low": 15}, "MT": {"t_heat": 35, "t_low": 15},
                },
            },
            "electric": {"c_photo": 1.00, "c_GDD": 1.00, "c_UV": 0.05, "uv_threshold": 6.0,
                         "c_DIF": 0.03, "k_lai": 0.60, "t_base": 10.0},
        },
        "thresholds_by_stage": {
            "SE": {"wind": [8, 17], "precip_day": [50, 100], "t_low": [12, 5], "t_high": [35, 40]},
            "TP": {"wind": [8, 17], "precip_day": [50, 100], "t_low": [12, 5], "t_high": [35, 40]},
            "JT": {"wind": [8, 17], "precip_day": [50, 100], "t_low": [12, 5], "t_high": [35, 40]},
            "HD": {"wind": [8, 17], "precip_day": [50, 100], "t_low": [15, 8], "t_high": [35, 40]},
            "GF": {"wind": [8, 17], "precip_day": [50, 100], "t_low": [15, 8], "t_high": [35, 40]},
            "MT": {"wind": [8, 17], "precip_day": [50, 100], "t_low": [15, 8], "t_high": [35, 40]},
        },
        "threshold_note": "气阳 §I.4.2 S1 + §9.1：水稻 风速>8/>17（抽穗扬花）；日降水>50/>100（分蘖、灌浆）；连阴雨>5d/>8d；低温<12/<5（苗期、幼穗分化）；高温>35/>40（抽穗扬花）；日辐射<8/<5。连阴雨天数为多年气候态，v0 暂以雨日频次代理（S0，待标定）。",
        "compound": {
            "dry_hot_wind": {"name": "高温干旱复合胁迫（干热风）", "electric_pct": 90, "rain_pct": 25, "t_max": 35},
            "storm_convection": {"name": "暴雨+对流复合灾害", "rain_pct": 90, "thunder_pct": 75},
            "cold_wave_wind": {"name": "寒潮大风", "wind_pct": 90, "t_min_below_low_stress": True},
            "severe_convection_heat": {"name": "强对流+高温", "thunder_pct": 90, "electric_pct": 90},
        },
        "param_actions": {
            "RIC-L1": {"low": ["GX-ACT-L02"], "high": ["GX-ACT-L01"]},
            "RIC-L2": {"low": ["GX-ACT-L03"]},
            "RIC-L3": {"low": ["GX-ACT-L02"], "high": ["GX-ACT-L03"]},
            "RIC-C1": {"low": ["GX-ACT-C04"]},
            "RIC-C2": {"low": ["GX-ACT-C03"]},
            "RIC-C3": {"high": ["GX-ACT-C03"]},
            "RIC-M1": {"high": ["GX-ACT-M01"]},
            "RIC-M2": {"high": ["GX-ACT-M01"]},
            "RIC-T1": {"low": ["GX-ACT-T02"], "high": ["GX-ACT-T08", "GX-ACT-T03"]},
            "RIC-T2": {"low": ["GX-ACT-T01"], "high": ["GX-ACT-T06", "GX-ACT-C03"]},
            "RIC-T3": {"high": ["GX-ACT-L01", "GX-ACT-T01"]},
        },
        "driver_actions": {
            "wind": {"1": ["GX-ACT-M01"], "2": ["GX-ACT-M01"], "3": ["GX-ACT-M01"]},
            "rain": {"1": ["GX-ACT-T06"], "2": ["GX-ACT-T06", "GX-ACT-C03"], "3": ["GX-ACT-T06", "GX-ACT-C03"]},
            "thunder_cold": ["GX-ACT-T02"],
            "thunder_heat": ["GX-ACT-T03", "GX-ACT-T01"],
            "electric_low": ["GX-ACT-L02"],
            "electric_high": ["GX-ACT-L01"],
        },
        "routine_by_stage": {
            "SE": [{"name": "出苗期查苗补苗、浅水护苗", "note": "常规农事"}],
            "TP": [{"name": "分蘖期晒田控蘖、查苗", "note": "常规农事"}],
            "JT": [{"name": "拔节期水肥需求声明、防倒伏", "note": "常规农事"}],
            "HD": [{"name": "抽穗扬花期避雨施药需求声明（稻瘟病/纹枯病），关注连阴雨与高温", "note": "常规农事"}],
            "GF": [{"name": "灌浆期叶面肥需求声明、保持水层、防早衰", "note": "常规农事"}],
            "MT": [{"name": "成熟期适时排水落干、收割", "note": "常规农事"}],
        },
    }
    (PDIR / "rice.json").write_text(json.dumps(rice, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    # 地块层：武汉（长江中下游水稻主产区）
    plot = {
        "_extends": ["base.json", "rice.json"],
        "pack_id": "GXC.RIC.WH.v0.1",
        "version": "v0.1",
        "status": "水稻物种参数抄自《徐农分光相》§E.4.2（[原]，权重合计 1.80）；气阳阈值抄自 §I.4.2 S1 / §9.1；物候 GDD、水温代理、连阴雨代理、部分参数 obs 缺失为 v0 初值（S0，待标定）",
        "variety": "中稻（示例，未指定具体品种）",
        "sowing_md": "05-15",
        "site": {
            "id": "wuhan", "name": "武汉", "region_code": "420", "lat": 30.59, "lon": 114.30,
            "timezone": "Asia/Shanghai", "soil_fc_vol": 0.45, "scene": "field",
            "scene_note": "露地水田（水稻，中稻）。动作库按 scene 过滤；水稻耐渍，雨象动作以排水/控水为主",
            "soil_moisture": {
                "source": "era5_0_7cm", "proxy": True,
                "note": "ERA5 0–7cm 体积含水率作水田表层水分代理；水稻需水层，田间持水量口径与水田不同，接入田间水位传感器后改 source=sensor、proxy=false",
            },
        },
    }
    (PDIR / "rice_wuhan.json").write_text(json.dumps(plot, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print("OK: 生成 profiles/rice.json（物种层）+ profiles/rice_wuhan.json（地块层）")


if __name__ == "__main__":
    main()
