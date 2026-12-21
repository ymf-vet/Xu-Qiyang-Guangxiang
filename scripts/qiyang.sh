#!/usr/bin/env bash
# ============================================================
# qiyang-runtime 一键运维入口
# ------------------------------------------------------------
# 用法：bash scripts/qiyang.sh <命令> [参数...]
#
#   install    一键安装（构建 + 服务 + 定时器；保留数据）
#   upgrade    一键升级（备份 → 安装新版 → 健康检查 → 失败回滚）
#   build      跨平台构建（ARM / x86 Windows / x86 Linux → dist/，带 sha256）
#   download   一键下载（从 GitHub Releases 拉二进制/bundle + sha256 校验）
#   uninstall  一键卸载（停服务 + 删程序；默认保留数据，--purge-data 连数据删）
#   purge      一键删除（彻底清除所有数据；默认 dry-run，--execute 才删）
#   version    查看程序版本与数据库 schema 版本
#   help       显示帮助
#
# 每个命令的 --help 有详细参数说明，例如：
#   bash scripts/qiyang.sh uninstall --help
# ============================================================
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"

cmd="${1:-help}"
[[ $# -gt 0 ]] && shift

version_cmd() {
  local app="${APP_DIR:-/opt/qiyang-runtime}" data="${DATA_DIR:-/var/lib/qiyang-runtime}"
  echo "程序版本: $(grep -m1 '__version__' "$HERE/../engine/__init__.py" | sed -E 's/.*"([^"]+)".*/\1/')"
  echo "schema 版本: $(python3 "$HERE/../engine/db_version.py" "$data/qy.sqlite" 2>/dev/null || echo '无数据库')"
}

case "$cmd" in
  install)   exec bash "$HERE/install.sh" "$@" ;;
  upgrade)   exec bash "$HERE/upgrade.sh" "$@" ;;
  build)     exec bash "$HERE/build.sh" "$@" ;;
  download)  exec bash "$HERE/download.sh" "$@" ;;
  uninstall) exec bash "$HERE/uninstall.sh" "$@" ;;
  purge)     exec bash "$HERE/purge.sh" "$@" ;;
  version)   version_cmd ;;
  help|-h|--help) sed -n '2,20p' "$0" ;;
  *) echo "未知命令: $cmd（可用: install/upgrade/download/uninstall/purge/version/help）" >&2; exit 2 ;;
esac
