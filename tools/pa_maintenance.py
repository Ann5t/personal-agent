"""Offline maintenance of the standalone service. Only accept trusted local backups."""
import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import sys
import tempfile
import subprocess
import time

DB = "chat.sqlite3"
SESSION = re.compile(r"sessions/\d{4}/\d\d/\d\d/rollout-[\dT:-]+-([a-f0-9-]{36})\.jsonl")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


@contextlib.contextmanager
def stopped(base):
    with (base / "data/chat.lock").open("a+b") as guard:
        fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


@contextlib.contextmanager
def database(path, immutable=False):
    require(path.is_file() and not path.is_symlink(), "missing database")
    uri = path.absolute().as_uri() + "?mode=ro" + ("&immutable=1" if immutable else "")
    with contextlib.closing(sqlite3.connect(uri, uri=True)) as db:
        db.execute("pragma trusted_schema=off")
        require(db.execute("pragma user_version").fetchone()[0] in (3, 4), "unsupported schema")
        require(db.execute("pragma integrity_check").fetchall() == [("ok",)], "database damaged")
        require(db.execute("pragma foreign_key_check").fetchone() is None, "broken database references")
        for table in ("rooms", "turns", "assets", "parts", "projects", "devices"):
            db.execute(f"select 1 from {table} limit 1")
        yield db


def bound_threads(db):
    # A detached or imported conversation has its full text in SQLite. The
    # service starts a fresh model context on its next question. Do not copy
    # stale rollouts (which may include material the owner already removed).
    if db.execute("select 1 from sqlite_master where type='table' and name='bindings'").fetchone():
        # Tool contracts starting at 10 use ephemeral threads. They have
        # no disk rollouts and are rebuilt from the local history.
        fields = {row[1] for row in db.execute("pragma table_info(bindings)")}
        legacy = " where b.tools<10" if "tools" in fields else ""
        return {row[0] for row in db.execute(
            "select r.remote from rooms r join bindings b on b.room=r.id and b.remote=r.remote" + legacy)}
    return threads(db)


def threads(db):
    return {row[0] for row in db.execute("select remote from rooms")
            if not row[0].startswith("discovery:")}


def verify(folder):
    meta = json.loads((folder / "manifest.json").read_text())
    require(meta.get("format") == 1, "unknown backup format")
    files = meta["files"]
    require(isinstance(files, dict) and DB in files, "missing backup database")
    ids = set()
    for name, checksum in files.items():
        if name != DB:
            match = SESSION.fullmatch(name)
            require(match and match[1] not in ids, "invalid session entry")
            ids.add(match[1])
        path = folder / name
        require(path.resolve().is_relative_to(folder.resolve()) and not path.is_symlink()
                and path.is_file() and digest(path) == checksum, "backup checksum failed")
    with database(folder / DB, True) as db:
        require(bound_threads(db) <= ids <= threads(db), "missing or unrelated model context")
    return files


