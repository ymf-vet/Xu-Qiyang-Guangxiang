# Xu-qiyang-guangxiang · 徐农分气阳 × 光相 植物版引擎

**Related projects**: [DT-PT-XM / Yushi](https://github.com/ymf-vet/DT-PT-XM) (pet-care app) · [QiyangAuto](https://github.com/ymf-vet/QiyangAuto) (animal microclimate engine)


> **主文档：简体中文** · [English supplement](README.en.md)（英文为补充译文，一切以中文为准）

> 项目：徐农分气阳（植物外部驱动）+ 光相（植物四维感知）→ 可运行引擎
> 建档：2026-12-16 · 状态：**v0 最小闭环 + Rust 运行时已跑通（Python 102 项 + Rust 43 单测 + 2 CLI 集成 + 1 golden）· 首页普通人视角 + 球形热力图/龙卷风图 · 特化模块 4 个已接入（华术/药疗/宋术 + 阳宅静态体检）+ 管喻/农政不接 · A1 宋术可逆性全量接入 decide（CONTAIN 停止增量投入、STOP 仅归档，`decision.reversibility` 进哈希，golden 重冻结）· 执行闭包网关 P0 干跑骨架已实现 · 动作状态机 + 指令有效期 + HMAC 签名审计 + 时钟降级门控 · 可离线复现**
> Web 界面：浅色详细版 UI 已移植到 Rust 运行时；首页按普通人视角重构——先「要不要担心 / 为什么 / 要做什么」三问，再球形分位热力图 + 分项龙卷风图，专业明细后置。
> 来源材料：徐农分理论原文（气阳 + 光相两份，随仓库归档）。

---

## 0. 一句话

**植物版「气阳（外部驱动）→ 光相（感知校准）→ 决策输出」是一条可直接执行的 4 步链路**；
相比动物版 `QiyangAuto/auto_env_rs`（建议型、有动物伦理人工闸），植物版**简单在“可直接执行决策”**，**复杂在“多了物候/积温”**。

它不是“又一个作物模型”：DSSAT/APSIM 那类算「作物长成什么样」（生物量、产量），本项目算「**外部驱动有多强**、**植物感受如何**、**今天这一小时该动哪个阀、谁签字、事后怎么验**」——输出动作清单和单据，带执行闭环与审计。

---

## 1. 快速开始

```bash
# 在仓库根目录
python -m engine.run                       # 今天（郑州冬小麦，13:00 评估）
python -m engine.run --date 2026-05-17     # 指定历史日（真实归档数据）
python -m engine.run --offline             # 只用本地缓存
python -m unittest discover -s tests -v    # 验收测试（102 项）

# Rust 运行时（离线 bundle / 在线拉数 / SQLite / 真实时钟 / 看板）
cargo test --offline --manifest-path rust/Cargo.toml   # 43 单测 + 2 CLI 集成 + golden
./rust/target/debug/qy-runtime --date 2026-06-03 --bundle rust/data/bundle_2026-06-03.json --out rust/out_golden --verify
./rust/target/debug/qy-runtime --fetch --date today --cache-dir rust/data/raw --bundle-out rust/data/bundle_fetched.json --clock system --db rust/data/qy_runtime.sqlite --verify
./rust/target/debug/qy-runtime --verify-only --db rust/data/qy_runtime.sqlite

# 动作状态机（DRAFT → CONFIRMED → EXECUTED → CLOSED / → EXPIRED）与指令有效期自动过期
./rust/target/debug/qy-runtime --action-state --db rust/data/qy_runtime.sqlite --run-id 4
./rust/target/debug/qy-runtime --action-state --db rust/data/qy_runtime.sqlite --run-id 4 --action-code GX-ACT-L01 --action CONFIRMED --action-idem-key conf-1 --sign-key KEY --clock replay --now 2026-06-03T13:10:00Z
./rust/target/debug/qy-runtime --expire-actions --db rust/data/qy_runtime.sqlite --run-id 4 --sign-key KEY --clock replay --now 2026-06-03T14:30:00Z
```

> Windows 下二进制为 `qy-runtime.exe`；Linux/macOS 去掉后缀。Rust 依赖已 `vendor/`，`cargo test --offline` 无需联网。

产物在 `out/`：`dashboard.html`（看板）+ `result.json`（完整结果）。已附三个评估：今天 2026-12-16（Alert 0）、案例 2026-05-17（Alert 2）、案例 2026-06-03（Alert 3）。

### 实时观测模式（Open-Meteo current，15 分钟粒度）

```bash
python -m engine.run --profile profiles/wheat_hangzhou.json --date today --realtime --out out/hangzhou_live
./rust/target/debug/qy-runtime --profile profiles/wheat_hangzhou.json --fetch --realtime --date today --cache-dir rust/data/raw --out out/hangzhou_rust --clock system --verify
```

---

## 1b. 平台支持（三平台）

Rust 运行时 `qy-runtime` 提供三个平台的发布二进制，一套源码、同一套 golden：

| 平台 | Rust target | 二进制 | 构建环境 |
|---|---|---|---|
| **x86 Linux** | `x86_64-unknown-linux-gnu` | `qy-runtime-<ver>-x86_64-linux` | Linux x86_64 主机（原生）或容器 |
| **ARM (aarch64 Linux)** | `aarch64-unknown-linux-gnu` | `qy-runtime-<ver>-aarch64-linux` | Linux 主机 + aarch64 交叉 gcc + sysroot（如 Orange Pi 等 ARM 板/ARM64 服务器） |
| **x86 Windows** | `x86_64-pc-windows-msvc`（或 `-gnu`） | `qy-runtime-<ver>-x86_64-windows.exe` | Windows 主机（MSVC），或 Linux + mingw-w64（→ windows-gnu） |

**构建**（依赖已 vendor，全程 `--offline`）：
```bash
bash scripts/build.sh --list                 # 列出三平台与对应 target / 适用环境
bash scripts/build.sh                        # 自动探测本机可构建的 target
bash scripts/build.sh --target x86_64-linux  # 指定单个平台
bash scripts/build.sh --target aarch64-linux # ARM（需交叉 gcc/sysroot）
bash scripts/build.sh --target x86_64-windows
```
产物在 `dist/`：`qy-runtime-<版本>-<平台>(.exe)`，各带 `.sha256` 侧车。二进制不入 git，按平台在对应构建环境产出后随 GitHub Releases 分发（见 `scripts/download.sh`）。

**各平台运行**：
- **x86 Linux / ARM**：`./qy-runtime ...`（Linux 下直接用；ARM 板子放 `/opt/qiyang-runtime/bin/qy-runtime`，见 `scripts/install.sh`）。
- **Windows**：`qy-runtime.exe ...`（PowerShell / cmd；`.exe` 后缀）。
- **Python 标定层**（`engine/`，纯标准库）三平台通用，无额外依赖。

> 交叉编译提示：在 Windows 上编译 Linux/ARM 需要对应交叉 gcc（bundled SQLite 的 C 代码），因此**建议在 Linux 主机上产出 Linux/ARM 二进制**（如 CI 或 ARM 构建机）；Windows 二进制在 Windows 或 Linux+mingw 上产出。

---

## 2. 本目录文件

| 文件 / 目录 | 内容 |
|---|---|
| `README.md` | 本文件（总入口） |
| `docs/USAGE.md` / `docs/USAGE.en.md` | **使用说明书（中文主 + 英文补充）**：功能清单、看板阅读、API、Webhook 推送、运维排障、传感器参考 |
| `徐农分气阳.md` | 原文：气象阳墨模型 → 植物生理外部驱动 |
| `徐农分光相.md` | 原文：基于墨学光相的植物多维感知 |
| `00_立项与范围.md` | 为什么做、做什么、不做什么、验收标准（已全部勾选） |
| `01_架构复用分析.md` | 四步链路、与 auto_env 的复用/新写清单、数据结构草案 |
| `02_原文要点摘录.md` | 气阳/光相关键公式、阈值、分级、单据的摘录 |
| `03_v0实现说明.md` | v0 实现：怎么跑、代码结构、逐条口径对照、数据源、时钟与 ms 级可追溯、已知局限 |
| `engine/` | Python 标定层：`preprocess` / `drivers` / `gxi` / `decide` / `audit` / `fetch` / `pipeline` / `dashboard` / `run` + `serve.py`（HTTP/API/SSE/备份/webhook）+ `backup.py`（SQLite 导出/备份）+ `specialize/` |
| `rust/` | Rust 运行时：纯函数内核 + clock/audit/store/render/fetch + 动作状态机与指令有效期 + vendor 离线依赖 + systemd 部署模板 + golden 回归 |
| `rust/deploy/` | systemd 单元模板与 `qy.env.example`（密钥占位值，真实值不入库） |
| `profiles/*.json` | 作物包继承链（全局 ≺ 物种 ≺ 地块）：`base.json` + `wheat.json`/`rice.json` + `wheat_zhengzhou.json` `GXC.WHT.ZZ.v0.1` / `rice_wuhan.json` `GXC.RIC.WH.v0.1` / `wheat_hangzhou.json` / `rice_hangzhou.json`。参数、权重、阶段、阈值、动作库均带 provenance |
| `profiles/cities/*.json` | 多城通量测试包（国内 + 国际，`GXC.WHT.<缩写>.v0.1`，冬小麦示例、统一播期 10-12，仅验证实时链路/哈希链/看板，不作农事建议）；国际时区 `auto` |
| `bench/` | 多城实时连测：`run_bench.sh`（flock/单城 60s/单轮 1500s/窗口外自动停 timer）、`cities.tsv` |
| `bench/cases/` | **离线测试案例数据集**：从生产采集的真实气象缓存（5 代表城市多时区 + 郑州 raw/raw-rt + 采集库），可离线复现；用法见 `bench/cases/README.md` 与 `bench/run_cases.sh` |
| `tests/` | 验收测试（102 项）：`test_acceptance.py`（五条标准 + S0 降级 + 场景过滤 + 审计哈希链 + 确定性 + 跨语言 golden + 杭州实测 + 实时观测 + 特化模块 + A1 宋术闸门）、`test_auth_gate.py`、`test_backup.py`、`test_webhook.py`、`test_gateway.py` |
| `tools/` | `qy_gateway.py`（执行闭包网关 P0 干跑骨架）、`extract_warn_values.py`、`make_rice_profile.py`、`split_profiles.py`、`bench_summary.py` |
| `scripts/` | 一键运维：`install.sh`（安装）/ `upgrade.sh`（升级+回滚）/ `download.sh`（下载）/ `uninstall.sh`（卸载）/ `purge.sh`（彻底删除）/ `build.sh`（三平台构建）+ 统一入口 `qiyang.sh`（详见 1b/2b/2c 节） |
| `engine/db_version.py` | SQLite schema 版本接口：读取 `PRAGMA user_version`、兼容性校验（与 Rust `store::SCHEMA_VERSION` 对齐） |
| `engine/specialize/` · `rust/src/specialize.rs` | 特化模块派生层（不进哈希）：`huashu` 华术五相、`yaoliao` 药疗六象、`songshu` 宋术消亡五维、`yangzhai` 阳宅静态体检；参数 `profiles/specialize.json` |
| `engine/songshu_rev.py` · `rust/src/songshu_rev.rs` | 宋术可逆性纯函数（A1）：`evaluate_reversibility`（V/ΔV/W 临界 → RESCUE/CONTAIN/STOP），`decide()` 与 `specialize/songshu` 共用 |
| `data/raw/` | Open-Meteo 原始数据缓存（离线可复算） |

> 说明：开发工作日志、生产备份库、看板生成产物、具体站点的部署记录不随仓库发布，仅本地保留。

---

## 2b. 一键运维（安装 / 下载 / 卸载 / 删除）

四个脚本都在 `scripts/`，默认安全：破坏性操作需显式确认。

```bash
bash scripts/qiyang.sh help                     # 列出所有命令

# 一键安装：离线构建 + systemd 单元 + 定时器（保留数据）
sudo bash scripts/qiyang.sh install
sudo bash scripts/qiyang.sh install --arch arm64   # 额外交叉编译 aarch64 二进制

# 一键下载：从 GitHub Releases 拉预编译二进制 / bundle + sha256 校验
bash scripts/qiyang.sh download --tag v0.1.0 --repo ymf-vet/Xu-Qiyang-Guangxiang
bash scripts/qiyang.sh download --list            # 列出 release 资产

# 一键卸载：停服务 + 删程序（默认保留数据）
sudo bash scripts/qiyang.sh uninstall
sudo bash scripts/qiyang.sh uninstall --purge-data   # 连同数据一起删（需确认）

# 一键删除：彻底清除所有数据（默认 dry-run 只预览）
bash scripts/qiyang.sh purge                        # 仅预览，不删
bash scripts/qiyang.sh purge --execute              # 交互确认后删除
```

可用环境变量配置：`APP_DIR`（程序目录）、`DATA_DIR`（数据目录）、`BACKUP_DIR`、`SECRET_FILE`、`QY_REPO`（GitHub 仓库）、`CARGO_BIN`。脚本内不含真实 IP / 主机 / 密钥，密钥只在 `rust/deploy/qy.env.example` 留占位值。

---

## 2c. 版本升级（预留接口）

版本升级分两层，均已预留：

**运维层——一键升级**
```bash
bash scripts/qiyang.sh version                       # 查看程序版本 + 数据库 schema 版本
sudo bash scripts/qiyang.sh upgrade                  # 备份 → 安装新版 → 健康检查 → 失败自动回滚
sudo bash scripts/qiyang.sh upgrade --from-download --repo ymf-vet/Xu-Qiyang-Guangxiang --tag v0.2.0
```
升级流程：读取目标版本 → 在线备份数据库（`--backup-db` + 链校验）到 `$DATA_DIR/backups/upgrade_<时间戳>/` → 保留旧二进制 → 复用 `install.sh` 安装 → 检查 `qiyang-api` 状态 + `qy-runtime --verify-only` → 失败则从备份点自动回滚。`--no-rollback` 可禁用回滚（谨慎），`--yes` 用于无人值守。

**代码层——schema 版本接口**
- Rust `store::SCHEMA_VERSION`（当前 `1`）+ `PRAGMA user_version`：数据库打开时按版本逐步迁移（`migrate_to`），旧库（v0）自动补齐缺列，不重建历史 run；库版本高于程序时拒绝打开（防降级破坏）。
- 新增结构变更时：`SCHEMA_VERSION += 1`，在 `migrate_to` 的 `match` 中加 `N => migrate_vN(conn)` 分支即可。迁移只改结构，**不参与任何哈希链计算**，golden 不受影响。
- Python 读取接口：`python -m engine.db_version <db> [--check]`（或 `engine.db_version.read_version()` / `check_compatible()`），供工具与升级脚本做兼容性检查。
- 程序版本在 `engine/__init__.py::__version__` 与 `rust/Cargo.toml` 中维护（当前 `0.1.0`）。

---

## 3. 核心链路（已实现）

```
① 气阳输入      ② 预处理            ③ 光相校准                   ④ 决策输出
四象驱动算子     缺测率校验/时间对齐   四维感知(L/C/M/T) → GXI      Alert 0-3 → 动作库
风/雨/雷/电  →  → S0 降级            + 物候权重 → Alert          Y-S/F/W/O/E/R 单据
```

原文对应（光相 §D.3）：`E^env(t) --入单→ P(t) --K^GX→ (GXI, Alert) --归因→ A={a1..am} --调度执行→ 验证 → 闭合/升级`

---

## 4. 原文摘录（速览）

- **四象驱动算子**（气阳 §3.3）：
  - 风 `D_wind = c_trans·u·(e_s−e_a) + c_gas·u·(C_a−C_i) − c_mech·max(u−u_crit,0)²`
  - 雨 `D_rain = c_infil·P(t)·I_soil − c_waterlog·max(W_soil−W_fc,0) + c_nutri·P(t)·N_soil − c_disease·H(Φ_rain−θ_rain)·P_pathogen`
  - 雷 `D_thunder = −c_heat·H(T_air−T_crit)·(T_air−T_crit) − c_cold·H(T_crit,low−T_air)·(T_crit,low−T_air) + c_Nfix·L_lightning·δ_NOx`
  - 电 `D_electric = c_photo·PAR(t)·f_LAI + c_GDD·max(T_mean−T_base,0) − c_UV·UV_excess + c_DIF·(T_day−T_night)`
- **预警等级**（光相 §D.3.4）：`Alert = max(Alert_GXI, Alert_D, Alert_override)`，GXI 分档 ≥0.85 / 0.70–0.85 / 0.50–0.70 / <0.50 → 0/1/2/3；滞回：降级需连续 n=2 次满足 +0.02。
- **预警分位阈值**（气阳 §I.4.1）：0 正常 P75 以下；1 偏强 P75–P90；2 异常 P90–P97；3 极端 >P97；复合触发等级 +1（上限 3）；持续 2 个周期。
- **单据类型**（气阳 §H.2）：Y-S 节气单 / Y-F 预报单 / Y-W 预警单 / Y-O 作业单 / Y-E 应急单 / Y-R 复盘单；优先级 P3→P0 映射 Alert 0–3。
- **光相四维感知**（光相 §2.2）：光感知 L（PAR、光质 R/FR、光周期）、化学感知 C（VOCs、根系信号、气体）、机械感知 M（声波、振动、风荷）、物理感知 T（温度、水分、重力、接触）。

---

## 5. 与 QiyangAuto 的关系（不混代码）

- `QiyangAuto/auto_env_rs` 是**动物版**（畜牧/牛舍气阳）；本项目是**植物版**，**不复用其代码**，只**借鉴架构**（Reading 契约、derive/decide 纯函数、0–3 级、状态机、看板/SSE/webhook/飞轮形态）。
- 作为**独立引擎 / 独立 crate**，互不污染。

---

## 5b. 与喻马分（Yu Ma Fen）的关系

**喻马分**（Yu Ma Fen / YMF）是一套动物版的**形式化知识体系**（已封存），按「**体—用—治—卷**」四层组织：

- **体（母框架）**：`00-总论`（元亨疗马集现代兽医哲学体系）——**四维母框架 Φ₁–Φ₄**、数学工具与参数集群（附录 J），只给地基、不产出单据。
- **用（十六分册）**：宋术、指南、气阳、灸气、药疗、针灸、华术、拟复、饲疗、阳宅、光相、相牧、食货、管羊、兽口、宋明——每个分册配一张输出层「单」。
- **治（配置治理层）**：`18-配治`（YMFCG v0.3）——L0–L4 来源谱系、G1–G8 八关管线、机构定制与 A 级授予边界。
- **卷（集成规范）**：`17-卷宗`（v4.7.3）——把一案各单汇编为一卷，执行 V01–V30 校验闸、四态处置、跨单边规则。

**四维**：**Φ₁ 认识论**（急、变、治）· **Φ₂ 实践论**（攻、补、调）· **Φ₃ 生态论**（缓、平、养）· **Φ₄ 唯物论**（衡、算、优）。

**形态定位**（原文）：喻马分是**被调用的分析工具**、计算兽医工作流的 Skill 入场口（仅预处理阶段），**不是自主决策者**。判断权在人——不替代执业兽医的处置决定。

**徐农分**（本项目）是它的**植物版分支**：

| 维度 | 喻马分（动物版，已封存） | 徐农分（植物版，本项目） |
|---|---|---|
| 领域 | 动物 / 兽医（畜牧、诊疗） | 作物 / 农田（冬小麦、水稻等） |
| 形态 | 知识体系 + 分析工具（Skill 入场口，判断权在人） | **可独立执行的作物决策引擎**（Python + Rust 单二进制） |
| 共享理论 | 「体—用—治—卷」四层；Φ₁–Φ₄ 四维母框架；十六分册 | **沿用同一套理论框架与分册**，按作物做了参数化（物候/积温、单层土壤水平衡等） |
| 交付 | 分析输出 / 单据（不替代执业兽医处置决定） | **可直接执行决策**（灌溉/通风等农事动作），带审计闭环（哈希链+签名+时钟门控） |
| 代码关系 | — | **不复用喻马分代码**；只继承其理论框架与方法论，独立引擎 / 独立 crate |

要点：
- **理论同源、领域分工**：徐农分把喻马分的四维框架与**气阳**（Φ₁ 的微气候物理驱动）、**光相**（Φ₃ 的感知纵深轴）、华术 / 药疗 / 宋术 / 阳宅等分册"作物化"，是本项目的理论根基。`engine/specialize/` 的华术/药疗/宋术/阳宅与 `profiles/specialize.json` 即对应喻马分的分册派生。
- **工程独立**：喻马分是形式化知识体系（已封存）；徐农分是独立可运行引擎，代码/数据/部署完全独立，不相互依赖。
- **不混代码、只承理论**：与 `QiyangAuto/auto_env_rs`（动物版气阳的工程运行时）一样，本项目**只借鉴架构与理论，不复用其代码**。

---

## 6. 现状与下一步

- **现状**：v0 最小闭环 + Rust 运行时已跑通——Python 纯函数标定层 + Open-Meteo 真实数据 + 单页看板 + 102 项验收；Rust 单二进制 + chrony 时钟质量 + SQLite 哈希链 + systemd 定时 + aarch64 交叉编译。四步链路、S0 降级、场景过滤、审计哈希链、确定性、跨语言 golden、土壤单层水平衡（FAO-56 ET0）、等级合成/SLA、状态机全链/需求声明/警戒值均已落地。
- **工程闭环**：动作状态机 + 指令有效期自动过期（`--action-state` / `--expire-actions`，DRAFT→CONFIRMED→EXECUTED→CLOSED / →EXPIRED）；HMAC-SHA256 签名验签 + 执行事件幂等 + 时钟降级门控 + 水位线增量拉数 + 执行闭包网关 P0 干跑骨架。
- **下一步**：① 露地动作库待农艺复核；② 土壤水分为水平衡模型（FAO-56 ET0 + 单层根区平衡），田间实测传感器待接；③ GDD 门槛/阶段覆盖按品种标定；④ 执行闭环真实设备回执接入；⑤ 复盘单 Y-R 回写。
- **时钟口径**：植物版动作直接执行、无人确认，故障需定位到 ms。数据时间（小时级）/ 决策时间（可重放）/ 执行链时间（ms 级）三者分开；执行链用 PTP 或北斗授时 + 单调序号排序 + 双时间戳 + 哈希链审计，时钟不可信时执行类指令降级为待确认。

---

## 7. 特化模块状态

| 特化 | 维度 | 状态 | 说明 |
|---|---|---|---|
| 气阳 | Φ₁ 外部 | 已上线 | 四象驱动（核心链路） |
| 光相 | Φ₃ 内部 | 已上线 | 四维感知 GXI（核心链路） |
| 华术 | Φ₂ 外部 | 已上线 | `specialize.huashu`：五相介入结构 + 四象窗口门控 |
| 药疗 | Φ₂ 内部 | 已上线 | `specialize.yaoliao`：六象辨证 + 君臣佐使需求声明 |
| 宋术 | Φ₁ 内部 | 已上线 | `specialize.songshu`：五维消亡诊断 + 可逆性 + 证据链 |
| 阳宅 | Φ₃ 外部 | 已上线（静态体检） | `specialize.yangzhai`：6 项快照代理 + 7 项小单占位；覆盖率<75% 部分 AHI 不评级 |
| 管喻 | Φ₄ 内部 | 不接 | 采后链，独立立项（非田块引擎） |
| 农政 | Φ₄ 外部 | 不接 | 宏观治理 |

四个特化模块均在 `audit` 之后计算、挂 `result["specialize"]`，**不进 snapshot/decision/audit 哈希**（golden 四哈希不变），单模块失败隔离；参数全部在 `profiles/specialize.json`（S0 初值带 provenance）。

---

## 许可

本项目采用 **GNU Affero General Public License v3.0 only（AGPL-3.0-only，仅限第 3 版）**。

- 版权所有 (C) 2026 Mark-ymf。
- 完整条款见 [`LICENSE`](LICENSE)（AGPL-3.0 官方全文）。
- 简要含义：**允许自由使用、修改、分发**；若你修改本软件并通过网络提供服务，**必须向用户公开相应源码**；衍生作品须同样采用 AGPL-3.0；软件按"原样"提供，不附担保。
- 英文说明见 [README.en.md](README.en.md)。

### 为何采用 AGPL 而非 MIT

本项目的公式、阈值与分档口径均由上游理论（气阳 / 光相原文）逐条映射而来：`Alert = max(Alert_GXI, Alert_D)`、滞回 `n=2 + 0.02`、GXI 分档 0.85/0.70/0.50、宋术 V 阈等，数字与理论一一咬合。

- MIT 允许任何人 fork 后修改任一阈值或权重，仍以本项目之名对外提供——此时改动后的版本在理论上已不成立，**理论 → 代码 → 决策的逻辑链被破坏**，而外部难以察觉何处被动过。
- AGPL 的强 copyleft 与网络条款（第 13 条）要求**任何改动都留痕、公开并标注**，使"谁动了公式"成为可审计的事；本项目又以网络服务形态交付（`serve.py` 提供 HTTP/API/SSE），MIT / GPL 均不覆盖该场景。
- 这是一套**专业软件 / 专用工具**：能改、敢改、改得对的，只有吃透上游理论的核心人员。协议在技术上并不禁止他人修改，**它禁止的是"改了不公开"**；真正挡住乱改的是理论门槛 + 强制公开带来的审查压力这一组合。MIT 的宽松会稀释这道门槛。
- 因此本项目的优先级是**理论的完整性与可追溯性**，而非传播的广度。
