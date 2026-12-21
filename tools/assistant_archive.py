#!/usr/bin/env python3
"""Prepare a user-selected, portable history archive without a model or a network."""
from __future__ import annotations

import argparse
from collections import Counter
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import io
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from zipfile import ZIP_STORED, BadZipFile, ZipFile, is_zipfile

FORMAT = "personal-agent-history/1"
SOURCE_LIMIT = 512 * 1024 * 1024
ENTRY_LIMIT = 4 * 1024 * 1024
FILE_LIMIT = 256 * 1024 * 1024
PACKAGE_LIMIT = 2 * 1024 * 1024 * 1024
ROLES = {"user": "user", "human": "user", "assistant": "assistant", "model": "assistant"}
EXTRA_KINDS = {"project", "chat", "message", "memory", "task", "plugin", "setting", "file"}
REDACT = [
    re.compile(r"-----BEGIN [^-]*PRIVATE KEY-----.*?(?:-----END [^-]*PRIVATE KEY-----|\Z)", re.S),
    # An ASCII token can directly touch Chinese words on either side.
    re.compile(r"(?ai)\b(?:sk-[a-z0-9_-]{8,}|gh[pousr]_[a-z0-9_]{12,}|github_pat_[\w-]{10,}|"
               r"AKIA[A-Z0-9]{16}|xox[baprs]-[a-z0-9-]{8,}|eyJ[\w-]{6,}\.[\w-]{6,}\.[\w-]{4,})\b"),
    re.compile(r"(?i)\b(?:bearer|basic)\s+[a-z0-9=_./+-]{6,}"),
    re.compile(r"""(?i)(?:\b(?:api[_ -]?key|access[_-]?token|refresh[_-]?token|password|passwd|secret|authorization|cookie|token)\b|密码|密钥|令牌)["']?\s*[:=：]\s*["']?[^,\n;，。}]+"""),
    re.compile(r"(?i)https?://[^\s/]+:[^\s/@]+@[^\s]+"),
    re.compile(r"(?i)\b(?:pa1|px1)\s+\S+\s+\S+\s+\S+"),
]
PRIVATE_NAMES = {"auth.json", "credentials", "credentials.json", "cookies", "cookies.sqlite",
                 "keychain", "id_rsa", "id_ed25519", "login data", "secrets.json"}