def prepare_copy(db, *, restored=False):
    """Apply to a disposable copy only, including restores of older backups."""
    db.execute("pragma trusted_schema=off")
    db.execute("pragma secure_delete=on")
    tables = {row[0] for row in db.execute("select name from sqlite_schema where type='table'")}
    columns = {row[1] for row in db.execute("pragma table_info(assets)")}
    with db:
        if {"room", "turn", "kind"} <= columns:
            # Shared originals have neither a room nor a turn. A sent attachment
            # can still have a drafts_owner row. Neither is an unsent draft.
            db.execute("""create temp table discard as select id from assets
                          where kind='loading' or (room is not null and turn is null)""")
            if "reply_files" in tables:
                # Already accepted, but awaiting explicit resume. The queue link,
                # not the sender's device receipt, survives a portable restore.
                if "waiting" in tables:
                    db.execute("""delete from reply_files where not exists (
                        select 1 from waiting w join assets a on a.room=w.room
                        where w.id=reply_files.message and a.id=reply_files.asset
                        and a.turn is null and a.kind!='loading')""")
                    db.execute("delete from discard where id in (select asset from reply_files)")
                else:
                    db.execute("delete from reply_files")
            for table in ("parts", "passages", "recordings", "source_tasks", "uploads", "drafts_owner"):
                if table in tables:
                    db.execute(f"delete from {table} where asset in (select id from discard)")
            db.execute("delete from assets where id in (select id from discard)")
            db.execute("drop table discard")
            if "uploads" in tables:
                # Keep digests for duplicate detection, not device identities.
                db.execute("update uploads set device=''")
        if "work_items" in tables:
            db.execute("update work_items set watching=0,watcher='',revision=revision+1")
            db.execute("""update work_steps set state='interrupted',reason='副本已暂停，需重新交办',
                          ended=unixepoch() where ended is null""")
            db.execute("update work_steps set device=''")
            db.execute("delete from work_actions")
        if "lab_access" in tables:
            db.execute("update lab_access set allowed=0,revision=revision+1")
        if "experiments" in tables:
            db.execute("""update experiments set state='paused',rev=rev+1,reason='副本已暂停，请核实设备和进度'
                          where state in ('queued','running')""")
        if "trials" in tables:
            db.execute("update trials set state='unknown' where state='running'")
        if "public_checks" in tables:
            db.execute("""update public_checks set state=case
                      when state='sent' then 'unknown' when state in ('approved','pending') then 'withdrawn'
                      else state end,token=hex(randomblob(32)),device=null""")
        for table in ("automatic_queue", "automatic_turn"):
            if table in tables:
                db.execute(f"update {table} set tickets='[]'")
        if "queued_targets" in tables and "stamp" in {
                row[1] for row in db.execute("pragma table_info(queued_targets)")}:
            # Never turn an unavailable fixed target into a workload on the host.
            db.execute("update queued_targets set stamp='restored-'||hex(randomblob(16))")
        if "method_state" in tables:
            db.execute("""update method_state set active=0,previous=0,policy='off',
                          revision=revision+1 where active!=0 or previous!=0""")
        if "old_packs" in tables:
            # Only owner-confirmed history belongs in a portable backup.
            db.execute("delete from old_data where pack in (select id from old_packs where phase!='ready')")
            db.execute("delete from old_parts")
            db.execute("delete from old_packs where phase!='ready'")
            db.execute("delete from old_bytes where not exists(select 1 from old_data where digest=old_bytes.digest)")
            db.execute("update old_packs set device='backup-' || id")
        if "attention" in tables and {"destination", "delivered"} <= {
            row[1] for row in db.execute("pragma table_info(attention)")
        }:
            db.execute("update attention set destination=null, delivered=coalesce(delivered,unixepoch())")
        for table in ("discovery_receipts", "push_dispatch", "drafts_owner", "automatic_workers",
                      "executor_bindings", "enrolled", "executors", "devices", "seen",
                      "quota_runtime", "quota_policy", "quota_workers", "quota_holds", "quota_calls", "quota_samples", "quota_deferred"):
            if table in tables:
                db.execute(f"delete from {table}")
        if restored:
            db.execute("CREATE TABLE IF NOT EXISTS restore_review(salt TEXT NOT NULL)")
            db.execute("DELETE FROM restore_review")
            db.execute("INSERT INTO restore_review VALUES(hex(randomblob(16)))")
            if "bindings" in tables:
                db.execute("delete from bindings")
        if restored or "follows" in tables:
            pause_background_work(db, tables)
    # A logical DELETE alone can leave the payload and unused pages in the file.
    db.execute("vacuum")


def pause_background_work(db, tables):
    # Even a legacy first-start environment variable must not resurrect a grant.
    db.execute("""create table if not exists follows(
                  project integer primary key, allowed integer not null,
                  revision integer not null default 1)""")
    db.execute("update follows set allowed=0,revision=revision+1")
    db.execute("insert or ignore into follows(project,allowed) values(0,0)")
    db.execute("insert or ignore into follows(project,allowed) select id,0 from projects")
    for table in ("exploration", "discovery_failures"):
        if table in tables:
            db.execute(f"delete from {table}")
    if "source_tasks" in tables:
        db.execute("update source_tasks set state='indexed' where state='review'")
        # A queued URL fetch must not contact an external site during restore.
        db.execute("""update assets set kind='original' where id in
                      (select asset from source_tasks where state='extract')""")
        db.execute("update source_tasks set state='unreadable' where state='extract'")
    if "conversions" in tables:
        db.execute("""update conversions set running=0,status='恢复后已暂停，可重新转换'
                      where running=1""")


def backup(base, home, destination, locked=False):
    require(not destination.is_symlink() and not destination.exists(), "choose a new backup directory")
    with (contextlib.nullcontext() if locked else stopped(base)), tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        root = Path(tmp)
        with database(base / "data" / DB) as src, contextlib.closing(sqlite3.connect(root / DB)) as dst:
            src.backup(dst)
            prepare_copy(dst)
            ids = bound_threads(dst)
        files = {DB: digest(root / DB)}
        for path in (home / "sessions").rglob("rollout-*.jsonl"):
            name = path.relative_to(home).as_posix()
            match = SESSION.fullmatch(name)
            if match and match[1] in ids:
                require(not path.is_symlink() and path.resolve().is_relative_to(home.resolve()),
                        "invalid session path")
                target = root / name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, target)
                files[name] = digest(target)
        (root / "manifest.json").write_text(json.dumps({"format": 1, "files": files}))
        verify(root)
        os.rename(root, destination)


