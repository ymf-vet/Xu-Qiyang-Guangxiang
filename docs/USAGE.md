# 使用说明书 · 徐农分气阳 × 光相 植物版引擎

> 主文档：简体中文 · [English supplement](USAGE.en.md)（英文为补充译文，一切以中文为准）
>
> 面向已部署用户的日常使用指南。想了解「这是什么 / 怎么本地跑起来」请看 [README](../README.md)。
> 本手册覆盖：功能清单、看板阅读、API、Webhook 推送、日常运维与排障。

---

## 1. 功能清单

### 1.1 核心决策链路（四步纯函数，Python + Rust 双实现）
| 步骤 | 模块 | 做什么 |
|---|---|---|
| ① 气阳输入 | `drivers` | 风/雨/雷/电四象驱动算子，分位判级（P75/P90/P97）+ 阈值判级双轨 |
| ② 预处理 | `preprocess` | 缺测率校验 / 时间对齐 / FAO-56 ET0 / 单层根区水平衡 / GDD+春化 / S0 降级 |
| ③ 光相校准 | `gxi` | 四维感知（光/化学/机械/物理）→ GXI → Alert 0–3，含滞回 |
| ④ 决策输出 | `decide` | 优先级/时限、动作清单、单据链 Y-F/Y-W/Y-O/Y-E/Y-S/Y-R、宋术可逆性闸门 |

### 1.2 运行时与审计
- Rust 单二进制 `qy-runtime`：SQLite 哈希链、HMAC-SHA256 签名、幂等键、水位线增量拉数
- 时钟质量门控：时钟不可信时执行类指令自动降级（AUTO→人工确认→仅记录）
- 动作状态机 11 态 + 指令有效期自动过期（`--action-state` / `--expire-actions`）
- 跨语言 golden 对拍（Python 与 Rust 三个评估日四哈希逐位一致）

### 1.3 看板与 Web 服务
- 单页看板：四象雷达、GXI 仪表盘、动作清单、7 天走势、特化模块、动作状态机
- 普通人视角首屏：三问「要不要担心 / 为什么 / 要做什么」+ 球形分位热力图 + 龙卷风图
- HTTP API + SSE 实时流 + 动作回执 + SQLite 在线备份

### 1.4 特化模块（派生视图，不进哈希）
华术（五相）/ 药疗（六象辨证）/ 宋术（五维消亡 + 可逆性）/ 阳宅（静态体检）。

### 1.5 运维
一键安装 / 升级（带回滚）/ 下载 / 卸载 / 彻底删除；版本升级接口（schema 版本 + 迁移钩子）。

---

## 2. 看板怎么看

浏览器打开看板（默认 `http://<主机>:8088/`）：

1. **首屏三问**：「要不要担心」看顶部的 Alert 等级与一句话结论；「为什么」看四象雷达与球形分位热力图；「要做什么」看动作清单。
2. **四象雷达**：风/雨/雷/电四个方向的驱动强弱，哪一象突出就是当天主导压力源。
3. **GXI 仪表盘 + 通道**：综合生长指数与四维感知（光/化学/机械/物理）各通道健康度。
4. **动作清单**：每条动作带优先级（P3→P0）、响应时限、确认方式、对应单据号。
5. **7 天走势**：GXI 与 Alert 的最近轨迹，看趋势方向。
6. **特化模块**：华术 / 药疗 / 宋术 / 阳宅四张卡片，是派生视图，不影响核心决策哈希。
7. **动作状态机**：动作的 11 态流转与执行回执。
8. **情景回放**：`/runs/<日期>/` 可回看历史某天的评估页。

> Alert 等级：0 正常、1 偏强、2 异常、3 极端；优先级对应 P3/P2/P1/P0，响应时限对应周期/24h/4h/1h。

---

## 3. API 怎么设置