def encoded(o):
    return json.dumps(o, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def stable(*parts):
    return hashlib.sha256(encoded(parts)).hexdigest()


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def redact(s):
    for pattern in REDACT:
        s = pattern.sub("[已隐去]", s)
    return s.replace("\x00", "")


def safe_id(s):
    s = str(s) if s is not None else ""
    return s if len(s.encode()) <= 512 and redact(s) == s and s.isprintable() else stable(s) if s else ""


def readable_file(path):
    name = path.name.lower()
    require(not path.is_symlink() and path.is_file(), "Use a regular file, not a link or folder")
    require(name not in PRIVATE_NAMES and not name.startswith(".env")
            and path.suffix.lower() not in {".p12", ".pem", ".key", ".pfx", ".jks", ".kdbx"},
            "Credential files are not supported")


@contextmanager
def source(path):
    readable_file(path)
    if is_zipfile(path):
        with ZipFile(path) as data:
            selected = [i for i in data.infolist()
                        if re.fullmatch(r"(?:[^/]+/)?conversations(?:-\d+)?\.json", i.filename)]
            sessions = [i for i in data.infolist()
                        if re.fullmatch(r"session(?:\.v\d+)?\.jsonl", i.filename)]
            require(not sessions or (len(sessions) == 1 and not selected), "Select one root session")
            selected.extend(sessions)
            require(selected and sum(i.file_size for i in selected) <= SOURCE_LIMIT,
                    "Select conversations.json or a smaller export")
            # The archive is never extracted. No hidden metadata or unrelated files.
            def read():
                for i in selected:
                    with data.open(i) as item:
                        yield io.TextIOWrapper(item, encoding="utf-8-sig"), i.filename.endswith(".jsonl")
            yield read()
    else:
        require(path.stat().st_size <= SOURCE_LIMIT, "Split this input into smaller files")
        with path.open(encoding="utf-8-sig") as f:
            yield [(f, path.suffix.lower() == ".jsonl")]


def conversations(stream):
    """Decode the top-level array incrementally, preserving each complete message tree."""
    chunk = stream.read(65536)
    if not chunk.lstrip().startswith("["):
        o = json.loads(chunk + stream.read())
        if isinstance(o, dict) and isinstance(o.get("conversations"), list):
            yield from o["conversations"]
        else:
            yield o
        return
    decoder = json.JSONDecoder()
    chunk = chunk.lstrip()[1:]
    first = True
    while True:
        chunk = chunk.lstrip()
        if not chunk:
            chunk = stream.read(65536)
            require(chunk, "Incomplete conversations array")
            continue
        if chunk.startswith("]"):
            require(not (chunk[1:].strip() or stream.read().strip()), "Trailing data")
            return
        if not first:
            require(chunk.startswith(","), "Invalid conversations array")
            chunk = chunk[1:]
        first = False
        while True:
            chunk = chunk.lstrip()
            try:
                obj, end = decoder.raw_decode(chunk)
                break
            except json.JSONDecodeError:
                more = stream.read(max(65536, min(len(chunk), 4 * 1024 * 1024)))
                require(more, "Invalid or incomplete conversation")
                chunk += more
        yield obj
        chunk = chunk[end:]


def contents(msg):
    """Yield author-visible text only. Reasoning, tool calls, system and developer data stay out."""
    if not isinstance(msg, dict):
        return
    meta = msg.get("metadata") or {}
    if isinstance(meta, dict) and meta.get("is_visually_hidden_from_conversation"):
        return
    if msg.get("channel") in ("analysis", "commentary") or msg.get("recipient") not in (None, "all"):
        return
    if isinstance(msg.get("fragments"), list):
        for i, frag in enumerate(msg["fragments"]):
            if not isinstance(frag, dict):
                continue
            role = {"REQUEST": "user", "RESPONSE": "assistant"}.get(frag.get("type"))
            if role and isinstance(frag.get("content"), str):
                yield str(i), role, frag["content"]
        return
    author = msg.get("author") or {}
    who = author.get("role") if isinstance(author, dict) else author
    role = ROLES.get(str(who or msg.get("role") or msg.get("sender", "")).lower())
    if not role:
        return
    content = msg.get("content", msg.get("text", ""))
    if isinstance(content, dict):
        if content.get("content_type") not in (None, "text", "multimodal_text"):
            return
        content = content.get("parts", content.get("text", ""))
    if isinstance(content, list):
        content = "\n".join(p if isinstance(p, str) else p["text"] for p in content
                            if isinstance(p, str) or (isinstance(p, dict) and isinstance(p.get("text"), str)
                              and p.get("type") in (None, "text", "input_text", "output_text")))
    if isinstance(content, str) and content.strip():
        yield "", role, content


class Writer:
    def __init__(self, archive, records):
        self.archive, self.records = archive, records
        self.counts = Counter()
        self.skipped = Counter()
        self.seen = set()
        self.files = set()
        self.total = 0

    def record(self, kind, raw_id, **fields):
        obj = {"kind": kind, "id": safe_id(raw_id)}
        require(obj["id"] and kind in EXTRA_KINDS, "Check the kind and id of each record")
        for k in ("chat", "project", "parent", "node", "source_id", "role", "state", "at", "digest"):
            if fields.get(k) is not None:
                value = fields[k]
                if k == "at" and isinstance(value, (float, int)) and 0 < value < 4e12:
                    seconds = value if value < 1e11 else value / 1000
                    value = datetime.fromtimestamp(seconds, timezone.utc).isoformat().replace("+00:00", "Z")
                obj[k] = safe_id(value)
        for k in ("title", "text"):
            value = fields.get(k)
            if value is None:
                continue
            require(isinstance(value, str), "Titles and text must be strings")
            require(k != "title" or len(value.encode()) <= 8192, "Use a shorter title")
            obj[k] = redact(value)
            if obj[k] != value:
                self.skipped["redacted_fields"] += 1
        for k in ("selected", "full_chat", "bytes", "order"):
            if k in fields:
                x = fields[k]
                require(isinstance(x, bool) if k in ("selected", "full_chat") else type(x) is int and 0 <= x < 2**63,
                        "Invalid selection, length or order")
                obj[k] = x
        raw = encoded(obj)
        require(len(raw) <= ENTRY_LIMIT, "Split the oversized record")
        identity = hashlib.sha256(raw).digest()
        if identity in self.seen:
            self.skipped["duplicates"] += 1
            return
        self.seen.add(identity)
        self.total += 1 + len(raw)
        require(self.total <= PACKAGE_LIMIT, "Split the archive")
        self.counts[kind] += 1
        self.records.write(raw + b"\n")

    def history(self, data):
        require(isinstance(data, dict), "Expected a conversation object")
        mapping = data.get("mapping")
        seq = data.get("messages", data.get("chat_messages"))
        require(isinstance(mapping, dict) or isinstance(seq, list), "Unsupported conversation format")
        if not isinstance(mapping, dict):
            mapping = {}
            parent = ""
            for i, msg in enumerate(seq):
                require(isinstance(msg, dict), "Expected a message")
                uid = str(msg.get("id") or f"row-{i}")
                require(uid not in mapping, "Repeated message id")
                mapping[uid] = {"message": msg, "parent": parent}
                parent = uid
        title = data.get("title") or data.get("name") or "未命名对话"
        created = data.get("create_time") or data.get("inserted_at") or data.get("created_at")
        cid = data.get("conversation_id") or data.get("id") or data.get("uuid")
        if not cid:
            cid = stable(title, created, next(iter(mapping), ""), next(iter(mapping.values()), None))
            self.skipped["generated_ids"] += 1
        project = data.get("project_id") or data.get("gizmo_id") or ""
        archived = data.get("is_archived") or data.get("archived")
        self.record("chat", cid, title=title, at=created, project=project,
                    state="archived" if archived else "active", full_chat=True)
        chosen = set()
        leaf = str(data.get("current_node") or "")
        if leaf and leaf not in mapping:
            self.skipped["unknown_branch"] += 1
            leaf = ""
        elif not leaf and mapping:
            parents = {str(n.get("parent")) for n in mapping.values() if isinstance(n, dict)}
            leaves = [k for k in mapping if k not in parents]
            if len(leaves) == 1:
                leaf = leaves[0]
            else:
                self.skipped["ambiguous_branches"] += 1
        while leaf in mapping and isinstance(mapping[leaf], dict):
            require(leaf not in chosen, "Cyclic conversation")
            chosen.add(leaf)
            leaf = str(mapping[leaf].get("parent") or "")
        # Node order in a JSON object need not be chronological.
        ordered = []
        visited = set()
        for name in mapping:
            chain, active = [], set()
            while name in mapping and name not in visited:
                require(name not in active and isinstance(mapping[name], dict), "Invalid branch")
                active.add(name)
                chain.append(name)
                name = str(mapping[name].get("parent") or "")
            visited.update(chain)
            ordered.extend(reversed(chain))
        for i, node in enumerate(ordered):
            row = mapping[node]
            msg = row.get("message") or {}
            require(isinstance(msg, dict), "Invalid message object")
            parts = list(contents(msg))
            if not parts:
                if msg:
                    self.skipped["non_display_nodes"] += 1
                continue
            for fragment, role, value in parts:
                original = msg.get("id") or node
                self.record("message", stable(cid, node, original, fragment), chat=cid, project=project,
                            role=role, node=node, source_id=original, parent=row.get("parent"),
                            selected=node in chosen, order=i, at=msg.get("create_time") or msg.get("inserted_at")
                            or msg.get("created_at") or msg.get("timestamp"), text=value)
            meta = msg.get("metadata")
            files = meta.get("attachments") if isinstance(meta, dict) else None
            if isinstance(files, list):
                for a in files:
                    if isinstance(a, dict) and isinstance(a.get("name"), str):
                        self.skipped["missing_files"] += 1
                        self.record("file", stable(cid, node, a.get("id") or a["name"]), title=a["name"],
                                    source_id=a.get("id"),
                                    state="missing", chat=cid, project=project, node=node)

    def harness(self, header, stream):
        """Read the root of a selected Harness export. Never open child agent logs."""
        cid = header.get("id")
        require(cid and header.get("version") in (1, 2, 3, 4), "Unsupported Harness session")
        title, pending, total = "", None, 0

        def append(row):
            order, role, text, at = row
            self.record("message", stable(cid, order, role), chat=cid, role=role, source_id=order,
                        at=at, selected=True, order=order, text=text)

        for line in stream:
            if not line.strip():
                continue
            row = json.loads(line)
            require(isinstance(row, dict), "Invalid session event")
            kind = row.get("type")
            data = row.get("data")
            if kind in ("turn/start", "turn/end", "user/message") and pending:
                append(pending)
                total += 1
                pending = None
            if not isinstance(data, dict):
                continue
            if kind == "session/title" and isinstance(data.get("title"), str):
                title = data["title"]
            if row.get("surfaceOp") != "append" or kind not in ("user/message", "assistant/message"):
                continue
            user = kind == "user/message"
            if user and (not isinstance(data.get("source"), dict) or data["source"].get("kind") != "user"):
                continue
            msg = data if user else data.get("message")
            if not isinstance(msg, dict) or not isinstance(msg.get("content"), list):
                continue
            seq = row.get("seq")
            require(isinstance(seq, int) and seq >= 0, "Expected an event number")
            parts = [p for p in msg["content"] if isinstance(p, dict)]
            text = "\n\n".join(p["text"] for p in parts if p.get("type") == "text"
                                and isinstance(p.get("text"), str) and p["text"].strip())
            for i, part in enumerate(parts):
                if part.get("type") in ("file", "image") and isinstance(part.get("attachment"), dict):
                    a = part["attachment"]
                    self.skipped["missing_files"] += 1
                    self.record("file", stable(cid, seq, i), source_id=a.get("id"), chat=cid,
                                title=a.get("name") or a.get("filename") or "旧附件", state="missing")
            if user and text:
                if not title:
                    title = " ".join(redact(text).split())[:48]
                append((seq, "user", text, row.get("time")))
                total += 1
            if not user:
                if pending or any(p.get("type") == "tool-call" for p in parts):
                    self.skipped["non_display_nodes"] += 1
                pending = None if not text or any(p.get("type") == "tool-call" for p in parts) else (
                    seq, "assistant", text, row.get("time"))
        if pending:
            append(pending)
            total += 1
        require(total, "No visible messages in this Harness export")
        self.record("chat", cid, title=title or "未命名对话", at=header.get("createdAt"), state="active")

    def rollout(self, stream):
        cid, title, seen = None, None, 0
        for line in stream:
            if not line.strip():
                continue
            event = json.loads(line)
            require(isinstance(event, dict), "Invalid event")
            if not cid and event.get("type") == "session":
                self.harness(event, stream)
                return
            body = event.get("payload", {})
            if event.get("type") == "session_meta":
                require(not cid and isinstance(body, dict) and body.get("id"), "Invalid session metadata")
                cid = body["id"]
                created = event.get("timestamp")
                continue
            if event.get("type") != "event_msg" or not isinstance(body, dict):
                continue
            role = {"user_message": "user", "agent_message": "assistant"}.get(body.get("type"))
            value = body.get("message")
            if not role or not isinstance(value, str) or body.get("phase") == "commentary":
                continue
            require(cid, "Missing session id")
            if not title:
                title = " ".join(redact(value).split())[:48] or "未命名对话"
                self.record("chat", cid, title=title, at=created, state="active")
            seen += 1
            self.record("message", stable(cid, event.get("timestamp"), seen), chat=cid,
                        at=event.get("timestamp"), role=role, selected=True, order=seen, text=value)
        require(cid and seen, "No supported visible messages in the selected JSONL")

    def summary(self, path):
        """Only assistant-authored notes. No dialogue, user quote, file or active task."""
        readable_file(path)
        require(path.stat().st_size <= SOURCE_LIMIT, "请把交接摘要分成几个文件。")
        rows = json.loads(path.read_text("utf-8-sig"))
        require(isinstance(rows, list) and rows, "请把交接摘要保存为非空的 JSON 数组。")
        labels = {"background": "个人背景", "project": "项目进度", "task": "未完成项", "source": "来源说明"}
        allowed = {"kind", "id", "title", "text", "source", "at", "project"}
        seen = {}
        for i, row in enumerate(rows, 1):
            require(isinstance(row, dict) and row.keys() <= allowed
                    and all(isinstance(v, str) for v in row.values()),
                    f"第 {i} 项有多余的字段或非文字内容。请只保留交接摘要。")
            kind, uid = row.get("kind"), row.get("id", "")
            require(kind in labels and uid.strip() == uid and uid and uid == safe_id(uid)
                    and len(f"summary:{kind}:{uid}".encode()) <= 512 and row.get("text", "").strip(),
                    f"请核对第 {i} 项的 kind、id 和 text。")
            key = (kind, uid)
            require(key not in seen or seen[key] == row, f"第 {i} 项和另一项的编号冲突。")
            seen[key] = row
        for i, row in enumerate(rows, 1):
            kind = row["kind"]
            project = row.get("project", "")
            title = row.get("title", "").strip()
            if kind == "project":
                require(title and not project, f"请为第 {i} 个条目填写项目标题，去掉上级项目。")
            else:
                require(not project or ("project", project) in seen, f"第 {i} 项的所属项目不在摘要中。")
                title = labels[kind] + (f" · {title}" if title else "")
            at = row.get("at", "").strip() or "时间未知"
            require(at == safe_id(at), f"请核对第 {i} 项的时间说明。")
            origin = row.get("source", "").strip() or "未知"
            text = row["text"].strip() + f"\n\n来源说明 · {origin}\n未附原件，内容未核实。"
            self.record(kind if kind in ("project", "task") else "memory",
                        f"summary:{kind}:{row['id']}", title=title, text=text, at=at,
                        role="assistant", state="summary", project=f"summary:project:{project}" if project else None)

    def extra(self, path, index):
        """An optional, explicit inventory. No path in that document is opened."""
        readable_file(path)
        require(path.stat().st_size <= SOURCE_LIMIT, "Inventory too large")
        data = json.loads(path.read_text("utf-8-sig"))
        require(isinstance(data, list), "Expected an inventory array")
        for row in data:
            require(isinstance(row, dict), "Invalid inventory row")
            kind, uid = row.get("kind"), row.get("id")
            require(kind in EXTRA_KINDS and uid, "Each inventory row needs a supported kind and id")
            if kind == "message":
                require(row.get("chat") and row.get("text"), "Supply a chat id and visible text")
                require(row.get("role") in ("user", "assistant"), "Only user and assistant messages")
            clean = {k: row[k] for k in ("project", "chat", "node", "parent", "role", "source_id",
                    "state", "at", "title", "text", "selected", "order") if k in row}
            if kind == "message":
                clean.setdefault("selected", True)
            if kind == "file":
                key = str(uid)
                clean["state"] = "missing"
                if key in index:
                    item = index.pop(key)
                    readable_file(item)
                    size = item.stat().st_size
                    require(0 < size <= FILE_LIMIT and self.total + size <= PACKAGE_LIMIT, "Invalid file size")
                    # A private snapshot guarantees that we hash and store the same bytes.
                    with item.open("rb") as src:
                        raw = src.read(FILE_LIMIT + 1)
                    require(len(raw) == size, "File changed while reading")
                    try:
                        value = raw.decode("utf8")
                        require(redact(value) == value, "Remove secrets from the selected text file first")
                    except UnicodeDecodeError:
                        self.skipped["uninspected_binary_files"] += 1
                    digest = hashlib.sha256(raw).hexdigest()
                    if digest not in self.files:
                        self.archive.writestr("objects/" + digest, raw)
                        self.files.add(digest)
                        self.total += size
                    clean.update(title=clean.get("title") or item.name, digest=digest, bytes=size, state="available")
                else:
                    self.skipped["missing_files"] += 1
            self.record(kind, uid, **clean)


def pack(output, provider, account, inputs, inventory=None, files=(), *, summary=None):
    require(summary is None or not (inputs or inventory or files),
            "交接摘要请单独打包，不能同时选取导出、清单或原件。")
    require(output.suffix == ".pah" and not output.exists(), "Choose an unused .pah filename")
    require(all(x.strip() and len(x.encode()) <= 100 and x.isprintable() and x == redact(x)
                for x in (provider, account)), "Use short source labels without credentials")
    index = dict(files)
    require(len(index) == len(files), "Duplicate file id")
    with tempfile.TemporaryDirectory(dir=output.parent) as folder:
        temp = Path(folder) / "bundle"
        with temp.open("xb") as stream, ZipFile(stream, "w", compression=ZIP_STORED) as archive, \
                tempfile.TemporaryFile(dir=folder) as records:
            writer = Writer(archive, records)
            if summary is not None:
                writer.summary(summary)
            for path in inputs:
                with source(path) as parts:
                    for part, log in parts:
                        if log:
                            writer.rollout(part)
                        else:
                            for item in conversations(part):
                                writer.history(item)
            if inventory:
                writer.extra(inventory, index)
            require(not index, "Each selected file requires an inventory record")
            require(writer.counts, "Nothing to pack")
            records.seek(0)
            digest = hashlib.sha256()
            with archive.open("records.jsonl", "w", force_zip64=True) as dest:
                while block := records.read(1024 * 1024):
                    dest.write(block)
                    digest.update(block)
            info = {"format": FORMAT, "provider": provider, "account": account, "counts": writer.counts,
                    "omissions": writer.skipped, "records_sha256": digest.hexdigest(), "objects": len(writer.files)}
            if summary is not None:
                info["summary"] = True
            archive.writestr("manifest.json", encoded(info))
        require(temp.stat().st_size <= PACKAGE_LIMIT, "Package exceeds 2 GiB")
        temp.chmod(0o600)
        # Never replace an existing file, even if another export finished meanwhile.
        with output.open("xb") as target:
            try:
                os.chmod(output, 0o600)
                with temp.open("rb") as src:
                    while block := src.read(1024 * 1024):
                        target.write(block)
                target.flush()
            except Exception:
                target.close()
                output.unlink(missing_ok=True)
                raise
        return info


def inspect(path):
    """Verify without extracting files or printing private conversation text."""
    readable_file(path)
    with ZipFile(path) as z:
        entries = z.infolist()
        require(len({e.filename for e in entries}) == len(entries), "Duplicate entry")
        require(sum(e.file_size for e in entries) <= PACKAGE_LIMIT and
                all(e.compress_type == ZIP_STORED for e in entries), "Invalid archive size or compression")
        require(z.getinfo("manifest.json").file_size < 65536, "Invalid manifest")
        meta = json.loads(z.read("manifest.json"))
        require(meta["format"] == FORMAT, "Unsupported archive version")
        files, counts = {}, Counter()
        digest = hashlib.sha256()
        with z.open("records.jsonl") as source_file:
            while line := source_file.readline(ENTRY_LIMIT + 2):
                require(len(line) <= ENTRY_LIMIT + 1 and line.endswith(b"\n"), "Invalid entry")
                digest.update(line)
                record = json.loads(line)
                require(record["kind"] in EXTRA_KINDS, "Unknown record kind")
                counts[record["kind"]] += 1
                if record.get("digest"):
                    files[record["digest"]] = record["bytes"]
        require(digest.hexdigest() == meta["records_sha256"] and counts == meta["counts"], "Records changed")
        require(len(files) == meta["objects"] == len(entries) - 2, "File count mismatch")
        for sha, size in files.items():
            name = "objects/" + sha
            require(z.getinfo(name).file_size == size <= FILE_LIMIT, "File size mismatch")
            with z.open(name) as f:
                require(hashlib.file_digest(f, "sha256").hexdigest() == sha, "File checksum mismatch")
        report = {k: meta[k] for k in ("format", "counts", "omissions", "objects")}
        if meta.get("summary") is True:
            report["summary"] = True
        return report


def review(path, output):
    """A local, inert text copy of every exported field. Never write file contents or a terminal."""
    require(output.suffix.lower() == ".txt" and not output.exists(), "Choose an unused .txt filename")
    inspect(path)
    with output.open("x", encoding="utf8") as report, ZipFile(path) as z:
        os.chmod(output, 0o600)
        report.write("这份核对稿包含私人记录。请妥善保管。\n\n")
        with z.open("records.jsonl") as f:
            for line in f:
                item = json.loads(line)
                title = " · ".join(str(item.get(k) or "") for k in ("kind", "role", "title", "at")).strip(" ·")
                report.write(f"—— {title} ——\n")
                report.write(json.dumps({k: v for k, v in item.items() if k != "text"}, ensure_ascii=False))
                report.write("\n" + item.get("text", "") + "\n\n")


def main():
    parser = argparse.ArgumentParser(description="把你指定的旧助手记录打成一个迁入包。只在本机处理。")
    cmd = parser.add_subparsers(dest="cmd", required=True)
    build = cmd.add_parser("pack", help="打包交接摘要、导出文件、Codex 或 DeepSeek Harness 会话")
    build.add_argument("--provider", required=True, help="来源，如 ChatGPT、Codex 或 DeepSeek")
    build.add_argument("--account", required=True, help="同一来源固定用一个别名，请勿填写密码或密钥")
    build.add_argument("--out", required=True, type=Path)
    build.add_argument("--summary", type=Path, help="只打包交接摘要 JSON，无需对话导出或原件")
    build.add_argument("--inventory", type=Path, help="可选的项目、偏好、设置、插件和附件清单")
    build.add_argument("--file", action="append", nargs=2, metavar=("ID", "PATH"), default=[])
    build.add_argument("inputs", type=Path, nargs="*")
    verify = cmd.add_parser("check", help="核对内容数量和完整性")
    verify.add_argument("package", type=Path)
    verify.add_argument("--review", type=Path, help="另存仅供本机核对的私人文本，不含附件正文")
    args = parser.parse_args()
    if args.cmd == "pack":
        pack(args.out, args.provider, args.account, args.inputs, args.inventory,
             [(k, Path(p)) for k, p in args.file], summary=args.summary)
        path = args.out
    else:
        path = args.package
        if args.review:
            review(path, args.review)
    print(json.dumps(inspect(path), ensure_ascii=False, indent=2))
    print("迁入包含私人历史，未加密。请核对脱敏结果和附件，仅通过可信渠道传输。")


if __name__ == "__main__":
    try:
        main()
    except (BadZipFile, OSError, json.JSONDecodeError, UnicodeError, KeyError, TypeError, RuntimeError) as exc:
        sys.exit(f"无法读取包或来源文件。请检查输入格式、权限和剩余空间。({type(exc).__name__})")
    except ValueError as exc:
        sys.exit(str(exc))
