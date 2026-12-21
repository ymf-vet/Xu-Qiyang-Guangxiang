#!/usr/bin/env bash
# 在目标服务器（Linux x86_64）上安装 Rust 运行时。
# 用法：bash deploy/install.sh [arm64]
# - 默认构建本机 x86_64 单二进制；参数 arm64 额外交叉编译 A733 用二进制。
# - 依赖全部 vendor 在 rust/vendor/，构建全程 --offline，不需要 crates.io。
set -euo pipefail

SRC_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP=/opt/qiyang-runtime
DATA=/var/lib/qiyang-runtime
export PATH="/root/.cargo/bin:$PATH"

echo "== 1/6 目录与文件 =="
mkdir -p "$APP/bin" "$APP/profiles" "$DATA/raw" "$DATA/out" "$DATA/bundles"
# 拷贝全部作物包：base.json（全局）+ 物种层（wheat/rice）+ 地块层；继承链缺一不可。
# 排除 *.orig.json（拆分时的原始单文件备份，仅用于回滚/校验，不是有效作物包）。
for pf in "$SRC_DIR"/../profiles/*.json; do
  case "$pf" in *.orig.json) continue;; esac
  cp -f "$pf" "$APP/profiles/"
done
cp -f "$SRC_DIR"/data/bundle_*.json "$DATA/bundles/" 2>/dev/null || true
# 看板 API/SSE 服务脚本（情景回放 + 动作回执 + /api/stream）
cp -f "$SRC_DIR"/../engine/serve.py "$APP/serve.py" 2>/dev/null || true
chmod 755 "$DATA" "$DATA/out" "$DATA/raw"

echo "== 2/6 本机 x86_64 release 构建（vendor / offline）=="
cd "$SRC_DIR"
cargo build --release --offline
cp -f target/release/qy-runtime "$APP/bin/qy-runtime"
"$APP/bin/qy-runtime" --help | head -2

if [[ "${1:-}" == "arm64" ]]; then
  echo "== 3/6 交叉编译 aarch64（A733）=="
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
  # 系统自带的 aarch64-linux-gnu-gcc 默认 sysroot 无头文件；用 /opt/arm64-sysroot
  export CFLAGS_aarch64_unknown_linux_gnu="--sysroot=/opt/arm64-sysroot -I/opt/arm64-sysroot/usr/include"
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=--sysroot=/opt/arm64-sysroot -C link-arg=-L/opt/arm64-sysroot/usr/lib64"
  cargo build --release --offline --target aarch64-unknown-linux-gnu
  cp -f target/aarch64-unknown-linux-gnu/release/qy-runtime "$APP/bin/qy-runtime-aarch64"
  file "$APP/bin/qy-runtime-aarch64" || true
else
  echo "== 3/6 跳过交叉编译（加参数 arm64 开启）=="
fi

echo "== 4/6 安装 systemd 单元 =="
cp -f "$SRC_DIR/deploy/qiyang-runtime.service" /etc/systemd/system/
cp -f "$SRC_DIR/deploy/qiyang-runtime.timer" /etc/systemd/system/
cp -f "$SRC_DIR/deploy/qiyang-runtime-realtime.service" /etc/systemd/system/
cp -f "$SRC_DIR/deploy/qiyang-runtime-realtime.timer" /etc/systemd/system/
cp -f "$SRC_DIR/deploy/qiyang-api.service" /etc/systemd/system/
cp -f "$SRC_DIR/deploy/qiyang-dashboard.service" /etc/systemd/system/
cp -f "$SRC_DIR/deploy/qiyang-expire.service" /etc/systemd/system/
cp -f "$SRC_DIR/deploy/qiyang-expire.timer" /etc/systemd/system/
systemctl daemon-reload

echo "== 5/6 首次离线冒烟（用随包 bundle，验证哈希链与落库）=="
"$APP/bin/qy-runtime" \
  --profile "$APP/profiles/wheat_zhengzhou.json" \
  --bundle "$DATA/bundles/bundle_2026-12-16.json" \
  --date 2026-12-16 --hour 13 --days 7 \
  --db "$DATA/qy.sqlite" --clock replay --verify --quiet
"$APP/bin/qy-runtime" --verify-only --db "$DATA/qy.sqlite"

echo "== 6/6 启动定时器与看板 =="
systemctl enable --now qiyang-runtime.timer
systemctl enable --now qiyang-runtime-realtime.timer
systemctl disable --now qiyang-dashboard.service 2>/dev/null || true
systemctl enable --now qiyang-api.service
systemctl enable --now qiyang-expire.timer
systemctl start qiyang-expire.service
systemctl status --no-pager qiyang-runtime.timer | head -8 || true
echo "看板: http://$(hostname -I | awk '{print $1}'):8088/"
echo "手动触发: systemctl start qiyang-runtime.service"
echo "校验链:   $APP/bin/qy-runtime --verify-only --db $DATA/qy.sqlite"
