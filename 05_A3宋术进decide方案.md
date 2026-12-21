# 05 · 宋术可逆性接入 `decide`：方案稿与 A1 实施记录（2026-12-19 起草，2026-12-21 A1 已落地）

> 状态：**A1 全量接入已实现（2026-12-21，见 03 §33：decide 先算宋术可逆性，CONTAIN 停止增量投入、STOP 仅归档，decision.reversibility 进哈希，golden 已重冻结）；此前 A3 影子版（2026-12-20，§29）已被 A1 取代**。目标：把宋术的 `reversibility`（`RESCUE 全力抢救 / CONTAIN 局部止损 / STOP 放弃改种`）从"派生视图里的一个字段"变成"影响决策输出的一个输入"。**会改 `decision_hash` 与 golden**，所以先写方案不动手。

---

## 1. 现在的问题（为什么值得做）

- 宋术 `specialize.songshu` 已经算出 `reversibility`，但它是在 `record_audit()` **之后**才算的（派生视图，不改哈希）。
- `decide()` 现在只认 Alert 0–3：Alert 3 一律 `P0 / ≤1h / 必须人工确认 / Y-E 应急单 / 同一套动作`。
- 但宋术的意义恰恰是区分"**Alert 3 里哪些还能救（RESCUE）、哪些只能止损（CONTAIN）、哪些该放弃改种（STOP）**"——三者的动作清单、单据、验收标准应该不同。现在没区分。
- 实测（2026-12-19 线上）：杭州 12-18（V 0.496，局部止损）、郑州 06-03（V 0.748，局部止损）、郑州 05-17（V 0.994，全力抢救）、06-03 若按 0.20 阈值触发 STOP 的条件是 `V<0.20 且 ΔV<0`（近 7 天没有出现，属罕见路径）。

---

## 2. 语义边界（先定清楚，避免越界）

| 可逆性 | 判据（现有 `songshu.py` 口径） | 决策语义 |
|---|---|---|
| **RESCUE 全力抢救** | 非 STOP 且非 CONTAIN | 维持现有 Alert 决策（动作/单据不变），Y-E/Y-O 单上补 `songshu` 字段作依据 |
| **CONTAIN 局部止损** | `V < V_rescue(0.35)` 或（`W 达临界` 且 `Alert 3`） | Alert 3 时：动作从"全面抢救"收窄为"止损动作集"（清沟/排水/遮阳/暂停施肥等保守动作），**禁止追加高风险投入**（叶子面喷施 C05、灌水 T08 降级为可选或抑制），Y-E 单加"止损"标记与回验窗口 |
| **STOP 放弃/改种** | `V < V_crit(0.20)` 且 7 天 ΔV<0（死亡判定条件 §2 定义2.2） | **不再下发 P0 抢救动作**（保留安全收尾：排水/清园）；Y-E 单改为"改种/清园"单；`alert` 仍按 Alert 3 记（不篡改等级），另加 `decision.reversibility` 字段 |

**重要：** 可逆性是"**动作集合与单据的闸门**"，**不改变** Alert 等级的语义（Alert 仍是四象/GXI 的客观分档）；只有"动作清单 / 单据内容 / 是否停止投入"变。

---

## 3. 改动点（按文件）

### 3.1 计算顺序（核心改动）

现在：`decide()` → `record_audit()` → `build_specialize()`。
需要：**先算宋术（或至少算 V/可逆性）→ 再 `decide()`**。

两种实现路径，建议 **A**：

- **路径 A（推荐，改动小）**：把"V + 可逆性"这 2 个字段从 `specialize/songshu.py` 提前，抽成独立纯函数 `songshu.evaluate_reversibility(gxi, window)`（只依赖 GXI 值与 7 天窗口，不依赖 decision），`decide()` 在 `build_actions()` 前调用它拿到 `rev`；`specialize.songshu` 仍全量算（复用同一函数），二者结果永远一致。
- 路径 B：把宋术整块移到 `decide()` 前，`decide()` 接收 `songshu` 结果入参 —— 更"正"，但 Rust/Python 两端口径都动、改动面大，且宋术里的 D/M/T/I/W 展示字段与 decide 无关，犯不着。

### 3.2 `engine/decide.py`（Rust `rust/src/decide.rs` 同构改）

1. `build_actions(...)` 增加入参 `reversibility: str = "RESCUE"`：
   - `CONTAIN`：对候选动作做**止损过滤**——动作库 `action_library` 里给动作加一个可选字段 `stop_loss_ok: true/false`（或复用 `channel`/`target` 规则：`T08 喷灌降温`、`C05 叶面喷施`、`M01` 等"增量投入型"在 CONTAIN 下抑制，记入 `suppressed[]` 并注 `reason: "宋术可逆性=局部止损：停止增量投入"`）；
   - `STOP`：只保留"安全收尾"动作（`T06 清沟排水`、`L03 冠层管理` 等 `kind=field & channel=T/L`），其余全部抑制；`routine` 加一条 `{"code":"SONGSHU-STOP","name":"宋术判定不可逆：停止抢救，转清园/改种","note":"V<V_crit 且 7 天 ΔV<0"}`。
2. `build_orders(...)` 增加入参 `reversibility`：
   - `CONTAIN`：Y-E `trigger` 末追加 `；宋术：局部止损（只做止损动作，停止增量投入）`；
   - `STOP`：Y-E `trigger` 改 `；宋术：不可逆→改种/清园单`，`actions` 只列安全收尾码；`priority/response_h` 可降一档（P0→P1/≤4h），**confirm 仍必须人工确认**（不自动执行）。
