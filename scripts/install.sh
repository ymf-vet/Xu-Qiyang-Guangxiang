#!/usr/bin/env bash
# ============================================================
# 一键安装 · 徐农分气阳 × 光相 植物版引擎（qiyang-runtime）
# ------------------------------------------------------------
# 在目标 Linux 主机上安装 Rust 单二进制运行时 + Python 看板 API + systemd 定时。
# 全程使用仓库内 vendor 依赖离线构建，不需要 crates.io / pip 联网。
#
# 用法：
#   sudo bash scripts/install.sh                 # 本机架构，默认路径
#   sudo bash scripts/install.sh --arch arm64    # 额外交叉编译 aarch64 二进制
#   APP_DIR=/srv/qiyang DATA_DIR=/srv/qiyang-data bash scripts/install.sh
#
# 可覆盖环境变量：
#   APP_DIR     程序目录（默认 /opt/qiyang-runtime）
#   DATA_DIR    数据目录（默认 /var/lib/qiyang-runtime）
#   CARGO_BIN   cargo 路径（默认 $HOME/.cargo/bin/cargo）
#   WITH_API=0  不安装看板 API 服务
# ============================================================
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_DIR="${APP_DIR:-/opt/qiyang-runtime}"
DATA_DIR="${DATA_DIR:-/var/lib/qiyang-runtime}"
CARGO_BIN="${CARGO_BIN:-$HOME/.cargo/bin/cargo}"
ARCH="native"

for arg in "$@"; do
  case "$arg" in
    --arch) shift; ARCH="${1:-native}" ;;
    --arch=*) ARCH="${arg#*=}" ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

if [[ $EUID -ne 0 ]]; then
  echo "请以 root 运行（sudo bash $0）" >&2; exit 1
fi
[[ -x "$CARGO_BIN" ]] || { echo "找不到 cargo: $CARGO_BIN（设 CARGO_BIN=... 覆盖）" >&2; exit 1; }

echo "== [1/6] 目录结构 =="
mkdir -p "$APP_DIR/bin" "$APP_DIR/profiles" "$APP_DIR/tools" \
         "$DATA_DIR/raw" "$DATA_DIR/out" "$DATA_DIR/bundles"

echo "== [2/6] 作物参数包（继承链：全局 ≺ 物种 ≺ 地块）=="
for pf in "$REPO_ROOT"/profiles/*.json; do
  case "$pf" in *.orig.json) continue;; esac
  cp -f "$pf" "$APP_DIR/profiles/"
done
cp -f "$REPO_ROOT"/profiles/cities/*.json "$APP_DIR/profiles/" 2>/dev/null || true
cp -f "$REPO_ROOT"/rust/data/bundle_*.json "$DATA_DIR/bundles/" 2>/dev/null || true
cp -f "$REPO_ROOT"/engine/serve.py "$APP_DIR/serve.py"
cp -f "$REPO_ROOT"/tools/qy_gateway.py "$APP_DIR/tools/" 2>/dev/null || true
cp -f "$REPO_ROOT"/tools/qy_webhook_sink.py "$APP_DIR/tools/" 2>/dev/null || true
chmod 755 "$DATA_DIR" "$DATA_DIR/out" "$DATA_DIR/raw"

echo "== [3/6] 本机 $(uname -m) release 构建（vendor / offline）=="
cd "$REPO_ROOT/rust"
"$CARGO_BIN" build --release --offline
cp -f target/release/qy-runtime "$APP_DIR/bin/qy-runtime"
"$APP_DIR/bin/qy-runtime" --help >/dev/null 2>&1 && echo "  二进制 OK"

if [[ "$ARCH" == "arm64" || "$ARCH" == "aarch64" ]]; then
  echo "== [3b/6] 交叉编译 aarch64 =="
  : "${AARCH64_LINKER:=aarch64-linux-gnu-gcc}"
  : "${AARCH64_SYSROOT:=/opt/arm64-sysroot}"
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$AARCH64_LINKER"
  export CFLAGS_aarch64_unknown_linux_gnu="--sysroot=$AARCH64_SYSROOT -I$AARCH64_SYSROOT/usr/include"
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=--sysroot=$AARCH64_SYSROOT -C link-arg=-L$AARCH64_SYSROOT/usr/lib64"
  "$CARGO_BIN" build --release --offline --target aarch64-unknown-linux-gnu
  cp -f target/aarch64-unknown-linux-gnu/release/qy-runtime "$APP_DIR/bin/qy-runtime-aarch64"
  file "$APP_DIR/bin/qy-runtime-aarch64" || true
else
  echo "== [3b/6] 跳过交叉编译（--arch arm64 开启）=="
fi

echo "== [4/6] 生成 systemd 单元（路径由变量替换）=="
UNIT_DIR=/etc/systemd/system
gen_unit() {
  local src="$1" dst="$2"
  sed -e "s#/opt/qiyang-runtime#$APP_DIR#g" \
      -e "s#/var/lib/qiyang-runtime#$DATA_DIR#g" \
      "$src" > "$UNIT_DIR/$dst"
}
for u in qiyang-runtime.service qiyang-runtime.timer \
         qiyang-runtime-realtime.service qiyang-runtime-realtime.timer \
         qiyang-expire.service qiyang-expire.timer; do
  [[ -f "$REPO_ROOT/rust/deploy/$u" ]] && gen_unit "$REPO_ROOT/rust/deploy/$u" "$u"
done
if [[ "${WITH_API:-1}" != "0" && -f "$REPO_ROOT/rust/deploy/qiyang-api.service" ]]; then
  gen_unit "$REPO_ROOT/rust/deploy/qiyang-api.service" qiyang-api.service
fi
chmod 644 "$UNIT_DIR"/qiyang-*.service "$UNIT_DIR"/qiyang-*.timer 2>/dev/null || true
systemctl daemon-reload

echo "== [5/6] 首次离线冒烟（随包 bundle → 哈希链 → 落库）=="
BUNDLE=$(ls "$DATA_DIR"/bundles/bundle_*.json 2>/dev/null | head -1 || true)
if [[ -n "$BUNDLE" ]]; then
  "$APP_DIR/bin/qy-runtime" --profile "$APP_DIR/profiles/wheat_zhengzhou.json" \
    --bundle "$BUNDLE" --date 2026-12-16 --hour 13 --days 7 \
    --db "$DATA_DIR/qy.sqlite" --clock replay --verify --quiet
  "$APP_DIR/bin/qy-runtime" --verify-only --db "$DATA_DIR/qy.sqlite"
else
  echo "  无随包 bundle，跳过冒烟（可用 --fetch 在线拉数）"
fi

echo "== [6/6] 启用定时器与服务 =="
systemctl enable --now qiyang-runtime.timer
systemctl enable --now qiyang-runtime-realtime.timer || true
systemctl enable --now qiyang-expire.timer
if [[ "${WITH_API:-1}" != "0" ]]; then
  systemctl disable --now qiyang-dashboard.service 2>/dev/null || true
  systemctl enable --now qiyang-api.service
fi

echo
echo "✅ 安装完成"
echo "   程序目录: $APP_DIR"
echo "   数据目录: $DATA_DIR"
echo "   手动触发: systemctl start qiyang-runtime.service"
echo "   校验链:   $APP_DIR/bin/qy-runtime --verify-only --db $DATA_DIR/qy.sqlite"
echo "   卸载:     sudo bash scripts/uninstall.sh"
