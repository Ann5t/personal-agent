"""Summarise one local task without forwarding log lines or relying on clock sync."""
from pathlib import Path
import json
import re
import sys

TAG = re.compile(r"[0-9a-f]{16}")
VERSION = re.compile(r"[0-9]{1,5}\.[0-9]{1,5}\.[0-9]{1,5}(?:-preview\.[0-9]{1,5})?")
PLATFORMS = {"windows": "Windows", "linux": "Linux", "android": "Android",
             "macos": "macOS", "ohos": "HarmonyOS"}
STATES = {"complete": "已完成", "failed": "未完成", "interrupted": "已中断"}
REASONS = {"login_required": "请检查登录", "limited": "用量受限", "upstream": "模型服务不可用",
           "context_full": "上下文已满", "unacknowledged": "未确认启动"}
CLIENT = {"submit", "accepted", "rejected", "attached_running", "result_visible"}
EXECUTOR = {"executor_offer", "executor_start", "executor_finished", "executor_sent",
            "executor_error", "executor_incomplete"}
SERVICE = {"send", "queued", "dequeued", "start", "web", "web_done", "reply", "retry",
           "compute", "compute_read", "dispatched", "computed", "compute_unconfirmed",
           "last_call", "usage_snapshot",
           "task_usage", "task_usage_partial",
           "history_read", "material_read", "rebuilt", "guided", "stopping", "stop_failed",
           *STATES, *REASONS}


def number(v):
    return v if type(v) is int and 0 <= v < 2**63 else None


def read_log(path):
    """Read a bounded rotation. Incomplete writes and future fields are not evidence."""
    if not path.is_file() or path.stat().st_size > 2 * 1024 * 1024:
        return
    with path.open("rb") as f:
        for data in f.read(2 * 1024 * 1024).splitlines():
            if len(data) > 4096:
                continue
            try:
                row = json.loads(data)
            except (ValueError, UnicodeError, RecursionError):
                continue
            if not isinstance(row, dict):
                continue
            tag, event = row.get("trace"), row.get("event")
            if not (isinstance(tag, str) and TAG.fullmatch(tag) and isinstance(event, str)):
                continue
            if event in CLIENT:
                role = "客户端"
            elif event in SERVICE:
                role = "主服务"
            elif event in EXECUTOR:
                role = "计算端"
            else:
                continue
            version, os = row.get("version"), row.get("os")
            yield {"tag": tag, "event": event, "role": role,
                   "platform": PLATFORMS.get(os, "未知") if isinstance(os, str) else "未知",
                   "version": version if isinstance(version, str) and VERSION.fullmatch(version) else "未知",
                   **{k: number(row.get(k)) for k in ("ms", "tokens", "process_rss_kib")}}


def logs(base, extra):
    seen = set()
    for current in (base/"data/events.jsonl", base/"executor/events.jsonl", *extra):
        for path in (current.with_suffix(".previous"), current):
            key = path.resolve()
            if key not in seen:
                seen.add(key)
                yield from read_log(path)


def display(value, unit=""):
    return f"{value:,}{unit}" if value is not None else "未知"


def calculation_evidence(items):
    # A turn can have multiple calls or duplicate tool responses. These events
    # are observations, not unique runs. Never infer delivery from executor_sent.
    events = {row["event"] for row in items}
    if "computed" in events:
        yield "计算结果已确认（至少一项）。"
    if "compute_unconfirmed" in events:
        # This stage also covers a rejected request or an unsuccessful program.
        yield "计算结果未确认或请求未成功（至少一项）。请先核对原对话的计算记录，避免重复执行。"
    if not events.intersection({"computed", "compute_unconfirmed"}) and events.intersection(
            EXECUTOR | {"compute", "compute_read", "dispatched"}):
        yield "计算结果未知，缺少主服务结果记录。"


