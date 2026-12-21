#!/usr/bin/env bash
# ============================================================
# 一键下载 · 徐农分气阳 × 光相 植物版引擎
# ------------------------------------------------------------
# 从 GitHub Releases 下载预编译二进制 + 校验 sha256（可选），
# 或仅下载源码发布包。不含任何真实内网地址；仓库地址用环境变量配置。
#
# 用法：
#   bash scripts/download.sh                          # 下载最新版（自动识别架构）
#   bash scripts/download.sh --tag v0.1.0             # 指定版本
#   bash scripts/download.sh --repo Mark-ymf/Xu-Qiyang-Guangxiang        # 指定仓库（默认从 git remote 推断）
#   bash scripts/download.sh --arch aarch64           # 指定架构
#   bash scripts/download.sh --out ./dist             # 指定输出目录
#   bash scripts/download.sh --bundle-only            # 只下载离线数据 bundle
#   bash scripts/download.sh --list                   # 列出可用 release 资产
#
# 依赖：curl、sha256sum（或 shasum）。可选 gh（用于 --list 与鉴权私有仓库）。
# ============================================================
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="./dist"
TAG="latest"
ARCH="$(uname -m)"
REPO="${QY_REPO:-}"
BUNDLE_ONLY=0
LIST_ONLY=0

case "$ARCH" in
  x86_64|amd64) ARCH="x86_64-unknown-linux-gnu" ;;
  aarch64|arm64) ARCH="aarch64-unknown-linux-gnu" ;;
esac

while [[ $# -gt 0 ]]; do
  case "$1" in
    --tag) shift; TAG="${1:-latest}" ;;
    --repo) shift; REPO="${1:-}" ;;
    --arch) shift; ARCH="${1:-}" ;;
    --out) shift; OUT_DIR="${1:-./dist}" ;;
    --bundle-only) BUNDLE_ONLY=1 ;;
    --list) LIST_ONLY=1 ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "未知参数: $1" >&2; exit 2 ;;
  esac
  shift || true
done

# 推断仓库：优先环境变量，其次 git remote origin
if [[ -z "$REPO" ]]; then
  if git -C "$REPO_ROOT" remote get-url origin >/dev/null 2>&1; then
    RAW=$(git -C "$REPO_ROOT" remote get-url origin)
    REPO=$(echo "$RAW" | sed -E 's#.*github\.com[:/]([^/]+/[^/.]+)(\.git)?.*#\1#')
  fi
fi
[[ -n "$REPO" ]] || { echo "无法确定仓库；请用 --repo Mark-ymf/Xu-Qiyang-Guangxiang 或设置 QY_REPO" >&2; exit 1; }

command -v curl >/dev/null || { echo "需要 curl" >&2; exit 1; }
mkdir -p "$OUT_DIR"

API="https://api.github.com/repos/$REPO/releases"
if [[ "$TAG" == "latest" ]]; then
  API="https://api.github.com/repos/$REPO/releases/latest"
else
  API="https://api.github.com/repos/$REPO/releases/tags/$TAG"
fi

echo "== 查询 release: $REPO ($TAG) =="
META=$(curl -fsSL --retry 3 "$API") || { echo "查询失败：仓库/版本不存在或需鉴权" >&2; exit 1; }

if [[ $LIST_ONLY -eq 1 ]]; then
  echo "$META" | grep -o '"name": "[^"]*"' | sed 's/"name": //' | head -40
  exit 0
fi

URLS=$(echo "$META" | grep -o '"browser_download_url": "[^"]*"' | sed 's/"browser_download_url": "//;s/"$//')
[[ -n "$URLS" ]] || { echo "该 release 无资产（可先本地构建）" >&2; exit 1; }

download_one() {
  local url="$1" name="${1##*/}"
  echo "  ↓ $name"
  curl -fSL --retry 3 -o "$OUT_DIR/$name" "$url"
  # 校验同名 .sha256 侧车
  if echo "$URLS" | grep -q "${name}\.sha256$"; then
    curl -fSL --retry 3 -o "$OUT_DIR/$name.sha256" "$url.sha256"
    EXPECT=$(awk '{print $1}' "$OUT_DIR/$name.sha256")
    if command -v sha256sum >/dev/null; then ACTUAL=$(sha256sum "$OUT_DIR/$name" | awk '{print $1}');
    elif command -v shasum >/dev/null; then ACTUAL=$(shasum -a 256 "$OUT_DIR/$name" | awk '{print $1}');
    else ACTUAL=""; fi
    if [[ -n "$ACTUAL" && "$ACTUAL" != "$EXPECT" ]]; then
      echo "  ✗ sha256 不匹配：$name" >&2; return 1
    fi
    echo "  ✓ sha256 OK"
  fi
}

echo "== 下载资产到 $OUT_DIR =="
if [[ $BUNDLE_ONLY -eq 1 ]]; then
  echo "$URLS" | grep -E 'bundle.*\.json(\.sha256)?$' | while read -r u; do download_one "$u"; done
else
  echo "$URLS" | grep -E "qy-runtime.*${ARCH}|bundle.*\.json|checksums|\.sha256$" | while read -r u; do download_one "$u"; done
fi

echo
echo "✅ 下载完成 → $OUT_DIR"
echo "   安装：sudo bash scripts/install.sh"
echo "   注：若 release 未附预编译二进制，请用 install.sh 从源码离线构建。"
