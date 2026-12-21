#!/usr/bin/env bash
# ============================================================
# 一键升级 · 徐农分气阳 × 光相 植物版引擎
# ------------------------------------------------------------
# 流程：版本检查 → 数据备份 → 保留旧二进制 → 安装新版 → 健康检查 → 失败回滚。
# 数据目录（qy.sqlite / out / raw）默认不动，只替换程序与 systemd 单元。
#
# 用法：
#   sudo bash scripts/upgrade.sh                       # 从当前仓库源码升级
#   sudo bash scripts/upgrade.sh --from-download       # 先从 GitHub Releases 下载新版仓库，再升级
#   sudo bash scripts/upgrade.sh --repo Mark-ymf/Xu-Qiyang-Guangxiang --tag v0.2.0
#   sudo bash scripts/upgrade.sh --no-rollback         # 禁用自动回滚（谨慎）
#   sudo bash scripts/upgrade.sh --yes                 # 跳过交互确认
#
# 环境变量：APP_DIR / DATA_DIR / CARGO_BIN / QY_REPO（同 install.sh / download.sh）
# 回滚点：备份目录 $DATA_DIR/backups/upgrade_<时间戳>/，含数据库与旧二进制。
# ============================================================
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_DIR="${APP_DIR:-/opt/qiyang-runtime}"
DATA_DIR="${DATA_DIR:-/var/lib/qiyang-runtime}"
CARGO_BIN="${CARGO_BIN:-$HOME/.cargo/bin/cargo}"
FROM_DOWNLOAD=0
REPO="${QY_REPO:-}"
TAG="latest"
ROLLBACK=1
ASSUME_YES=0
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
BK_DIR="$DATA_DIR/backups/upgrade_$STAMP"

for arg in "$@"; do
  case "$arg" in
    --from-download) FROM_DOWNLOAD=1 ;;
    --repo) shift; REPO="${1:-}" ;;
    --tag) shift; TAG="${1:-}" ;;
    --no-rollback) ROLLBACK=0 ;;
    --yes|-y) ASSUME_YES=1 ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

if [[ $EUID -ne 0 ]]; then
  echo "请以 root 运行（sudo bash $0）" >&2; exit 1
fi

echo "== [0/6] 版本检查 =="
NEW_VER="$(grep -m1 '__version__' "$REPO_ROOT/engine/__init__.py" | sed -E 's/.*"([^"]+)".*/\1/' || echo unknown)"
echo "  目标版本: $NEW_VER"
if [[ -f "$DATA_DIR/qy.sqlite" && -f "$REPO_ROOT/engine/db_version.py" ]]; then
  python3 "$REPO_ROOT/engine/db_version.py" "$DATA_DIR/qy.sqlite" --check 2>/dev/null | sed 's/^/  /' || true
fi

echo "== [1/6] 备份数据 =="
mkdir -p "$BK_DIR"
if [[ -f "$DATA_DIR/qy.sqlite" ]]; then
  "$APP_DIR/bin/qy-runtime" --backup-db "$BK_DIR" --db "$DATA_DIR/qy.sqlite" --backup-verify --quiet 2>/dev/null \
    || cp -f "$DATA_DIR/qy.sqlite" "$BK_DIR/qy.sqlite"
  echo "  数据库已备份 → $BK_DIR"
else
  echo "  无现有数据库，跳过"
fi
# 保留旧二进制用于回滚
for f in qy-runtime qy-runtime-aarch64 serve.py; do
  [[ -f "$APP_DIR/bin/$f" ]] && cp -f "$APP_DIR/bin/$f" "$BK_DIR/$f" 2>/dev/null || true
  [[ -f "$APP_DIR/$f" ]] && cp -f "$APP_DIR/$f" "$BK_DIR/$f" 2>/dev/null || true
done
echo "  回滚点: $BK_DIR"

echo "== [2/6] 可选：下载新版源码 =="
if [[ $FROM_DOWNLOAD -eq 1 ]]; then
  command -v git >/dev/null || { echo "需要 git" >&2; exit 1; }
  [[ -n "$REPO" ]] || { echo "--from-download 需 --repo Mark-ymf/Xu-Qiyang-Guangxiang 或 QY_REPO" >&2; exit 1; }
  WORK="$DATA_DIR/upgrade_src_$STAMP"
  git clone --depth 1 ${TAG:+--branch "$TAG"} "https://github.com/$REPO.git" "$WORK"
  REPO_ROOT="$WORK"
  echo "  源码已拉取 → $WORK"
else
  echo "  使用当前仓库源码（--from-download 可拉取新版）"
fi

if [[ $ASSUME_YES -eq 0 ]]; then
  echo
  read -r -p "确认升级？[y/N] " ans
  [[ "$ans" =~ ^[Yy]$ ]] || { echo "已取消"; exit 0; }
fi

echo "== [3/6] 安装新版（复用 install.sh）=="
bash "$REPO_ROOT/scripts/install.sh" --arch native

echo "== [4/6] 健康检查 =="
HEALTH_OK=1
systemctl is-active --quiet qiyang-api.service 2>/dev/null || HEALTH_OK=0
"$APP_DIR/bin/qy-runtime" --verify-only --db "$DATA_DIR/qy.sqlite" 2>/dev/null || HEALTH_OK=0
if [[ $HEALTH_OK -ne 1 ]]; then
  echo "  ✗ 健康检查失败"
  if [[ $ROLLBACK -eq 1 ]]; then
    echo "== [5/6] 自动回滚 =="
    for f in qy-runtime qy-runtime-aarch64; do
      [[ -f "$BK_DIR/$f" ]] && cp -f "$BK_DIR/$f" "$APP_DIR/bin/$f"
    done
    [[ -f "$BK_DIR/serve.py" ]] && cp -f "$BK_DIR/serve.py" "$APP_DIR/serve.py"
    for f in "$BK_DIR"/*.sqlite; do
      [[ -f "$f" ]] && cp -f "$f" "$DATA_DIR/qy.sqlite" && break
    done
    systemctl daemon-reload
    systemctl restart qiyang-api.service 2>/dev/null || true
    echo "  已回滚到 $BK_DIR"
  else
    echo "  未回滚（--no-rollback）；备份仍在 $BK_DIR"
  fi
  exit 1
fi
echo "  ✓ 健康检查通过"

echo "== [6/6] 完成 =="
echo "✅ 升级到 $NEW_VER 成功"
echo "   回滚点: $BK_DIR"
echo "   手动回滚: 将备份中的二进制与 qy.sqlite 拷回对应目录后重启服务"
