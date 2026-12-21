"""徐农分特化模块接入层（2026-12-18）：高内聚低耦合的派生视图。

- 纯函数：只读当天 result（snapshot/drivers/gxi/decision/profile）+ 自带参数库，
  不依赖时钟、IO、网络；输出挂到 `result["specialize"]`，**不进入** snapshot/decision 哈希
  （golden 四哈希不变；event payload 也不写它，审计链不变）。
- 模块：
  - `huashu`  — 华术（Φ₂ 外部）：五相介入结构（虎/鹿/熊/猿/鹤）→ 每条动作的介入相/节奏/路径/窗口
  - `yaoliao` — 药疗（Φ₂ 内部）：六象辨证（寒/热/虚/实/表/里）→ 君臣佐使需求声明骨架 + 配伍提示
  - `songshu`  — 宋术（Φ₁ 内部）：消亡五维诊断（D/M/T/I/W）→ 可逆性/止损判断 + 证据链置信度
  - `yangzhai` — 阳宅（Φ₃ 外部）：农业环境设计体检（AHI 四维；6 项代理 + 10 项小单待录入；部分 AHI 不评级）
- 参数全部来自 `profiles/base.json` 的 `specialize` 段（可由作物包覆盖），带 provenance。
"""
from .run import build_specialize  # noqa: F401
