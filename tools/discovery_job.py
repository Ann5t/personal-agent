"""One server-owned discovery pass. Only use with a project authorized for model access."""
from datetime import datetime
import hashlib
import json
import os
import re
import sys
import time

from explore import ask, sourced, public_host
from memory_discovery import plan, open_reader, RECALL, NoProgress, metered, NoAllowance
from notification_review import review

FIND = """按公开检索词自主联网研究，查阅原始来源。这里收集有独立价值的候选，不作个人通知决定。
即使没赶上原来的时机，内容本身若有可用价值也可保留。发布早晚不等于用户知不知道。
首次独立搜索后，若有必要回看过去发表过的公开来源来补证，可返回 recall_sources 为 true。不要为了复用而放弃新来源。\n只返回 {"items":[{"title":"具体简短标题","text":"直接讲清是什么、有何用、条件和不确定性，用自然中文，避免行话","urls":["原始公开来源"]}],"next":"下次合适检查的带时区 ISO 时间"}。允许空数组。"""


def run(reader, delivered, call=ask, *, feedback=(), already_delivered=None):
    experiment_format = os.environ.get("PA_LAB_FORMAT")
    def local_decision(prompt, payload, live):
        if experiment_format and not live and prompt.startswith(RECALL):
            prompt += ("\n仅在已有明确证据表明一个小实验有助于当前问题时，才可在最后的决定中"
                       "另附 experiment 对象和逐字 evidence。可只做实验或什么都不做。只用合成数据，"
                       "不要嵌入私人原文、个人资料、文件或密钥。inputs 为空数组，fixed 为 false，"
                       "最多 24 轮，每轮最多 30 秒，设置有限的数字目标。程序和实验数据不交给联网环节。"
                       + experiment_format)
        return call(prompt, payload, live)

    p = plan(reader, call=local_decision, known=delivered, feedback=feedback)
    decision = p["decision"]
    # plan() verified every quote against the exact user turn. Match that
    # evidence before any web request, regardless of the proposed new title.
    evidence = [(ref["id"], hashlib.sha256(" ".join(ref["quote"].split()).encode()).hexdigest())
                for ref in decision.get("evidence", [])]
    if evidence and already_delivered and all(already_delivered(*pair) for pair in evidence):
        return dict(items=[], next=None, usage=p["usage"])
    experiment = decision.get("experiment") if experiment_format and decision.get("evidence") else None
    costs = list(p["usage"])
    items = []
    if decision["search"]:
        terms = decision["queries"]
        if not isinstance(terms, list) or not all(
                isinstance(t, str) and t.strip() and not re.search(
                    r"(?i)://|@|sk-|[\\/]|验证码|密钥|\d{8,}", t) for t in terms):
            raise ValueError("unsafe terms")
        result, actions, usage = call(FIND, dict(now=datetime.now().astimezone().isoformat(),
                                                public_queries=terms), True)
        costs.append(usage)
        if any(a.get("type") == "search" for a in actions):
            items = [m for m in result["items"] if sourced(m) and m.get("title", "").strip()
                     and all(public_host(url) for url in m["urls"])]
        decision = result
        if result.get("recall_sources") is True and any(a.get("type")=="search" for a in actions):
            # Send only public origins from previously delivered citations. Never
            # forward message bodies, private paths or credentials to the web step.
            hosts=sorted({host for message in delivered for line in message.splitlines()
                          if (host:=public_host(line.strip()))})
            if hosts:
                supplement, extra, use=call(FIND, dict(now=datetime.now().astimezone().isoformat(),
                    public_queries=terms, public_domains=hosts),True)
                costs.append(use)
                if any(a.get("type")=="search" for a in extra):
                    items.extend(m for m in supplement["items"] if sourced(m) and m.get("title","").strip()
                                 and all(public_host(url) for url in m["urls"]) and m not in items)
    if items:
        report = review([m["text"] for m in items], reader, call, delivered=delivered,
                        feedback=feedback)
        costs.extend(report["usage"])
        items = [items[v["id"]] for v in report["votes"] if v["send"]]
    stamp = decision.get("next") or p["decision"].get("next")
    due = int(datetime.fromisoformat(stamp).timestamp()) if stamp else None
    if p["count"] and (not due or due <= time.time()):
        raise ValueError("invalid schedule")
    outcome = dict(items=items, next=due, usage=costs)
    if items:
        outcome.update(evidence=evidence, next=None)
    elif isinstance(experiment, dict):
        outcome["experiment"] = experiment
    return outcome


def from_inbox(reader, inbox, call=ask, *, already_delivered=None):
    # Only the original finding and an explicit vote from this scope. Opening,
    # replying or reading a task never substitutes for feedback.
    delivered = [item["text"] for item in inbox]
    feedback = [dict(message=i, value=item["feedback"]) for i, item in enumerate(inbox)
                if item["feedback"] in ("useful", "less")]
    return run(reader, delivered, call, feedback=feedback, already_delivered=already_delivered)


if __name__ == "__main__":
    if hasattr(os,"nice"):
        os.nice(10)
    binary, db, project = sys.argv[1:]
    import sqlite3
    from pathlib import Path
    with open_reader(binary, db, int(project)) as reader, sqlite3.connect(
            Path(db).resolve().as_uri()+"?mode=ro", uri=True) as connection:
        # Retain usage on an interrupted lookup without publishing drafts.
        calls = []

        def authorized_call(prompt, payload, live):
            grant = connection.execute("SELECT revision FROM follows WHERE project=? AND allowed=1",
                                       (int(project),)).fetchone()
            if (not grant or str(grant[0]) != os.environ.get("PA_SCOPE_REVISION")
                    or connection.execute("SELECT 1 FROM turns WHERE state='running' LIMIT 1").fetchone()):
                # The owner polls again when the foreground task yields.
                raise SystemExit(75)
            result = metered(reader.quota, ask, prompt, payload, live)
            calls.append(result[2])
            return result

        def delivered(turn, digest):
            return connection.execute("SELECT 1 FROM delivered_evidence WHERE project=? AND turn=? AND digest=?",
                                      (int(project), turn, digest)).fetchone() is not None

        try:
            outcome = from_inbox(reader, json.load(sys.stdin), authorized_call, already_delivered=delivered)
        except NoProgress:
            outcome = dict(paused="history", usage=calls)
        except NoAllowance:
            outcome = dict(paused="quota", usage=calls)
        print(json.dumps(outcome))
