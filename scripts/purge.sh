#!/usr/bin/env bash
# ============================================================
# 一键删除 · 徐农分气阳 × 光相 植物版引擎（彻底清除，不可逆）
# ------------------------------------------------------------
# 与 uninstall.sh 的区别：
#   - uninstall.sh 卸载程序，默认保留数据；
#   - purge.sh 只做一件事：彻底删除【所有数据】（数据库/看板/缓存/备份/密钥），
#     不碰程序与 systemd 单元。适合设备退役、数据重置、迁移前清场。
#
# 删除范围（全部可配置）：
#   DATA_DIR            运行库 qy.sqlite、out/、raw/、bundles/、*.jsonl 日志
#   BACKUP_DIR          本地备份（默认 ./backups，相对仓库根目录）
#   SECRET_FILE         密钥配置（默认 /etc/qiyang/qy.env）
#
# 安全设计：
#   1. 默认 dry-run，只列出将删除的文件，不实际删除；
#   2. 必须显式 --execute 才真正删除；
#   3. 交互式需输入 PURGE 确认；--yes 自动化需再传 --execute。
#
# 用法：
#   bash scripts/purge.sh                       # dry-run，仅预览
#   bash scripts/purge.sh --execute             # 交互确认后删除
#   bash scripts/purge.sh --execute --yes       # 无人值守删除（CI/脚本）
#   DATA_DIR=/srv/qiyang-data bash scripts/purge.sh --execute
# ============================================================
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DATA_DIR="${DATA_DIR:-/var/lib/qiyang-runtime}"
BACKUP_DIR="${BACKUP_DIR:-$REPO_ROOT/backups}"
SECRET_FILE="${SECRET_FILE:-/etc/qiyang/qy.env}"
EXECUTE=0
ASSUME_YES=0

for arg in "$@"; do
  case "$arg" in
    --execute) EXECUTE=1 ;;
    --yes|-y) ASSUME_YES=1 ;;
    -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

# 收集待删除路径（仅列已存在的）
targets=()
for p in "$DATA_DIR" "$BACKUP_DIR" "$SECRET_FILE"; do
  [[ -e "$p" ]] && targets+=("$p")
done

echo "== 删除预览 =="
if [[ ${#targets[@]} -eq 0 ]]; then
  echo "  没有找到任何待删除目标，无需操作。"
  exit 0
fi
for p in "${targets[@]}"; do
  if [[ -d "$p" ]]; then
    n=$(find "$p" -type f 2>/dev/null | wc -l)
    sz=$(du -sh "$p" 2>/dev/null | awk '{print $1}')
    echo "  [目录] $p  ($n 个文件, $sz)"
  else
    echo "  [文件] $p  ($(stat -c%s "$p" 2>/dev/null || echo '?') 字节)"
  fi
done

if [[ $EXECUTE -eq 0 ]]; then
  echo
  echo "⚠️  这是 dry-run：以上文件【尚未删除】。"
  echo "   确认删除请加 --execute（将永久删除，不可恢复）。"
  exit 0
fi

echo
echo "⚠️  即将永久删除 ${#targets[@]} 个目标，此操作不可撤销！"
if [[ $ASSUME_YES -eq 0 ]]; then
  read -r -p "请输入 PURGE 以确认删除： " ans
  [[ "$ans" == "PURGE" ]] || { echo "确认不匹配，已取消"; exit 1; }
fi

echo "== 执行删除 =="
for p in "${targets[@]}"; do
  rm -rf -- "$p"
  echo "  已删除 $p"
done

echo
echo "✅ 数据已彻底清除"
echo "   注意：程序与 systemd 单元未改动；如需卸载程序请用 scripts/uninstall.sh"
