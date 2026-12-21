# 使用说明书 · 徐农分气阳 × 光相 植物版引擎

> 面向已部署用户的日常使用指南。想了解「这是什么 / 怎么本地跑起来」请看 [README](../README.md)。
> 本手册覆盖：功能清单、API 设置、Webhook 推送设置、传感器接入。

---

## 1. 现在有哪些功能

### 1.1 核心决策链路（四步纯函数，Python + Rust 双实现）
| 步骤 | 模块 | 做什么 |
|---|---|---|
| ① 气阳输入 | `drivers` | 风/雨/雷/电四象驱动算子，配分位判级（P75/P90/P97）+ 阈值判级双轨 |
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

## 2. API 怎么设置

### 2.1 启动服务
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

### 2.2 接口清单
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

### 2.3 认证
用 `--auth user:pass` 开启 Basic 认证（也读环境变量 `QY_AUTH`）。开启后所有请求需带 `Authorization: Basic ...`；未配置则开放（仅建议内网/本机）。

```bash
curl -u user:pass http://HOST:8088/api/health
```

### 2.4 POST 示例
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

### 2.5 SSE 实时流
```bash
curl -N http://HOST:8088/api/stream
```
浏览器端用 `EventSource('/api/stream')`，服务端轮询 events 表推送新事件。

---

## 3. Webhook 推送怎么设置

### 3.1 启用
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

### 3.2 推送什么、何时推
后台线程轮询 `events` 表新增事件，过滤后 POST：
- **Alert ≥ 2 的 DECISION** 事件
- **执行/状态机事件**（CMD_ACK、ACTUATOR_ON/OFF、RECEIPT 等）

启动时以当前最大 rowid 为游标，**不回放历史**；失败重试 2 次（退避 1s/2s），不抛异常。

### 3.3 请求格式与验签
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

### 3.4 本地接收器（自带）
仓库带 `tools/qy_webhook_sink.py`，可作最小接收端：
```bash
python tools/qy_webhook_sink.py --host 127.0.0.1 --port 8089 --secret SECRET --log webhook_sink.jsonl
```
它校验 HMAC 后把事件落 JSONL，便于联调。

---

## 4. 传感器怎么接

### 4.1 现状（重要）
**当前数据来源是 Open-Meteo 在线气象，不是本地传感器。** 引擎本身**不做设备驱动**：`qy-runtime` 保持纯确定性内核 + SQLite 事件链，不内嵌 Modbus/MQTT，不直接碰 `/dev`（见 `06_执行闭环网关方案.md` §1）。所以今天**没有**“把传感器读数灌进引擎”的现成入口。

### 4.2 已预留的接线拓扑
```
qy-runtime (板子/服务器)      qy-gateway (执行代理)           现场设备
  ├─ 评估 → decision.actions   ├─ 轮询 /api/action-states     ├─ 继电器/接触器 → 泵/阀/风机/卷帘
  ├─ SQLite 事件链（唯一事实源）├─ 白名单/联锁/限幅/超时       ├─ Modbus-RTU (485, ttyS0/S1)
  └─ serve.py HTTP/API/SSE     └─ 执行→写 ACTUATOR_ON/OFF     ├─ I2C 传感器
                               └─ 回执→写 CMD_ACK/RECEIPT     └─ GPIO 干接点
```
- 网关 ↔ 引擎走本机 HTTP（`127.0.0.1:8088`），不新开端口、不引入 broker。
- **唯一事实源是 SQLite `events` 表**；网关不保存业务状态，重启后从 `/api/action-states` 重建。
- 执行闭环网关 P0 干跑骨架已实现（`tools/qy_gateway.py`）：轮询 CONFIRMED 动作 → 推进状态 → 写执行事件；默认 `--mode record-only`（不碰硬件），`--mode auto` 仅在时钟 OK 且动作白名单内放行。

### 4.3 接入传感器需要补什么（尚未实现）
按设计，接入分两条路径，都要在**网关层**做，**不改引擎内核**：

**A. 环境数据源（把实测气象/土壤读数喂给评估）**
1. 网关采集传感器（Modbus/I2C/GPIO 读温度、湿度、雨量、PAR、土壤含水等）。
2. 按引擎现有 bundle/快照字段格式整理成 `bundle` JSON（字段见 `rust/data/bundle_*.json`）。
3. 走 `qy-runtime --bundle <file>` 离线评估，或扩展一个 ingestion 入口把实时读数写进 `--cache-dir`/bundle。
> 目前缺的就是「传感器读数 → bundle 字段映射」这一层适配器。

**B. 执行器回执（把“做了没有”写回事件链）**
- 网关执行动作后，调 `POST /api/exec` 写 `ACTUATOR_ON/OFF`、`CMD_ACK`、`RECEIPT`。
- 这些事件带幂等键；时钟质量不 OK 时引擎门控自动降级为仅记录。

### 4.4 建议的落地顺序
1. 先跑通 `tools/qy_gateway.py --mode record-only` 联调（不碰硬件，验证事件链闭环）。
2. 接一路传感器数据 → 适配成 bundle → 对比 Open-Meteo 结果。
3. 再接继电器执行 + 真实回执，逐步把 `record-only` 切到 `auto`（白名单 + 时钟 OK 前提）。
4. 剂量下发类（`input_declaration` 农药/肥料）永远只出需求声明，不接执行器。

> 设计边界详见 `06_执行闭环网关方案.md`；当前进度见 `99_工作日志.md`。

---

## 5. 日常运维速查

```bash
bash scripts/qiyang.sh version          # 程序版本 + 数据库 schema 版本
sudo bash scripts/qiyang.sh upgrade     # 升级（备份→安装→健康检查→失败回滚）
systemctl start qiyang-runtime.service # 手动触发一次评估
/opt/qiyang-runtime/bin/qy-runtime --verify-only --db /var/lib/qiyang-runtime/qy.sqlite  # 校验哈希链
curl -u user:pass http://HOST:8088/api/backup   # 备份元信息（含链校验）
```