### 3.1 启动服务
```bash
python -m engine.serve \
  --out /var/lib/qiyang-runtime/out \
  --db  /var/lib/qiyang-runtime/qy.sqlite \
  --runtime /opt/qiyang-runtime/bin/qy-runtime \
  --host 0.0.0.0 --port 8088 \
  --auth user:pass \            # 可选 Basic 认证（外网暴露务必设置）
  --key  $QY_SIGN_KEY           # 可选：推进动作/追加执行事件时传给 --sign-key
```
也可用 systemd（`rust/deploy/qiyang-api.service`，读 `/etc/qiyang/qy.env`）。

### 3.2 接口清单
| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/` | 最新看板 |
| GET | `/runs/<date>/...` | 按评估日回放 |
| GET | `/api/health` | 健康检查 |
| GET | `/api/runs?limit=100` | 历史 run 列表 |
| GET | `/api/run/<id\|date>` | 某个 run 的完整 result.json |
| GET | `/api/action-states?run_id=N` | 某 run 的动作状态（含 DRAFT） |
| GET | `/api/receipts` | 执行回执（CMD_ACK / ACTUATOR_ON/OFF / RECEIPT） |
| GET | `/api/backup` | 在线备份元信息（含链校验）；`?download=1` 下载 .sqlite |
| GET | `/api/stream` | SSE 实时事件流 |
| POST | `/api/action` | 推进动作状态（CONFIRMED / EXECUTED / CLOSED / EXPIRED） |
| POST | `/api/exec` | 追加执行链事件（ACTUATOR_ON/OFF、CMD_ACK、CMD_ISSUED、RECEIPT） |

### 3.3 认证
用 `--auth user:pass` 开启 Basic 认证（也读环境变量 `QY_AUTH`）。开启后所有请求需带 `Authorization: Basic ...`；未配置则开放（仅建议内网/本机）。
```bash
curl -u user:pass http://HOST:8088/api/health
```

### 3.4 POST 示例
推进动作状态：
```bash
curl -u user:pass -X POST http://HOST:8088/api/action \
  -H 'Content-Type: application/json' \
  -d '{"run_id":4,"action_code":"GX-ACT-L01","action":"CONFIRMED","idem_key":"conf-1"}'
```
追加执行事件（时钟门控 + 幂等 + 签名在 Rust 侧）：
```bash
curl -u user:pass -X POST http://HOST:8088/api/exec \
  -H 'Content-Type: application/json' \
  -d '{"run_id":4,"type":"ACTUATOR_ON","cmd":"OPEN_VALVE","order_id":"QY-Y-E-410-20260603-001","idem_key":"act-1"}'
```
> `mode: "record-only"` 时，即使时钟 OK 也会拒绝 ACTUATOR_* 并转写 RECEIPT（干跑/演练）。

### 3.5 SSE 实时流
```bash
curl -N http://HOST:8088/api/stream
```
浏览器端用 `EventSource('/api/stream')`，服务端轮询 events 表推送新事件。

---

## 4. Webhook 推送怎么设置

### 4.1 启用
在 `serve.py` 启动参数或环境变量里配置（二者皆可）：
```bash
# 环境变量（推荐，写进 /etc/qiyang/qy.env）
QY_WEBHOOK_URL=http://your-receiver/hook
QY_WEBHOOK_SECRET=<64位十六进制密钥>
QY_WEBHOOK_POLL_S=5          # 可选，轮询间隔秒
```
```bash
python -m engine.serve ... --webhook-url http://your-receiver/hook --webhook-secret SECRET --webhook-poll 5
```

### 4.2 推送什么、何时推
后台线程轮询 `events` 表新增事件，过滤后 POST：
- **Alert ≥ 2 的 DECISION** 事件
- **执行/状态机事件**（CMD_ACK、ACTUATOR_ON/OFF、RECEIPT 等）

启动时以当前最大 rowid 为游标，**不回放历史**；失败重试 2 次（退避 1s/2s），不抛异常。

### 4.3 请求格式与验签
- `Content-Type: application/json; charset=utf-8`
- 头 `X-QY-Event`: 事件类型
- 头 `X-QY-Signature`: `sha256=<HMAC-SHA256(secret, body) 十六进制>`

接收端验签（Python 示例）：
```python
import hmac, hashlib
def verify(secret: str, raw_body: bytes, sig_header: str) -> bool:
    expect = "sha256=" + hmac.new(secret.encode(), raw_body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expect, sig_header)