def report(rows, tag):
    if not TAG.fullmatch(tag):
        raise ValueError("请使用任务经过中的 16 位诊断编号")
    items = [row for row in rows if row["tag"] == tag]
    if not items:
        raise ValueError("未找到该编号。请检查记录是否已轮转，或补充其他设备的日志。")
    lines = [f"任务 {tag}"]
    for role in ("客户端", "主服务", "计算端"):
        group = [r for r in items if r["role"] == role]
        if not group:
            lines.append(f"{role}  未提供记录")
            continue
        platforms = sorted({r["platform"] + " " + r["version"] for r in group})
        rss = max((r["process_rss_kib"] for r in group if r["process_rss_kib"] is not None), default=None)
        lines.append(f"{role}  {'、'.join(platforms)}  进程内存采样最大值 {display(rss, ' KiB')}")
        events = [r["event"] for r in group]

        def latest(event, key="ms"):
            return next((r[key] for r in reversed(group) if r["event"] == event), None)

        if role == "客户端":
            receipt = "已拒绝" if "rejected" in events else "已确认" if "accepted" in events else "未知"
            lines.append(f"  发送回执 {receipt}  等待 {display(latest('accepted'), ' ms')}")
            if "attached_running" in events:
                lines.append("  连接时任务仍在进行")
            if "result_visible" in events:
                lines.append("  已显示回复末尾")
        elif role == "主服务":
            end = next((e for e in reversed(events) if e in STATES), None)
            reason = next((REASONS[e] for e in reversed(events) if e in REASONS), "")
            first = next((r["ms"] for r in group if r["event"] == "reply"), None)
            lines.append(f"  回复{STATES.get(end, '结束状态未知')} {reason}".rstrip())
            lines.append(f"  首次输出 {display(first, ' ms')}  任务耗时 {display(latest(end), ' ms')}")
            # These are observed events only. Earlier rotations may be missing.
            lines.append(f"  记录内搜索 {events.count('web')} 次  重试 {events.count('retry')} 次  "
                         f"派发计算 {events.count('dispatched')} 次")
            # The service writes a running task subtotal. Repeated logs are snapshots, not increments.
            usage = next((r for r in reversed(group)
                          if r["event"] in ("task_usage", "task_usage_partial")), None)
            if usage is not None and usage["tokens"] is not None:
                label = "（记录不全）" if usage["event"] == "task_usage_partial" else ""
                lines.append(f"  本次任务 {display(usage['tokens'])} token{label}")
            else:
                lines.append("  本次任务用量未知")
            lines.append(f"  最近一次模型调用 {display(latest('last_call', 'tokens'))} token  "
                         f"会话累计快照 {display(latest('usage_snapshot', 'tokens'))} token")
        else:
            elapsed = [display(r["ms"], " ms") for r in group if r["event"] == "executor_finished"]
            lines.append(f"  隔离执行用时 {'、'.join(elapsed) if elapsed else '未知'}")
            lines.append(f"  发出结果 {events.count('executor_sent')} 次  "
                         f"执行出错 {events.count('executor_error')} 次  通信未完成 {events.count('executor_incomplete')} 次")
    lines.extend(calculation_evidence(items))
    return "\n".join(lines)


def main(base, args):
    if args:
        extra = [Path(p) for p in args[1:]]
        if any(not p.is_file() or p.stat().st_size > 2 * 1024 * 1024 for p in extra):
            raise ValueError("请提供各设备的单份 events.jsonl 日志")
        print(report(logs(base, extra), args[0]))
        return
    tags = dict.fromkeys(r["tag"] for r in logs(base, []) if r["event"] in ("start", "dequeued"))
    if not tags:
        raise ValueError("当前日志中没有任务，完成新任务后再试")
    print("本机任务编号（最新在前），用 pa trace 编号 查看")
    print("\n".join(reversed(tags)))


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1]), sys.argv[2:])
    except ValueError as exc:
        sys.exit(str(exc))
    except (OSError, RuntimeError):
        sys.exit("无法读取诊断文件，请检查权限")
