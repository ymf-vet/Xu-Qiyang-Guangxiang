#!/usr/bin/env bash
# ============================================================
# 一键卸载 · 徐农分气阳 × 光相 植物版引擎
# ------------------------------------------------------------
# 停止并移除 systemd 服务/定时器、删除程序目录。
# 默认【保留数据目录】（数据库、看板、备份不删）。
# 仅当显式传 --purge-data 且通过二次确认时，才删除数据目录。
#
# 用法：
#   sudo bash scripts/uninstall.sh                 # 卸载程序，保留数据
#   sudo bash scripts/uninstall.sh --purge-data    # 连同数据一起删除（需确认）
#   sudo bash scripts/uninstall.sh --yes           # 跳过交互确认（自动化用）
#   APP_DIR=/srv/qiyang DATA_DIR=/srv/qiyang-data sudo bash scripts/uninstall.sh
#
# 注意：--purge-data 不可逆，请先用 scripts/download.sh 或备份工具留档。
# ============================================================
set -euo pipefail

APP_DIR="${APP_DIR:-/opt/qiyang-runtime}"
DATA_DIR="${DATA_DIR:-/var/lib/qiyang-runtime}"
PURGE_DATA=0
ASSUME_YES=0

for arg in "$@"; do
  case "$arg" in
    --purge-data) PURGE_DATA=1 ;;
    --yes|-y) ASSUME_YES=1 ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

if [[ $EUID -ne 0 ]]; then
  echo "请以 root 运行（sudo bash $0）" >&2; exit 1
fi

echo "== 卸载计划 =="
echo "  程序目录: $APP_DIR  → 删除"
echo "  数据目录: $DATA_DIR  → $([[ $PURGE_DATA -eq 1 ]] && echo '删除（不可恢复）' || echo '保留')"
echo "  systemd 单元: qiyang-*  → 停止并移除"
echo

if [[ $ASSUME_YES -eq 0 ]]; then
  read -r -p "确认卸载？[y/N] " ans
  [[ "$ans" =~ ^[Yy]$ ]] || { echo "已取消"; exit 0; }
  if [[ $PURGE_DATA -eq 1 ]]; then
    echo "⚠️  这将永久删除数据目录：$DATA_DIR"
    read -r -p "请输入 DELETE 以确认： " ans2
    [[ "$ans2" == "DELETE" ]] || { echo "确认不匹配，已取消"; exit 1; }
  fi
fi

echo "== [1/4] 停止服务与定时器 =="
for u in $(systemctl list-units 'qiyang-*' --all --no-legend 2>/dev/null | awk '{print $1}'); do
  systemctl stop "$u" 2>/dev/null || true
done
for t in $(systemctl list-unit-files 'qiyang-*.timer' --no-legend 2>/dev/null | awk '{print $1}'); do
  systemctl disable "$t" 2>/dev/null || true
done
for s in $(systemctl list-unit-files 'qiyang-*.service' --no-legend 2>/dev/null | awk '{print $1}'); do
  systemctl disable "$s" 2>/dev/null || true
done
systemctl daemon-reload

echo "== [2/4] 移除 systemd 单元文件 =="
rm -f /etc/systemd/system/qiyang-*.service /etc/systemd/system/qiyang-*.timer
systemctl daemon-reload

echo "== [3/4] 删除程序目录 =="
if [[ -d "$APP_DIR" ]]; then
  rm -rf -- "$APP_DIR"
  echo "  已删除 $APP_DIR"
else
  echo "  $APP_DIR 不存在，跳过"
fi

echo "== [4/4] 数据目录 =="
if [[ $PURGE_DATA -eq 1 ]]; then
  if [[ -d "$DATA_DIR" ]]; then
    rm -rf -- "$DATA_DIR"
    echo "  已删除 $DATA_DIR"
  else
    echo "  $DATA_DIR 不存在，跳过"
  fi
else
  echo "  已保留 $DATA_DIR（如需彻底删除：--purge-data）"
fi

echo
echo "✅ 卸载完成"
echo "   重新安装：sudo bash scripts/install.sh"
