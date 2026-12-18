"""Blind, order-swapped preference smoke test for two public candidate sets."""
from explore import ask

RUBRIC = """只评审两个候选结果的表达与决策，不联网，不推定事实已核实。
考虑已知反馈、增量价值、时间窗口、行动成本和不确定性。允许不发。
返回 {"choice":"A或B或tie或neither","reason":"引用具体差异"}。"""


def compare(context, first, second, call=ask):
    votes = []
    for a, b in ((first, second), (second, first)):
        vote, actions, _ = call(RUBRIC, dict(context=context, A=a, B=b), False)
        if actions or vote["choice"] not in ("A", "B", "tie", "neither") or not vote["reason"].strip():
            raise ValueError("invalid review")
        votes.append(vote)
    normalized = {"A": "B", "B": "A"}.get(votes[1]["choice"], votes[1]["choice"])
    return (normalized if votes[0]["choice"] == normalized else "unstable"), votes
