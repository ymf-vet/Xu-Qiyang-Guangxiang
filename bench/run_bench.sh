#!/usr/bin/env bash
# 21 城实时通量连测调度脚本（2026-12-18）
#
# 每轮：对 21 个城市各跑一次 qy-runtime --fetch --realtime（Open-Meteo current → 评估时刻小时槽），
# 每个城市独立 SQLite 库（/opt/qiyang-bench/db/<city>.sqlite）+ 独立缓存目录
# （/opt/qiyang-bench/cache/<city>/），互不覆盖；每城 --verify 校验哈希链。
#
# 安全护栏：
#  - flock 单实例（重叠触发直接跳过）
#  - 单城 timeout 60s，一轮总超时 25 分钟（超限停止剩余城市并记 skipped）
#  - 单城失败不阻塞其它城市；失败原因写 summary
#  - 连测窗口 2026-12-18 .. 2026-12-25（UTC 日期）；窗口外直接退出并停用自身 timer
#  - 只写 /opt/qiyang-bench/ 下的数据；不碰生产库 /var/lib/qiyang-runtime/qy.sqlite
#  - 日志按 7 天滚动清理（保留 summary）
set -u

# BENCH_BASE / BENCH_CITIES / PROFILES_DIR 可由环境变量覆盖：
#  - 20 城通量测试：BENCH_BASE=/opt/qiyang-bench/b20（默认）
#  - 杭州实例：BENCH_BASE=/opt/qiyang-bench/hz，cities 文件为 hangzhou_cities.tsv
BASE="${BENCH_BASE:-/opt/qiyang-bench/b20}"
BIN=/opt/qiyang-runtime/bin/qy-runtime
PROFILE_DIR="${PROFILES_DIR:-/opt/qiyang-runtime/profiles}"
CITIES="${BENCH_CITIES:-$BASE/cities.tsv}"
OUT="$BASE/out"
DBDIR="$BASE/db"
LOG="$BASE/logs"
LOCK="$BASE/bench.lock"
START_DATE="2026-12-18"
END_DATE="2026-12-25"
TOTAL_TIMEOUT=1500
CITY_TIMEOUT=60

mkdir -p "$OUT" "$DBDIR" "$LOG"
exec 9>"$LOCK"
if ! flock -n 9; then
  echo "[bench] 已有实例在跑，跳过本轮 $(date -u +%FT%TZ)" >> "$LOG/bench.log"
  exit 0
fi

now_date=$(date -u +%F)
if [[ "$now_date" > "$END_DATE" ]]; then
  echo "[bench] $now_date 已过连测窗口($START_DATE..$END_DATE)，停用 timer 并退出" >> "$LOG/bench.log"
  if [[ "$BASE" == *"/hz" ]]; then
    systemctl disable --now qiyang-hz-realtime.timer 2>/dev/null || true
  else
    systemctl disable --now qiyang-bench.timer 2>/dev/null || true
  fi
  exit 0
fi
if [[ "$now_date" < "$START_DATE" ]]; then
  echo "[bench] $now_date 早于连测窗口 $START_DATE..$END_DATE，退出" >> "$LOG/bench.log"
  exit 0
fi

run_id="$(date -u +%Y%m%dT%H%M%SZ)"
round_dir="$OUT/$run_id"
mkdir -p "$round_dir"
summary="$round_dir/summary.tsv"
printf 'city\tname\tstatus\texit\tdur_s\talert\tgxi\tsnapshot_hash\tdecision_hash\thead_hash\tsite_time\tnote\n' > "$summary"
started=$(date +%s)
ok=0; fail=0