def restore(source, target):
    require(not target.is_symlink() and not target.exists(), "restore requires a new directory")
    files = verify(source)
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        root = Path(tmp)
        for name, checksum in files.items():
            dest = root / ("data" if name == DB else "codex") / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source / name, dest)
            require(digest(dest) == checksum, "backup changed during restore")
        with contextlib.closing(sqlite3.connect(root / "data" / DB)) as db:
            prepare_copy(db, restored=True)
        with database(root / "data" / DB):
            pass
        os.rename(root, target)


def pending(db):
    return bool(db.execute("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='restore_review'").fetchone())


# Only counts and numeric IDs leave the comparison. Include contents for the
# comparison itself so a reused sequence or similarly named file is not equal.
_REVIEW = {
    "projects": "id name", "rooms": "id remote title folder project",
    "turns": "seq room prompt reply state", "assets": "id room turn name bytes kind content",
    "uploads": "asset digest", "personal": "id quote retired", "stale_personal": "turn",
    "old_removed": "source kind uid", "old_data": "id source uid revision state digest",
    "history_reviews": "id node prior adopted split correction undoable", "work_steps": "id state output",
    "waiting": "id room body", "reply_files": "asset message",
    "method_defs": "note fingerprint version", "method_reviews": "note revision feedback",
    "personal_sources": "entry source", "margin_versions": "margin revision body origin",
    "margin_posts": "id margin question answer", "route_notes": "id room turn document",
    "trial_receipts": "trial program_digest output_digest success",
    "experiments": "id plan state", "trials": "id state", "public_checks": "id state",
}


def review_rows(db, table, legal):
    if db is None:
        return {}
    names = {r[1] for r in db.execute(f"pragma table_info({table})")}
    fields = [k for k in legal.split() if k in names]
    if not fields:
        return {}
    found = {}
    for row in db.execute(f"SELECT {','.join(fields)} FROM {table}"):
        value = hashlib.sha256(repr(row).encode()).digest()
        found[value] = row[0] if type(row[0]) is int else None
    return found


def snapshot_digest(path):
    wal = path.with_name(path.name + "-wal")
    return digest(path) + (digest(wal) if wal.exists() and wal.stat().st_size else "")


def review_restore(base, target, acceptance=None):
    require(not target.is_symlink() and target.is_dir(), "missing restored directory")
    old = base / "data" / DB
    new = target / "data" / DB
    require(new.resolve() != old.resolve(), "compare with the original service home")
    with contextlib.ExitStack() as stack:
        stack.enter_context(stopped(target))
        current = None
        if old.exists():
            stack.enter_context(stopped(base))
            current = stack.enter_context(database(old))
        db = stack.enter_context(database(new))
        require(pending(db), "this directory is not awaiting review")
        changes = {}
        for table, columns in _REVIEW.items():
            incoming = review_rows(db, table, columns)
            existing = review_rows(current, table, columns)
            changeset = incoming.keys() - existing.keys()
            missing = existing.keys() - incoming.keys()
            if incoming or existing:
                changes[table] = dict(recovered=len(incoming), recovered_only=len(changeset),
                    current_only=len(missing), recovered_ids=sorted({incoming[k] for k in changeset
                                                                   if incoming[k] is not None})[:20])
        state = (str(new.resolve()), snapshot_digest(new),
                 snapshot_digest(old) if current is not None else "no-original")
        token = hashlib.sha256(json.dumps(state).encode()).hexdigest()[:20]
        if acceptance is not None:
            require(token == acceptance, "review has changed. Run review-restore again")
            with contextlib.closing(sqlite3.connect(new)) as writer, writer:
                writer.execute("pragma trusted_schema=off")
                writer.execute("BEGIN IMMEDIATE")
                require(snapshot_digest(new) == state[1] and
                        (not old.exists() if current is None else snapshot_digest(old) == state[2]),
                        "database changed. Review again")
                writer.execute("DROP TABLE restore_review")
            return
        return dict(current=current is not None, schema=db.execute("pragma user_version").fetchone()[0],
                    warning="旧备份可能带回已删除的内容。对照只覆盖列出的记录，不能证明数据已清除。",
                    changes=changes, code=token)


