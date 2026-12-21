#!/usr/bin/env bash
# ============================================================
# 跨平台构建 · 徐农分气阳 × 光相 植物版引擎
# ------------------------------------------------------------
# 产出三个目标平台的 qy-runtime 发布二进制：
#   x86_64-linux     x86_64-unknown-linux-gnu     （x86 Linux 服务器/容器）
#   aarch64-linux    aarch64-unknown-linux-gnu    （ARM 板子/ARM64 服务器）
#   x86_64-windows   x86_64-pc-windows-msvc|gnu   （Windows 桌面）
#
# 每个 target 在「能产出它的平台」上构建：
#   - Windows 二进制：需 Windows 主机（MSVC）或 Linux + mingw-w64 gcc（→ windows-gnu）
#   - Linux / ARM 二进制：需 Linux 主机；ARM 交叉另需 aarch64 交叉 gcc + sysroot
# 全程 --offline（依赖已 vendor 在 rust/vendor/）。
#
# 用法：
#   bash scripts/build.sh                       # 自动探测本机可构建的全部 target
#   bash scripts/build.sh --target x86_64-linux # 只构建一个
#   bash scripts/build.sh --all                 # 尝试全部三个（缺工具链的目标会报错跳过）
#   bash scripts/build.sh --out dist            # 产物输出目录（默认 dist/）
#   bash scripts/build.sh --list                # 列出三平台与对应 target / 适用环境
#
# 产物命名（含版本与平台，带 .sha256 侧车）：
#   qy-runtime-<version>-<platform>(.exe)
#   e.g. qy-runtime-0.1.0-x86_64-linux / qy-runtime-0.1.0-aarch64-linux / qy-runtime-0.1.0-x86_64-windows.exe
#
# 环境变量：
#   CARGO_BIN           cargo 路径（默认 cargo）
#   AARCH64_LINKER      ARM 交叉链接器（默认 aarch64-linux-gnu-gcc）
#   AARCH64_SYSROOT     ARM 交叉 sysroot（默认 /opt/arm64-sysroot）
#   WINDOWS_GNU_CC      Linux 上构建 Windows-gnu 用的 gcc（默认 x86_64-w64-mingw32-gcc）
# ============================================================
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CARGO_BIN="${CARGO_BIN:-cargo}"
OUT="${OUT:-$ROOT/dist}"
TARGETS=()
ALL=0
LIST_ONLY=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target) shift; TARGETS+=("${1:-}") ;;
    --target=*) TARGETS+=("${1#*=}") ;;
    --all) ALL=1 ;;
    --out) shift; OUT="${1:-$OUT}" ;;
    --out=*) OUT="${1#*=}" ;;
    --list) LIST_ONLY=1 ;;
    -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
    *) echo "未知参数: $1" >&2; exit 2 ;;
  esac
  shift || true
done

plat_of() {
  case "$1" in
    x86_64-linux|linux-x86_64|x86_64-unknown-linux-gnu) echo "x86_64-linux|x86_64-unknown-linux-gnu|" ;;
    aarch64-linux|linux-aarch64|arm64|arm64-linux|aarch64-unknown-linux-gnu) echo "aarch64-linux|aarch64-unknown-linux-gnu|" ;;
    x86_64-windows|windows-x86_64|x86_64-pc-windows-msvc) echo "x86_64-windows|x86_64-pc-windows-msvc|.exe" ;;
    x86_64-windows-gnu|x86_64-pc-windows-gnu) echo "x86_64-windows|x86_64-pc-windows-gnu|.exe" ;;
    *) echo "" ;;
  esac
}

if [[ $LIST_ONLY -eq 1 ]]; then
  echo "支持的三平台（platform | rust target | 二进制后缀）："
  echo "  x86_64-linux   | x86_64-unknown-linux-gnu  | （无）  | Linux x86_64 主机（原生）或容器"
  echo "  aarch64-linux  | aarch64-unknown-linux-gnu | （无）  | Linux 主机 + aarch64 交叉 gcc/sysroot"
  echo "  x86_64-windows | x86_64-pc-windows-msvc   | .exe    | Windows 主机（MSVC）"
  echo "                 | x86_64-pc-windows-gnu    | .exe    | Linux 主机 + mingw-w64 gcc"
  exit 0
fi

