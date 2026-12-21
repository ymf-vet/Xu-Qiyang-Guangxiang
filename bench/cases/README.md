# 离线测试案例数据集 · Offline Test Case Datasets

> 本目录收录从生产服务器采集的真实气象缓存，作为**可离线复现的测试案例**。
> 数据来源为 Open-Meteo（公开气象），不含任何主机/路径/密钥。

## 目录结构

```
bench/cases/
├── cities/<city>/          # 5 个代表城市的气象缓存（每城 47 文件，约 1.8 MB）
│   ├── beijing/            #   国内，Asia/Shanghai (UTC+8)
│   ├── london/             #   英国，Europe/London (UTC+0)
│   ├── frankfurt/          #   德国，Europe/Berlin (UTC+1)
│   ├── kolkata/            #   印度，Asia/Kolkata (UTC+5:30，半小时时区)
│   └── wellington/         #   新西兰，Pacific/Auckland (UTC+13)
├── zhengzhou/
│   ├── raw/                # 郑州历史气候窗口缓存（65 文件，含 watermark.json）
│   └── raw-rt/             # 郑州实时观测缓存（36 文件）
└── db/
    └── beijing.sqlite      # 北京实例运行库（含完整哈希链，用于链校验样例）
```

每个城市缓存包含：10 年气候窗口（`<city>_clim_<year>_<date>.json`）、日值（`<city>_daily_<start>_<end>.json`）、
实时观测（`<city>_current.json`）、预报（`forecast_daily7` / `forecast_daily_p5`）与小时值（`hourly`）。

## 怎么用

### 单城离线复现（不需要联网）
```bash
# 北京，实时观测模式（用病例 cache，不联网）
./rust/target/debug/qy-runtime --profile profiles/cities/beijing.json \
  --fetch --realtime --no-watermark --date 2026-12-21 --days 7 --clock system --verify \
  --cache-dir bench/cases/cities/beijing --db /tmp/bj.sqlite --out /tmp/bj_out
```
其余城市把 `beijing` 换成 `london` / `frankfurt` / `kolkata` / `wellington`。

### 郑州（主实例缓存）
```bash
./rust/target/debug/qy-runtime --profile profiles/wheat_zhengzhou.json \
  --fetch --realtime --no-watermark --date 2026-12-21 --days 7 --clock system --verify \
  --cache-dir bench/cases/zhengzhou/raw --db /tmp/zz.sqlite --out /tmp/zz_out
```

### 哈希链校验样例
```bash
./rust/target/debug/qy-runtime --verify-only --db bench/cases/db/beijing.sqlite
```

### 一键跑全部案例
```bash
bash bench/run_cases.sh                # 需要先 cargo build
```

## 已验证的输出（2026-12-21，`--clock system`）

| 城市 | 时区 | Alert | 说明 |
|---|---|---|---|
| beijing | UTC+8 | 2 | 中度胁迫，P1 / 4h / 人工确认（可预授权） |
| london | UTC+0 | 3 | 严重胁迫，P0 / 1h / 必须人工确认 |
| frankfurt | UTC+1 | 2 | 中度胁迫 |
| kolkata | UTC+5:30 | 2 | 中度胁迫（半小时时区） |
| wellington | UTC+13 | 3 | 严重胁迫 |
| zhengzhou | UTC+8 | 2 | 主实例缓存（raw / raw-rt 均验证） |

> 这些城市包是**通量测试包**（`profiles/cities/*.json`，冬小麦示例、统一播期 10-12），
> 仅用于验证实时数据链路、哈希链与看板在多站点/多时区下的稳定性，**不作为当地农事建议**。

## 数据说明

- 数据为 Open-Meteo 公开气象数据（`--clock system` 时评估时刻取运行时当前时间）。
- `db/beijing.sqlite` 是服务器运行库的采集副本，含多个 run 的完整事件链 + HMAC 签名，可用于验证 `--verify-only` 与签名口径。
- 案例数据随仓库发布；重新生成看板/结果请用上面的命令写到 `/tmp` 等临时目录，不要污染仓库。