def doctor(base):
    data = base / "data"
    with database(data / DB) as db:
        report = {"schema": db.execute("pragma user_version").fetchone()[0], "restore_pending": pending(db),
                  "integrity": "ok", "disk_free": shutil.disk_usage(base).free,
                  "binary_sha256": digest(base / "bin/agent-chat-service")}
        for table in ("rooms", "turns", "assets", "projects"):
            report[table] = db.execute(f"select count(*) from {table}").fetchone()[0]
        report["failed_turns"] = db.execute("select count(*) from turns where state='failed'").fetchone()[0]
    print(json.dumps(report))


def check_candidate(base, home, candidate, tag, stage):
    # Use the full store for migration checks. Sanitized backups deliberately
    # omit devices and drafts, which still have to work after a code swap.
    source = base / "data" / DB
    trial = stage / "data"
    trial.mkdir(exist_ok=True)
    if source.exists():
        with database(source) as src, contextlib.closing(sqlite3.connect(trial / DB)) as dst:
            policy = candidate / "queue-policy"
            if not policy.is_file() or policy.read_bytes().strip() != b"explicit-resume-1":
                has_queue = src.execute("select 1 from sqlite_master where type='table' and name='waiting'")
                if has_queue.fetchone():
                    require(not src.execute("select 1 from waiting limit 1").fetchone(),
                            "older program can auto-run queued tasks; finish or cancel them first")
            src.backup(dst)
    result = subprocess.run([candidate / "agent-chat-service", "--check-store", trial],
                            capture_output=True)
    require(result.returncode == 0 and result.stdout.strip() == b"store ok", "migration check failed")
    # Before the very first launch there is no database to back up. Snapshot
    # the validated empty schema so the first upgrade can still be rolled back.
    backup(base if source.exists() else stage, home, base / ("backup-" + tag), locked=True)


def upgrade(base, home, package):
    current = base / "bin"
    require((current / "agent-chat-service").is_file(), "missing installation")
    tag = str(time.time_ns())
    with stopped(base), tempfile.TemporaryDirectory(dir=base) as tmp:
        stage = Path(tmp)
        subprocess.run(["sh", str(package / "pa-server.sh"), "install"], check=True,
                       env=dict(os.environ, PA_SERVER_HOME=str(stage)), stdout=subprocess.DEVNULL)
        candidate = stage / "bin"
        for name in ("agent-chat-service", "pa", "pa_maintenance.py"):
            require((candidate / name).is_file(), "incomplete package")
        check_candidate(base, home, candidate, tag, stage)
        swap(base, candidate, tag)


def swap(base, candidate, tag):
    current = base / "bin"
    previous = base / ("bin-" + tag)
    require(not previous.exists(), "snapshot tag in use")
    current.rename(previous)
    try:
        candidate.rename(current)
    except OSError:
        previous.rename(current)
        raise
    print("previous version tag:", tag)


def rollback(base, home, tag):
    require(tag.isascii() and tag.isdecimal(), "invalid version tag")
    candidate = base / ("bin-" + tag)
    require(not candidate.is_symlink() and (candidate / "agent-chat-service").is_file(),
            "missing previous build")
    with stopped(base), tempfile.TemporaryDirectory(dir=base) as tmp:
        # Only allow code rollback across the same supported database generation.
        verify(base / ("backup-" + tag))
        next_tag = str(time.time_ns())
        check_candidate(base, home, candidate, next_tag, Path(tmp))
        swap(base, candidate, next_tag)


def main(args):
    os.umask(0o077)
    command, base, *params = args
    base = Path(base)
    if command == "upgrade" and len(params) == 1:
        upgrade(base, Path(os.environ["CODEX_HOME"]), Path(params[0]))
    elif command == "rollback" and len(params) == 1:
        rollback(base, Path(os.environ["CODEX_HOME"]), params[0])
    elif command == "doctor":
        doctor(base)
    elif command == "review-restore" and len(params) == 1:
        print(json.dumps(review_restore(base, Path(params[0])), ensure_ascii=False, indent=2))
        return
    elif command == "accept-restore" and len(params) == 2:
        review_restore(base, Path(params[0]), params[1])
    elif command == "backup" and len(params) == 1:
        backup(base, Path(os.environ["CODEX_HOME"]), Path(params[0]))
    elif command == "verify" and len(params) == 1:
        verify(Path(params[0]))
    elif command == "restore" and len(params) == 2:
        restore(*map(Path, params))
    else:
        raise ValueError("invalid maintenance arguments")
    if command != "doctor":
        print(command, "ok")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except BlockingIOError:
        sys.exit("service running; stop it before backup")
    except (OSError, sqlite3.Error, ValueError, KeyError, TypeError, AttributeError) as exc:
        sys.exit(str(exc) if type(exc) is ValueError else "maintenance failed; check files and permissions")
