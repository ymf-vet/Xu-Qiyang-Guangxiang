# -*- coding: utf-8 -*-
"""从总纲 G 节（徐农分.md 附录 G）批量抽取「警戒值」列 → profiles 的 warn_lo / warn_hi（2026-12-17，§7-3 参数标定）。

用法：python tools/extract_warn_values.py <徐农分.md> <输出 json>
输出：{"species": {"水稻": [{"param": "...", "normal": "...", "critical": "...", "warn_raw": "...", "warn_lo": -1.5, "warn_hi": null}, ...], ...}}
解析规则：
- 章节标题 `### G.x.y 名称（拉丁学名）` 起一个物种块；
- 表行 7 列：维度 | 参数名称 | 正常范围 | 临界值 | 警戒值 | 权重 | 数学表达；维度单元格为 `**Φ₁** ...` 或 `|`（续行）；
- 警戒值列取数字：`< x` → warn_lo=x；`> x` → warn_hi=x；`< a 或 > b` → 两侧；`—` → 无。
"""
import io
import json
import re
import sys

SEC_RE = re.compile(r"^### (G\.\d+\.\d+)\s+(.+?)（")
NUM = r"(-?\d+(?:\.\d+)?)"


def parse_warn(cell):
    """'< 1.5' → (-1.5, None)；'> 25' → (None, 25)；'< 1 或 > 9' → (-1, 9)；'—' → (None, None)"""
    if not cell or cell.strip() in ("—", "-", ""):
        return None, None
    lo = hi = None
    m = re.search(r"<\s*" + NUM, cell)
    if m:
        lo = float(m.group(1))
        lo = -lo if lo > 0 else lo  # 统一为"低于 x"的负号表达（下游按 lo 比较）
    m = re.search(r">\s*" + NUM, cell)
    if m:
        hi = float(m.group(1))
    return lo, hi


def extract(path):
    s = io.open(path, encoding="utf-8").read()
    out = {}
    secs = [(m.start(), m.group(1), m.group(0)) for m in re.finditer(r"^### (G\.\d+\.\d+)\s+.*$", s, re.M)]
    for idx, (pos, gid, title) in enumerate(secs):
        end = secs[idx + 1][0] if idx + 1 < len(secs) else len(s)
        blk = s[pos:end]
        name = re.match(r"^### G\.\d+\.\d+\s+(.+?)(?:（|$)", blk.splitlines()[0], re.M)
        name = name.group(1).strip() if name else title
        rows = []
        for line in blk.splitlines():
            if not line.strip().startswith("|"):
                continue
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if len(cells) < 6:
                continue
            if set(cells[0]) <= set("-: "):
                continue
            if cells[0].startswith("维度"):
                continue
            warn_raw = cells[4] if len(cells) > 4 else ""
            lo, hi = parse_warn(warn_raw)
            if lo is None and hi is None:
                continue
            rows.append({
                "param": cells[1], "normal": cells[2], "critical": cells[3],
                "warn_raw": warn_raw, "warn_lo": lo, "warn_hi": hi,
            })
        if rows:
            out[name] = rows
    return out


if __name__ == "__main__":
    src = sys.argv[1]
    dst = sys.argv[2]
    data = extract(src)
    with io.open(dst, "w", encoding="utf-8") as f:
        json.dump({"species": data, "n_species": len(data),
                   "n_rows": sum(len(v) for v in data.values()),
                   "source": "徐农分.md 附录 G 参数表「警戒值」列"}, f, ensure_ascii=False, indent=1)
    print("species", len(data), "rows", sum(len(v) for v in data.values()))