3. `decision` 输出新增（只加字段，不改旧字段语义）：
   ```json
   "reversibility": {"code": "CONTAIN", "cn": "局部止损", "V": 0.748, "delta": -0.114, "source": "songshu"}
   ```
   —— 该字段进入 `decision_hash`（既然它影响动作，就必须被哈希锚定，这是正确性要求，不是副作用）。

### 3.3 不变式（必须守住）

- **Alert 分档不变**：`alert = max(Alert_GXI, Alert_QiYang, Alert_override)` 的算法与阈值不动；四象驱动、GXI、物候都不动。
- **snapshot_hash / profile_hash 不变**：宋术只读 snapshot/gxi/window，不往 snapshot 写东西。
- **事件链结构不变**：仍是 DECISION + ORDER_ISSUED…，只是 DECISION payload 里多 `reversibility` 字段（可选：只在非 RESCUE 时加，减少无意义 diff）。
- **两个端必须同构**：`rust/src/decide.rs` 同步改，`tests/test_acceptance.py::TestGoldenCrossRuntime` 与 `rust/tests/golden.rs` 的 golden 四哈希需重新冻结。

---

## 4. 对 golden 的影响（这是 A3 的代价，必须讲清）

| 评估日 | 现在 Alert | 宋术可逆性（实测） | 改后决策是否变 |
|---|---|---|---|
| 2026-12-16（郑州，Alert 0） | 0 | RESCUE | **不变**（RESCUE 走原路径；decision 不加字段或加 `RESCUE` 常量 → 若加则 decision_hash 变、动作不变） |
| 2026-05-17（郑州，Alert 2） | 2 | RESCUE（V 0.994） | 若 decision 加 `reversibility` 字段 → **decision_hash/head_hash 变**，动作/单据不变 |
| 2026-06-03（郑州，Alert 3） | 3 | **CONTAIN**（V 0.748；W 达临界 + Alert 3） | 若 CONTAIN 触发止损过滤 → **动作清单变（如 C05 被抑制）、decision_hash/head_hash 变** |

两种"最小改法"供选：

- **方案 A1（推荐：全量接入）**：三例 golden 四哈希重新算一遍并冻结（profile/snapshot 不变，decision/head 变）；验收测试期望值同步更新；文档写明"2026-12-19 起 golden 为 v1.1（含宋术闸门）"。**这是诚实做法**：行为真变了，哈希就该变。
- **方案 A2（保守：只加字段不改动作）**：`decision` 加 `reversibility` 字段（哈希变），但动作/单据先不动（CONTAIN/STOP 只打标签）。风险：标了"局部止损"却还下发全部抢救动作，自相矛盾，不建议。
- **方案 A3（零哈希变动的"影子版"）**：`decide()` 不读宋术，只把 `specialize.songshu.reversibility` 在**看板上**对 Alert 3 单据做"建议标注"（不改 decision/action）。**这个可以立刻做、不破 golden**，但宋术仍不是 decide 的输入——只是"展示层提示"。

> 我的建议：如果只是想让看板"说得通"，选 **A3**（零风险、当天可做、不动 golden）；如果要让宋术真正影响动作清单（这才是"进 decide"），选 **A1**，并接受 golden 重冻结（评审点）。

---

## 5. 评审清单（需你拍板的 4 个问题）

1. **CONTAIN 的止损动作集**：哪些动作在 CONTAIN 下抑制？（初始提案：抑制 `T08 喷灌降温`、`C05 叶面喷施`、`M01`、所有 `kind=input_declaration` 的新增投入声明；保留 `T06 清沟排水`、`C03 根际增氧`、`L03 冠层管理`、`T07 镇压保墒`）
2. **STOP 的收尾动作集**：只留 `T06/C03/L03` 还是全清？`priority` 是否降档（P0→P1）？`confirm` 是否仍"必须人工确认"（我建议：**必须**，STOP 是不可逆决定，绝不自动）。
3. **`reversibility` 字段是否写进 `decision`**（进 decision_hash）？还是放 `specialize` 并在看板标注即可（A3 影子版）？
4. **V/可逆性阈值是否先农艺复核**：`V_rescue 0.35 / V_crit 0.20 / GXI→V 锚点` 是 S0 初值；如果先改阈值再冻结 golden，可少返工一次。

---

## 6. 工作量与风险（若走 A1）

- 代码：Python `decide.py`（build_actions 过滤 + build_orders + decision 字段）+ Rust `decide.rs` 同构（约 60–80 行改动）；`specialize/songshu.py` 抽 `evaluate_reversibility`（两端口径共享）。
- 测试：两处 golden 重新冻结 + 新增 3 项（CONTAIN/STOP 动作过滤、Alert 0 不受影响、RESCUE 原路径不变）。
- 风险：**低-中**。只读、确定性；风险集中在"止损动作集"的农艺合理性；回滚 = revert decide 改动 + 恢复 golden 常量即可。
- 不建议做的：让宋术改 Alert 等级、或让 STOP 自动执行——那会动 `alert` 语义或自动决策边界，超出授权范围。

---

## 7. 一句话结论

- **零风险先做**：**A3 影子版**——看板对 Alert 3 的 Y-E 单加一行"宋术建议：局部止损（停止增量投入）"的标注，不动 decide/不动 golden。半天可完成。
- **真正"进 decide"**：**A1**，需你先答 §5 的 4 个问题 + 接受 golden 重新冻结。
- 我的建议顺序：先 A3 上线（立刻有用），等你答完 §5 再做 A1。