[[ -x "$(command -v "$CARGO_BIN" 2>/dev/null || true)" || -x "$CARGO_BIN" ]] || { echo "找不到 cargo: $CARGO_BIN" >&2; exit 1; }

VERSION="$(grep -m1 '__version__' "$ROOT/engine/__init__.py" 2>/dev/null | sed -E 's/.*"([^"]+)".*/\1/' || true)"
if [[ -z "$VERSION" ]]; then
  VERSION="$(grep -m1 '^version' "$ROOT/rust/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/' || echo 0.0.0)"
fi
HOST_OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
HOST_ARCH="$(uname -m)"

# 无参数：探测本机可构建的 target
if [[ ${#TARGETS[@]} -eq 0 && $ALL -eq 0 ]]; then
  case "$HOST_OS" in
    linux*) TARGETS+=("x86_64-unknown-linux-gnu"); command -v aarch64-linux-gnu-gcc >/dev/null && TARGETS+=("aarch64-unknown-linux-gnu") || true ;;
    msys*|cygwin*|mingw*) TARGETS+=("x86_64-pc-windows-msvc") ;;
    darwin*) echo "macOS 非目标平台，仅列出支持的平台" ;;
  esac
fi
if [[ $ALL -eq 1 ]]; then
  TARGETS=("x86_64-unknown-linux-gnu" "aarch64-unknown-linux-gnu" "x86_64-pc-windows-msvc")
fi

mkdir -p "$OUT"
# 解析为绝对路径（后面会 cd 到 rust/，相对路径会指错地方）
OUT="$(cd "$OUT" && pwd)"
cd "$ROOT/rust"
OK=0; FAIL=0

for t in "${TARGETS[@]}"; do
  info="$(plat_of "$t")"
  [[ -n "$info" ]] || { echo "✗ 未知 target: $t" >&2; FAIL=$((FAIL+1)); continue; }
  IFS='|' read -r plat target ext <<< "$info"

  echo "== 构建 $plat（$target）=="
  extra_env=()
  # ARM 交叉
  if [[ "$target" == "aarch64-unknown-linux-gnu" && "$HOST_OS" == linux* ]]; then
    : "${AARCH64_LINKER:=aarch64-linux-gnu-gcc}"
    : "${AARCH64_SYSROOT:=/opt/arm64-sysroot}"
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$AARCH64_LINKER"
    export CFLAGS_aarch64_unknown_linux_gnu="--sysroot=$AARCH64_SYSROOT -I$AARCH64_SYSROOT/usr/include"
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=--sysroot=$AARCH64_SYSROOT -C link-arg=-L$AARCH64_SYSROOT/usr/lib64"
  fi
  # 若 windows-msvc 在 Linux 上不可用，可手动指定 windows-gnu
  if [[ "$target" == "x86_64-pc-windows-msvc" && "$HOST_OS" == linux* ]]; then
    echo "  (Linux 主机无法用 MSVC 链接 Windows；请用 x86_64-pc-windows-gnu + mingw-w64)"
    target="x86_64-pc-windows-gnu"
  fi
  if [[ "$target" == "x86_64-pc-windows-gnu" && "$HOST_OS" == linux* ]]; then
    : "${WINDOWS_GNU_CC:=x86_64-w64-mingw32-gcc}"
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$WINDOWS_GNU_CC"
  fi

  if "$CARGO_BIN" build --release --offline --target "$target"; then
    built="$ROOT/rust/target/$target/release/qy-runtime$ext"
    [[ -f "$built" ]] || built="$ROOT/rust/target/$target/release/qy-runtime"
    name="qy-runtime-$VERSION-$plat$ext"
    cp -f "$built" "$OUT/$name"
    if command -v sha256sum >/dev/null; then sha256sum "$OUT/$name" | awk -v n="$name" '{print $1"  "n}' > "$OUT/$name.sha256";
    elif command -v shasum >/dev/null; then shasum -a 256 "$OUT/$name" | awk -v n="$name" '{print $1"  "n}' > "$OUT/$name.sha256"; fi
    echo "  ✓ $OUT/$name"
    OK=$((OK+1))
  else
    echo "  ✗ 构建失败: $plat（缺对应工具链？见 --list）"; FAIL=$((FAIL+1))
  fi
done

echo
echo "完成: OK=$OK FAIL=$FAIL  输出目录: $OUT"
[[ $FAIL -eq 0 ]]
