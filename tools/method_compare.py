"""Local operator only. By default this runs one deterministic, offline baseline."""
import argparse
import contextlib
import json
import math
import unicodedata
import os
from pathlib import Path
import platform
import sqlite3
import sys
import time

import method_exam as exam
import private_model

FORMAT = 1
PREVIEW = Path(__file__).with_name("preview-version").read_text("ascii").strip()


def check_limit(maximum, data):
    needed = 4 * len(data["cases"])
    if maximum != needed:
        raise ValueError(f"将发起 {needed} 次独立请求。核对后用 --calls {needed} 显式选择")


def recordable(data):
    held = [c for c in data["cases"] if c["kind"] == "holdout"]
    public = json.loads(Path(__file__).with_name("notification-cases.json").read_text(encoding="utf-8"))
    sample = {d for c in public["cases"] for d in exam.identities(c)}
    if sample.intersection(d for c in held for d in exam.identities(c)):
        return False
    return (data.get("demonstration") is False and len(held) < len(data["cases"]) and
            {c["key"]["decision"] for c in held} == {"apply", "skip", "clarify"})


def reserve(db, data, *, check_only=False):
    known, fresh = exam.validate(data)
    with db:
        db.execute("BEGIN IMMEDIATE")
        if any(db.execute("SELECT 1 FROM method_seen WHERE digest=?", (key,)).fetchone()
               for key in fresh):
            raise ValueError("保留题的组、提问或来源曾经用过，请移入回归组")
        if check_only:
            return
        db.executemany("INSERT OR IGNORE INTO method_seen(digest) VALUES(?)",
                       ((key,) for key in known | fresh))


