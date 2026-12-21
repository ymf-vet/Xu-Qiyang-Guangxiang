#!/usr/bin/env bash
# ============================================================
# qiyang-runtime 一键运维入口
# ------------------------------------------------------------
# 用法：bash scripts/qiyang.sh <命令> [参数...]
#
#   install    一键安装（构建 + 服务 + 定时器；保留数据）
#   download   一键下载（从 GitHub Releases 拉二进制/bundle + sha256 校验）
#   uninstall  一键卸载（停服务 + 删程序；默认保留数据，--purge-data 连数据删）
#   purge      一键删除（彻底清除所有数据；默认 dry-run，--execute 才删）
#   help       显示帮助
#
# 每个命令的 --help 有详细参数说明，例如：
#   bash scripts/qiyang.sh uninstall --help
# ============================================================
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"

cmd="${1:-help}"
[[ $# -gt 0 ]] && shift

case "$cmd" in
  install)   exec bash "$HERE/install.sh" "$@" ;;
  download)  exec bash "$HERE/download.sh" "$@" ;;
  uninstall) exec bash "$HERE/uninstall.sh" "$@" ;;
  purge)     exec bash "$HERE/purge.sh" "$@" ;;
  help|-h|--help) sed -n '2,18p' "$0" ;;
  *) echo "未知命令: $cmd（可用: install/download/uninstall/purge/help）" >&2; exit 2 ;;
esac
