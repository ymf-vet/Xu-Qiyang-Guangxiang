#!/usr/bin/env bash
# ============================================================
# 离线测试案例回归 · bench/run_cases.sh
# ------------------------------------------------------------
# 用 bench/cases/ 里采集的真实气象缓存，离线复现多站点/多时区评估：
#   5 个代表城市（北京/伦敦/法兰克福/加尔各答/惠灵顿）+ 郑州主实例，
#   并校验 beijing.sqlite 的哈希链。
# 全程不联网（只读本地 cache），产物写到临时目录。
#
# 用法：bash bench/run_cases.sh
# 依赖：先构建 qy-runtime（cargo build --offline 或 cargo build --release --offline）
# ============================================================
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/rust/target/debug/qy-runtime"
[[ -x "$BIN" ]] || BIN="$ROOT/rust/target/release/qy-runtime"
[[ -x "$BIN" ]] || { echo "找不到 qy-runtime，请先 cargo build --offline --manifest-path rust/Cargo.toml"; exit 1; }

CASES="$ROOT/bench/cases"
TMP="$(mktemp -d)"
cleanup() { [[ -d "$TMP" ]] && rm -rf "$TMP" 2>/dev/null || true; }
trap cleanup EXIT
DATE="2026-12-21"
PASS=0; FAIL=0

run_city() {
  local name="$1" profile="$2" cache="$3"
  local db="$TMP/$name.sqlite" out="$TMP/$name.out"
  if "$BIN" --profile "$ROOT/profiles/$profile" --fetch --realtime --no-watermark \
        --date "$DATE" --days 7 --clock system --verify \
        --cache-dir "$cache" --db "$db" --out "$out" >/dev/null 2>&1; then
    local alert
    alert=$("$BIN" --verify-only --db "$db" >/dev/null 2>&1 && echo ok || echo fail)
    echo "  ✓ $name  (verify=$alert)"
    PASS=$((PASS+1))
  else
    echo "  ✗ $name 运行失败"
    FAIL=$((FAIL+1))
  fi
}

echo "== 代表城市（多时区）=="
for c in beijing london frankfurt kolkata wellington; do
  run_city "$c" "cities/$c.json" "$CASES/cities/$c"
done

echo "== 郑州主实例 =="
run_city "zhengzhou-raw" "wheat_zhengzhou.json" "$CASES/zhengzhou/raw"
run_city "zhengzhou-raw-rt" "wheat_zhengzhou.json" "$CASES/zhengzhou/raw-rt"

echo "== 哈希链校验样例 =="
if "$BIN" --verify-only --db "$CASES/db/beijing.sqlite" >/dev/null 2>&1; then
  echo "  ✓ beijing.sqlite 链校验通过"; PASS=$((PASS+1))
else
  echo "  ✗ beijing.sqlite 链校验失败"; FAIL=$((FAIL+1))
fi

echo
echo "结果: PASS=$PASS FAIL=$FAIL"
[[ $FAIL -eq 0 ]]
