"""运行时审计（数据层）：哈希链事件表 + 可重放哈希。

对应 `03_v0实现说明.md` §5.4 / §5.6：
- 事件字段：event_id / seq / t_utc / t_mono_ns / clock_source / clock_quality / type /
  parent_id / payload / payload_hash / refs / prev_hash / hash
- 追溯等式：快照哈希 + 作物包哈希 + 决策哈希 + 执行链事件链
- v0 边界：只落数据层。真实时钟（chrony / PTP / 北斗）、执行链事件（CMD_ACK / ACTUATOR_* /
  RECEIPT）、SQLite 持久化与签名均未接入；离线回放时 t_utc 取评估时刻、t_mono_ns 为空、
  clock_quality=UNVERIFIED。
"""

from __future__ import annotations

import hashlib
import json
from typing import Any, Callable

GENESIS = "0" * 64
EVENT_TYPES = (
    "DECISION", "ORDER_ISSUED",
    "CMD_ISSUED", "CMD_ACK", "ACTUATOR_ON", "ACTUATOR_OFF", "RECEIPT",
    # 2026-12-19 补全：动作状态机事件（与 Rust audit::EVENT_TYPES 一致）
    "CMD_CONFIRMED", "ACTION_SCHEDULED", "ACTION_RUNNING", "ACTION_EXECUTED", "ACTION_VERIFYING",
    "ACTION_CLOSED", "CMD_EXPIRED", "ACTION_ESCALATED", "ACTION_ABORTED", "ACTION_ROLLED_BACK",
)
CLOCK_QUALITY = ("OK", "DEGRADED", "UNVERIFIED")
SNAPSHOT_VOLATILE = ("fetched_at",)  # 取数时刻不属于快照内容，不参与哈希


def canonical_json(obj: Any) -> str:
    """键排序、无多余空白的规范 JSON（哈希输入必须稳定）。"""
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"), default=str)


def sha256_hex(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def payload_hash(payload: Any) -> str:
    return sha256_hex(canonical_json(payload))


def profile_hash(profile: dict[str, Any]) -> str:
    """作物包哈希：只覆盖包内容。

    `_path` 是 load_profile() 注入的本地绝对路径，跨机器/跨运行时必然不同，
    不参与哈希，保证 Rust 运行时与 Python v0 的审计哈希可逐位比对。
    """
    return sha256_hex(canonical_json({k: v for k, v in profile.items() if k != "_path"}))


def snapshot_hash(snapshot: dict[str, Any]) -> str:
    return sha256_hex(canonical_json({k: v for k, v in snapshot.items() if k not in SNAPSHOT_VOLATILE}))


def decision_hash(decision: dict[str, Any]) -> str:
    return sha256_hex(canonical_json(decision))


def event_hash(event: dict[str, Any]) -> str:
    """事件原文哈希：排除 `hash` 与 `signature`（与 Rust audit::event_body 同口径；签名字段不参与链哈希）。"""
    return sha256_hex(canonical_json({k: v for k, v in event.items() if k not in ("hash", "signature")}))


def _replay_clock(assess_time: str) -> Callable[[int], dict[str, Any]]:
    def clock(seq: int) -> dict[str, Any]:
        return {
            "t_utc": assess_time,
            "t_mono_ns": None,
            "clock_source": "assess_time",
            "clock_quality": "UNVERIFIED",
        }

    return clock


def record_audit(
    result: dict[str, Any],
    profile: dict[str, Any],
    clock: Callable[[int], dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """为一次评估生成审计段：三个哈希 + 事件链（DECISION → ORDER_ISSUED…）。

    clock(seq) 返回 {"t_utc", "t_mono_ns", "clock_source", "clock_quality"}；
    缺省为离线回放时钟（t_utc = 评估时刻，clock_quality = UNVERIFIED）。
    """
    snap = result["snapshot"]
    dec = result["decision"]
    gxi = result["gxi"]
    drv = result["drivers"]
    assess_time = snap["assess_time"]
    if clock is None:
        clock = _replay_clock(assess_time)

    ph = profile_hash(profile)
    sh = snapshot_hash(snap)
    dh = decision_hash(dec)

    events: list[dict[str, Any]] = []

    def emit(etype: str, parent_id: str | None, payload: dict[str, Any]) -> str:
        assert etype in EVENT_TYPES, etype
        seq = len(events) + 1
        clk = clock(seq) or {}
        ev: dict[str, Any] = {
            "event_id": f"EV-{snap['date'].replace('-', '')}-{seq:04d}",
            "seq": seq,
            "type": etype,
            "t_utc": clk.get("t_utc"),
            "t_mono_ns": clk.get("t_mono_ns"),
            "clock_source": clk.get("clock_source", "unknown"),
            "clock_quality": clk.get("clock_quality", "UNVERIFIED"),
            "parent_id": parent_id,
            "payload": payload,
            "payload_hash": payload_hash(payload),
            "refs": {"profile_hash": ph, "snapshot_hash": sh, "decision_hash": dh},
            "prev_hash": events[-1]["hash"] if events else GENESIS,
        }
        ev["hash"] = event_hash(ev)
        events.append(ev)
        return ev["event_id"]

    d_id = emit("DECISION", None, {
        "date": snap["date"],
        "hour": snap["hour"],
        "assess_time": assess_time,
        "stage_code": snap["stage_code"],
        "alert": dec["alert"],
        "raw_alert": dec["raw_alert"],
        "gxi": gxi["gxi"],
        "alert_gxi": gxi["alert_gxi"],
        "alert_d": drv["alert_d"],
        "s0_degraded": dec["s0_degraded"],
        "action_codes": [a["code"] for a in dec["actions"]],
        "order_ids": [o["order_id"] for o in dec["orders"]],
    })
    for o in dec["orders"]:
        emit("ORDER_ISSUED", d_id, {
            "order_id": o["order_id"],
            "type": o["type"],
            "priority": o["priority"],
            "response_h": o["response_h"],
            "confirm": o["confirm"],
            "actions": o["actions"],
        })

    first = events[0] if events else None
    return {
        "profile_hash": ph,
        "snapshot_hash": sh,
        "decision_hash": dh,
        "event_count": len(events),
        "head_hash": events[-1]["hash"] if events else GENESIS,
        "clock": (
            {"source": first["clock_source"], "quality": first["clock_quality"]} if first else None
        ),
        "events": events,
    }


def verify_chain(events: list[dict[str, Any]]) -> bool:
    """校验哈希链：seq 连续递增、prev_hash 衔接、hash 可复算、type 合法。"""
    prev = GENESIS
    for i, ev in enumerate(events, 1):
        if ev.get("seq") != i:
            return False
        if ev.get("type") not in EVENT_TYPES:
            return False
        if ev.get("prev_hash") != prev:
            return False
        if ev.get("hash") != event_hash(ev):
            return False
        prev = ev["hash"]
    return True