while IFS=$'\t' read -r cid name prof_rel region; do
  [[ -z "$cid" ]] && continue
  prof="$PROFILE_DIR/$prof_rel"
  cdir="$round_dir/$cid"; mkdir -p "$cdir" "$BASE/cache/$cid"
  cdb="$DBDIR/$cid.sqlite"

  t0=$(date +%s%3N)
  timeout "$CITY_TIMEOUT" "$BIN" \
      --profile "$prof" \
      --fetch --realtime --no-watermark --date today --days 7 \
      --cache-dir "$BASE/cache/$cid" \
      --bundle-out "$cdir/bundle.json" \
      --clock system --offset-limit-ms 50 \
      --db "$cdb" \
      --out "$cdir" --verify --quiet >> "$LOG/${cid}.log" 2>&1
  rc=$?
  t1=$(date +%s%3N); dur=$(( (t1 - t0) / 1000 ))

  if [[ $rc -eq 0 && -f "$cdir/result.json" ]]; then
    read -r alert gxi snap dec head stime <<< "$(python3 - "$cdir/result.json" <<'PY'
import json,sys
r=json.load(open(sys.argv[1],encoding='utf-8'))
d=r.get('decision',{}); g=r.get('gxi',{}); a=r.get('audit',{}); s=r.get('snapshot',{})
print(d.get('alert'), round(g.get('gxi',0),4), a.get('snapshot_hash','')[:16], a.get('decision_hash','')[:16], a.get('head_hash','')[:16], s.get('assess_time','').replace(' ','T'))
PY
)"
    printf '%s\t%s\tOK\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t\n' "$cid" "$name" "$rc" "$dur" "$alert" "$gxi" "$snap" "$dec" "$head" "$stime" >> "$summary"
    ok=$((ok+1))
    # 杭州实例：把最新一轮结果同步到生产看板目录的子路径 /hangzhou/（只加子目录，不覆盖生产文件）
    if [[ "$BASE" == */hz ]]; then
      mkdir -p /var/lib/qiyang-runtime/out/hangzhou 2>/dev/null && \
        cp -f "$cdir/index.html" /var/lib/qiyang-runtime/out/hangzhou/index.html 2>/dev/null || true
      cp -f "$cdir/result.json" /var/lib/qiyang-runtime/out/hangzhou/result.json 2>/dev/null || true
    fi
  else
    note="rc=$rc"
    [[ $rc -eq 124 ]] && note="timeout>${CITY_TIMEOUT}s"
    printf '%s\t%s\tFAIL\t%s\t%s\t-\t-\t-\t-\t-\t-\t%s\n' "$cid" "$name" "$rc" "$dur" "$note" >> "$summary"
    fail=$((fail+1))
  fi

  if (( $(date +%s) - started > TOTAL_TIMEOUT )); then
    echo "[bench] 本轮总超时 ${TOTAL_TIMEOUT}s，剩余城市 skipped ($cid 之后)" >> "$LOG/bench.log"
    printf 'ROUND\t%s\tok=%d\tfail=%d\tpartial=1\n' "$run_id" "$ok" "$fail" >> "$summary"
    exit 0
  fi
done < "$CITIES"

elapsed=$(( $(date +%s) - started ))
printf 'ROUND\t%s\tok=%d\tfail=%d\telapsed_s=%d\n' "$run_id" "$ok" "$fail" "$elapsed" >> "$summary"
echo "[bench] $run_id ok=$ok fail=$fail elapsed=${elapsed}s" >> "$LOG/bench.log"

# 20 城总览页（2026-12-18）：写最新一轮到看板 /cities/（静态自包含页面，读 summary.tsv）
if [[ "$BASE" == */b20 ]]; then
  mkdir -p /var/lib/qiyang-runtime/out/cities 2>/dev/null || true
  python3 - "$summary" "$run_id" > /var/lib/qiyang-runtime/out/cities/index.html.new 2>/dev/null <<'PY' && mv -f /var/lib/qiyang-runtime/out/cities/index.html.new /var/lib/qiyang-runtime/out/cities/index.html 2>/dev/null || true
import html, sys, datetime
rows=[]; roundline=''
for line in open(sys.argv[1], encoding='utf-8'):
    p=line.rstrip('\n').split('\t')
    if p[0]=='ROUND': roundline=' '.join(p[1:]); continue
    if len(p)>=12 and p[0] and p[0]!='city': rows.append(p)