def read_card(db, note, expected):
    if (db.execute("PRAGMA user_version").fetchone() != (5,) or not db.execute(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='runtime'").fetchone()):
        raise ValueError("对照测试仅适用于当前预览版")
    marker = db.execute("SELECT service,restore_review FROM runtime WHERE id=1").fetchone()
    if not marker or marker[0] != PREVIEW:
        raise ValueError("对照测试仅适用于当前预览版")
    if marker[1] is not None:
        raise ValueError("恢复副本还没有核对")
    entry = db.execute("""SELECT n.fingerprint,n.body,n.version,n.revision,n.project,t.prompt,e.service,e.model
        FROM available_methods n JOIN turns t ON t.seq=n.turn CROSS JOIN runtime e
        WHERE n.id=? AND n.active=n.id AND n.policy IN ('trial','project')""", (note,)).fetchone()
    if not entry or entry[0] != expected or entry[7] != private_model.MODEL or entry[4] <= 0:
        raise ValueError("请在项目原对话选定试用版本，核对编号、版本校验值和服务配置")
    card = json.loads(entry[1])
    card.pop("source", None)
    card.pop("service", None)
    stamp = dict(note=note, fingerprint=expected, version=entry[2], revision=entry[3],
                 project=entry[4], service=entry[6], model=entry[7])
    return card, stamp, entry[5]


def replays(db, note, data):
    """Bind only a reproduced failing input to its own decision.

    Questions are compared locally. Never add former questions, feedback,
    correct answers or failure identifiers to the material sent to a model.
    """
    inputs = list(db.execute("""SELECT revision,turn,prompt FROM method_replay_inputs
                                WHERE note=? ORDER BY revision""", (note,)))
    known = {exam.normalized(row[2]) for row in inputs}
    matched = set()
    for case in data["cases"]:
        turn = case.get("recheck_turn")
        if case["kind"] == "holdout":
            if turn is not None or exam.normalized(case["question"]) in known:
                raise ValueError("有过失败反馈的问题仅能作为回归题")
            continue
        # Do not erase signs, decimal points, case, or units when recognizing
        # a replay. Collisions in the looser holdout test must not clear it.
        eligible = [(rev, seq) for rev, seq, text in inputs
                    if text.strip() == case["question"].strip()]
        if turn is not None:
            if type(turn) is not int or not any(seq == turn for _, seq in eligible):
                raise ValueError("复测题目与原消息或当前可见范围不符")
            eligible = [pair for pair in eligible if pair[1] == turn]
        if len({seq for _, seq in eligible}) == 1:
            matched.update(rev for rev, _ in eligible)
    return sorted(matched)


def save(db, stamp, result, checksum, data, matched):
    with db:
        db.execute("BEGIN IMMEDIATE")
        _, latest, _ = read_card(db, stamp["note"], stamp["fingerprint"])
        if stamp != latest or matched != replays(db, stamp["note"], data):
            raise ValueError("运行时方法、项目或决定已变化。记录仅留在本机，不登记")
        report = db.execute("""INSERT INTO method_exams(
            note,fingerprint,version,service,model,receipt,held,improved,errors,summary)
            VALUES(:note,:fingerprint,:version,:service,:model,:receipt,:held,:improved,:errors,:summary)""",
            dict(stamp, receipt=checksum, held=result["held"], improved=result["improved"],
                 errors=result["errors"], summary=json.dumps(result["arms"], ensure_ascii=False)))
        if result["qualified"]:
            db.executemany("INSERT INTO method_retests(exam,revision) VALUES(?,?)",
                           ((report.lastrowid, revision) for revision in matched))


def _name(value):
    return (isinstance(value, str) and bool(value) and value.strip() == value
            and all(unicodedata.category(c) != "Cc" for c in value))


def windows(raw):
    if (not isinstance(raw, dict) or raw.get("ordinaryUsageAllowed") is not True
            or not _name(raw.get("accountId"))):
        raise ValueError("无法确认普通套餐额度")
    groups = raw.get("rateLimitsByLimitId")
    if groups is None:
        single = raw.get("rateLimits")
        if not isinstance(single, dict) or not _name(single.get("limitId")):
            raise ValueError("缺少额度分组")
        groups = {single["limitId"]: single}
    if not isinstance(groups, dict) or not groups or not all(map(_name, groups)):
        raise ValueError("缺少额度分组")
    observed = []
    now = time.time()
    for k, group in sorted(groups.items()):
        if (not isinstance(group, dict) or k == raw["accountId"]
                or group.get("limitId") not in (None, k)
                or group.get("spendControlReached") is not False
                or group.get("rateLimitReachedType") is not None):
            raise ValueError("模型分组额度不明或已受限")
        cap = group.get("individualLimit")
        if cap is not None and (not isinstance(cap, dict) or cap.get("limit") != "unlimited"):
            raise ValueError("消费上限待确认")
        count = len(observed)
        for slot in ("primary", "secondary"):
            if slot not in group:
                raise ValueError("缺少用量窗口")
            w = group[slot]
            if w is None:
                continue
            if not isinstance(w, dict):
                raise ValueError("用量窗口无效")
            p, reset, minutes = (w.get(field) for field in
                                 ("usedPercent", "resetsAt", "windowDurationMins"))
            if not (type(p) in (int, float) and 0 <= p < 100 and math.isfinite(p)
                    and type(reset) is int and now < reset < 2**63
                    and type(minutes) is int and 0 < minutes < 2**63):
                raise ValueError("没有可核实的有效窗口")
            observed.append(dict(bucket=k, slot=slot, used=p, resets=reset, minutes=minutes))
        if len(observed) == count:
            raise ValueError("缺少用量窗口")
    return observed


def named_calls(home, commit_cases=None):
    account = None

    def ask(packet, model, effort):
        limits = {}

        def observe(phase, raw):
            nonlocal account, commit_cases
            checked = windows(raw)
            active = raw.get("accountId")
            if not active or (account is not None and account != active):
                raise ValueError("会话账号已变更或无法核实")
            account = active
            limits[phase] = checked
            if phase == "before" and commit_cases is not None:
                # The same account and limits have just been checked. Recheck
                # and reserve atomically before any question leaves the host.
                commit_cases()
                commit_cases = None

        nonlocal commit_cases
        try:
            response, usage = private_model.ask(exam.FORMAT, packet, model=model, effort=effort,
                                                home=home, observe=observe)
        except InterruptedError:
            # If a transport dies without reporting a phase, assume exposure.
            if commit_cases is not None:
                commit_cases()
                commit_cases = None
            raise
        if set(limits) != {"before","after"}:
            raise ValueError("用量回执不完整")
        return response, dict(usage, windows=limits)
    return ask

def compare(args):
    if args.cases.stat().st_size > 3 * 1024 * 1024:
        raise ValueError("题本超过 3 MiB，请单独准备较小的独立试题集")
    data = json.loads(args.cases.read_text(encoding="utf-8-sig"))
    live = args.calls is not None
    register = any((args.db, args.note, args.fingerprint))
    if live:
        check_limit(args.calls, data)
        if not (args.strong and args.light and args.home and args.home.is_absolute()
                and args.home.is_dir() and args.light != private_model.MODEL):
            raise ValueError("指定独立的 --home 绝对路径、--strong 模型和不同的 --light 模型")
        if args.home.resolve() == (Path.home()/".codex").resolve():
            raise ValueError("请使用独立登录目录")
    elif any((args.strong, args.light, args.home, register)):
        raise ValueError("离线模式仅接收题本和报告路径。调用模型需要 --calls")
    if register and not (args.note and args.fingerprint and args.db and args.db.is_file()
                         and recordable(data)):
        raise ValueError("登记需要本机 --db、--note、--fingerprint、已知回归题和三种独立判断题。示例不能登记")
    with contextlib.ExitStack() as stack:
        stamp, db = {}, None
        if register:
            lock = args.db.with_name(f"chat-{PREVIEW}.lock")
            if args.db.name != "chat.sqlite3" or not lock.is_file() or lock.is_symlink() or args.db.is_symlink():
                raise ValueError("请选择本版服务建立的工作库")
            db = stack.enter_context(contextlib.closing(sqlite3.connect(
                args.db.resolve().as_uri() + "?mode=rw", uri=True)))
            card, stamp, origin = read_card(db, args.note, args.fingerprint)
            data["method"] = card
            if any(exam.normalized(case["question"]) == exam.normalized(origin)
                   for case in data["cases"] if case["kind"] == "holdout"):
                raise ValueError("原对话的提问不能当作独立测试")
        exam.validate(data)
        matched = replays(db, args.note, data) if register else []
        header = dict(format=FORMAT, time=int(time.time()), version=data["revision"],
                      set_digest=exam.digest(data), method_digest=exam.digest(data["method"]),
                      instruction_digest=exam.digest(exam.FORMAT), stamp=stamp,
                      os=platform.system(), architecture=platform.machine(), python=platform.python_version(),
                      driver=exam.digest([Path(p).read_text(encoding="utf-8")
                                          for p in (__file__, exam.__file__, private_model.__file__)]))
        f = stack.enter_context(open(args.report, "x", encoding="utf-8", newline="\n",
            opener=lambda path, flags: os.open(path, flags, 0o600)))

        def write(row):
            print(json.dumps(row, ensure_ascii=False, allow_nan=False), file=f, flush=True)

        write(header)
        if register:
            reserve(db, data, check_only=True)
        commit = (lambda: reserve(db, data)) if register else None
        ask = named_calls(args.home, commit) if live else None
        rows = exam.run(data, args.light, args.strong, ask, write)
        result = exam.summary(data, rows)
        checksum = exam.digest([header, rows, result])
        write(dict(result=result, errors=[r["errors"] for r in rows], checksum=checksum))
        os.fsync(f.fileno())
        if register:
            if any("usage_unknown" in r["errors"] for r in rows):
                raise ValueError("缺少用量。保存原始结果，但不登记本次成绩")
            save(db, stamp, result, checksum, data, matched)
        for name, a in result["arms"].items():
            print(f'{name:<8} {a["passed"]}/{a["total"]}  {a["tokens"]} tokens  '
                  f'{a["elapsed_ms"]} ms  {a["misses"]}')
        print("本机已登记，回到原对话刷新方法详情。" if register else "仅作对照，未登记。")
        print(checksum)


def verify(report):
    with report.open(encoding="utf-8") as stream:
        header, *rows, final = [json.loads(line) for line in stream]
    for row, errors in zip(rows, final["errors"], strict=True):
        row["errors"] = errors
    actual = exam.digest([header, rows, final["result"]])
    if not header or not rows or actual != final["checksum"]:
        raise ValueError("报告不完整或内容发生变化")
    return actual


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cases", nargs="?", type=Path)
    parser.add_argument("--check", type=Path, help="read back a saved report offline")
    parser.add_argument("report", nargs="?", type=Path)
    parser.add_argument("--calls", type=int, help="explicitly authorize 4 * case count model requests")
    parser.add_argument("--strong")
    parser.add_argument("--light")
    parser.add_argument("--home", type=Path, help="dedicated, already signed in CODEX_HOME")
    parser.add_argument("--db", type=Path, help="local service chat.sqlite3, for a new private exam")
    parser.add_argument("--note", type=int)
    parser.add_argument("--fingerprint")
    try:
        args = parser.parse_args()
        if args.check:
            print(verify(args.check))
        elif args.cases and args.report:
            compare(args)
        else:
            parser.error("需要题本和新报告路径")
    except (ValueError, TypeError, KeyError, OSError, sqlite3.Error) as error:
        print(f"对照中止，未自动重试。{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
