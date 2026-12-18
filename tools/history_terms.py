"""Local-only term statistics from one explicitly selected Codex transcript."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re


def user_texts(lines):
    for line in lines:
        item = json.loads(line)
        data = item.get("payload") or {}
        if item.get("type") != "response_item" or data.get("role") != "user":
            continue
        body = "\n".join(c.get("text", "") for c in data["content"] if c.get("type") == "input_text")
        if body.startswith("<send_user_message_question_reply>"):
            try:
                body = "\n".join(x["answer"] for x in json.loads(body.split(">",1)[1].split("</",1)[0]))
            except (KeyError, ValueError, TypeError):
                continue
        body = body.split("## My request:")[-1]
        if "交接" in body or body.lstrip().startswith("<"):
            continue
        body = re.sub(r"(?is)<response-annotations>.*?</response-annotations>|" + r"\x60{3}.*?\x60{3}", "", body)
        body = re.sub(r"(?i)https?\\?:\S+|sk-[\w-]+|[^\s]+@[^\s]+|[A-Z]:[\\/]\S+|\d{5,}", "", body)
        if body.strip():
            yield body.strip()


def aggregate(bodies, tokenize):
    counts = Counter()
    groups = []
    n = 0
    for body in bodies:
        n += 1
        group = {word.lower() for word, tag in tokenize(body)
                       if (tag in {"n","ns","vn","nz","nt","i"} and re.fullmatch("[一-鿿]{2,6}", word))
                       or (tag == "eng" and re.fullmatch("[A-Za-z]{2,14}", word))}
        counts.update(group)
        groups.append(group)
    terms = {w: c for w, c in sorted(counts.items()) if c >= 2}
    return {"messages": n, "terms": terms,
            "cooccurrence": [sorted(g.intersection(terms)) for g in groups if g.intersection(terms)]}


if __name__ == "__main__":
    import jieba.posseg
    parser = argparse.ArgumentParser()
    parser.add_argument("file", type=Path)
    args = parser.parse_args()
    with args.file.open(encoding="utf8") as lines:
        print(json.dumps(aggregate(user_texts(lines), jieba.posseg.cut), ensure_ascii=False))