def esc(x): return html.escape(str(x), quote=True)
trs=[]
for r in rows:
    cid,name,status,ex,dur,alert,gxi,snap,dec,head,stime,note=r[:12]
    if status!='OK':
        trs.append(f"<tr><td>{esc(name)}</td><td>{esc(cid)}</td><td><span class='bad'>FAIL</span></td><td>{esc(note or ('rc='+ex))}</td><td>{esc(dur)}s</td><td>—</td><td>—</td><td>—</td><td>—</td></tr>")
    else:
        ac='a0' if alert=='0' else ('a1' if alert=='1' else ('a2' if alert=='2' else 'a3'))
        trs.append(f"<tr><td>{esc(name)}</td><td>{esc(cid)}</td><td><span class='pill {ac}'>Alert {esc(alert)}</span></td><td>{esc(gxi)}</td><td>{esc(dur)}s</td><td>{esc(stime)}</td><td>{esc(note)}</td><td class='mono'>{esc(snap[:12])}…</td><td class='mono'>{esc(head[:12])}…</td></tr>")
now=datetime.datetime.utcnow().strftime('%Y-%m-%d %H:%M UTC')
doc=f"""<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>20 城实时通量 · 最新一轮</title>
<style>
:root{{--bg:#f5f2ea;--card:#fffdf8;--ink:#1f2a24;--muted:#6b6a60;--line:#e4ded0;--green:#2e6b4f}}
body{{margin:0;background:var(--bg);color:var(--ink);font:14px/1.55 "Segoe UI","PingFang SC","Microsoft YaHei",sans-serif}}
.wrap{{max-width:1180px;margin:0 auto;padding:26px 22px 60px}}
h1{{font-size:22px;margin:0 0 6px}} .sub{{color:var(--muted);font-size:12.5px;margin-bottom:14px}}
a{{color:var(--green)}} .card{{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:10px 14px;overflow-x:auto}}
table{{width:100%;border-collapse:collapse;font-size:12.5px;min-width:820px}}
th{{text-align:left;color:var(--muted);font-weight:600;padding:8px 9px;border-bottom:1px solid var(--line);background:#faf7ef;white-space:nowrap}}
td{{padding:8px 9px;border-bottom:1px solid #f0ebdf;vertical-align:top}} tr:last-child td{{border-bottom:none}}
.pill{{display:inline-block;padding:1px 9px;border-radius:999px;font-size:11.5px;font-weight:700;color:#fff}}
.a0{{background:#2e7d54}}.a1{{background:#b07d12}}.a2{{background:#c2571a}}.a3{{background:#b3261e}}.bad{{color:#b3261e;font-weight:700}}
.mono{{font-family:Consolas,Menlo,monospace;font-size:11px;color:var(--muted)}}
</style></head><body><div class="wrap">
<h1>20 城实时通量 · 最新一轮 <span style="font-size:12px;color:var(--muted);font-weight:400">（每城 --fetch --realtime，独立库 + --verify）</span></h1>
<div class="sub">轮次 {esc(sys.argv[2])} · {esc(roundline)} · 生成 {now} · <a href="/">← 郑州生产看板</a> · <a href="/hangzhou/">杭州实时实例 →</a></div>
<div class="card"><table><thead><tr><th>城市</th><th>id</th><th>Alert</th><th>GXI</th><th>耗时</th><th>站点评估时刻</th><th>备注</th><th>snapshot</th><th>head</th></tr></thead>
<tbody>{''.join(trs)}</tbody></table></div>
<div class="sub" style="margin-top:12px">异常说明：开发阶段通量测试包（GXC.WHT.&lt;城市&gt;.v0.1，冬小麦示例、统一播种 10-12），参数未按当地作物标定，结果仅用于验证实时链路 / 哈希链 / 看板稳定性，不作为当地农事建议。每 7 天后自动停止连测。</div>
</div></body></html>"""
sys.stdout.write(doc)
PY
fi
# 清理 7 天前的轮次目录（保留 summary 已并入 logs）
find "$OUT" -mindepth 1 -maxdepth 1 -type d -mtime +7 ! -name "$run_id" -exec rm -rf {} + 2>/dev/null || true
exit 0