```
> 必须用**原始请求体字节**计算，不要反序列化后重新序列化。

### 4.4 本地接收器（自带）
仓库带 `tools/qy_webhook_sink.py`，可作最小接收端：
```bash
python tools/qy_webhook_sink.py --host 127.0.0.1 --port 8089 --secret SECRET --log webhook_sink.jsonl
```
它校验 HMAC 后把事件落 JSONL，便于联调。

---

## 5. 日常运维

```bash
bash scripts/qiyang.sh version          # 程序版本 + 数据库 schema 版本
bash scripts/qiyang.sh upgrade          # 升级（备份→安装→健康检查→失败回滚）
bash scripts/build.sh --list            # 三平台（ARM / x86 Windows / x86 Linux）构建目标
bash scripts/build.sh --target x86_64-linux   # 构建单个平台产物（带 sha256，输出 dist/）
bash scripts/qiyang.sh install          # 安装（离线构建 + systemd + 定时器）
bash scripts/qiyang.sh uninstall        # 卸载程序（默认保留数据）
bash scripts/qiyang.sh purge            # 彻底删除数据（默认 dry-run）

systemctl start qiyang-runtime.service # 手动触发一次评估
systemctl list-timers 'qiyang-*'        # 查看定时器
/opt/qiyang-runtime/bin/qy-runtime --verify-only --db /var/lib/qiyang-runtime/qy.sqlite  # 校验哈希链
curl -u user:pass http://HOST:8088/api/backup   # 备份元信息（含链校验）
```

---

## 6. 常见问题与排障

**看板打不开 / 401**
- 401：服务开了 `--auth`，请求要带 `-u user:pass` 或浏览器弹窗登录。
- 打不开：确认 `qiyang-api.service` 在跑（`systemctl status qiyang-api`），端口是否监听（`ss -lntp | grep 8088`），防火墙是否放行。

**评估没更新**
- 看定时器：`systemctl list-timers 'qiyang-*'`；手动触发：`systemctl start qiyang-runtime.service`。
- 拉数失败：Open-Meteo 依赖联网，检查出网；离线用 `--offline` 走本地缓存 `data/raw/`。

**链校验失败**
- `qy-runtime --verify-only --db <库>` 会逐 run 报出问题；确认是否被外部程序改过库。
- 签名相关的库要确保校验口径一致（Python `engine/backup.py` 与 Rust `store` 已对齐）。

**webhook 没收到**
- 确认 `QY_WEBHOOK_URL` 已设且服务重启；接收端验签是否用原始 body；查看接收端日志。

**升级后行为异常**
- 升级脚本失败会自动回滚到 `$DATA_DIR/backups/upgrade_<时间戳>/`；手工回滚把备份二进制与 `qy.sqlite` 拷回重启即可。
- 库版本高于程序会拒绝打开——升级程序而不是降级库。

**时钟不可信时动作不执行**
- 这是设计行为：时钟质量非 OK 时执行类指令降级为仅记录。检查 chrony/PTP 授时。

---

## 7. 传感器接入（暂缓，仅作参考）

> 当前数据来源是 Open-Meteo 在线气象，**没有本地传感器入口**。引擎不做设备驱动（不内嵌 Modbus/MQTT、不碰 `/dev`），接线须在**网关层**做、不动引擎内核。

预留拓扑与下一步见 `06_执行闭环网关方案.md`：网关采集传感器 → 整理成 bundle 字段 → `--bundle` 送入评估；执行后经 `POST /api/exec` 写回 `ACTUATOR_ON/OFF`、`CMD_ACK`、`RECEIPT`。已有 P0 干跑骨架 `tools/qy_gateway.py`（默认 `--mode record-only`）。
