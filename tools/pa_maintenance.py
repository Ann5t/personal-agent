"""Offline maintenance of the standalone service. Only accept trusted local backups."""
import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import sys
import tempfile


DB = "chat.sqlite3"
VERSION = Path(__file__).with_name("preview-version").read_text("ascii").strip()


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
        require(db.execute("pragma user_version").fetchone() == (5,)
                and db.execute("select 1 from sqlite_schema where type='table' and name='runtime'").fetchone()
                and db.execute("select service from runtime where id=1").fetchone() == (VERSION,),
                "仅支持当前预览版 " + VERSION + " 的数据，请使用空目录")
        require(db.execute("pragma integrity_check").fetchall() == [("ok",)], "database damaged")
        require(db.execute("pragma foreign_key_check").fetchone() is None, "broken database references")
        for table in ("rooms", "turns", "assets", "parts", "projects", "devices"):
            db.execute(f"select 1 from {table} limit 1")
        yield db


def check_home(base):
    if not any(base.iterdir()):
        return
    problem = "预览版换版请使用空目录。仅同版、已核对的恢复副本可在原位安装。"
    data = base / "data"
    require(not data.is_symlink() and set(base.iterdir()) == {data} and (data / DB).is_file(), problem)
    require(all(p.name in (DB, DB + "-shm", DB + "-wal", "chat.lock")
                and p.is_file() and not p.is_symlink() for p in data.iterdir()), problem)
    with database(data / DB) as db:
        require(not pending(db), problem)


def verify(folder):
    meta = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    require(meta.get("preview") == VERSION, "仅可恢复同版预览备份")
    path = folder / DB
    require(set(folder.iterdir()) == {path, folder / "manifest.json"} and not path.is_symlink()
            and path.is_file() and digest(path) == meta["sha256"], "backup checksum failed")
    with database(path, True) as db:
        require(not pending(db), "尚未核对恢复副本")
    return meta["sha256"]


def prepare_copy(db, *, restored=False):
    """Only the same version's disposable copy. Never transfer live permissions."""
    db.execute("pragma trusted_schema=off")
    db.execute("pragma secure_delete=on")
    with db:
        # A committed, queued reply owns its files. A draft still belongs
        # to the sending device. Keep the former without its device receipt.
        db.execute("""delete from reply_files where not exists (
            select 1 from waiting w join assets a on a.room=w.room
            where w.id=reply_files.message and a.id=reply_files.asset
            and a.turn is null and a.kind!='loading')""")
        db.execute("""create temp table discard as select id from assets
                      where kind='loading' or (room is not null and turn is null
                      and id not in (select asset from reply_files))""")
        for table in ("parts", "passages", "recordings", "source_tasks"):
            db.execute(f"delete from {table} where asset in (select id from discard)")
        db.execute("delete from assets where id in (select id from discard)")
        db.execute("drop table discard")
        db.execute("update uploads set device=''")
        db.execute("update work_items set watching=0,watcher='',revision=revision+1 where watching")
        db.execute("""update work_steps set state='interrupted',reason='副本已暂停，需重新交办',
                      ended=unixepoch() where ended is null""")
        db.execute("update work_steps set device=''")
        db.execute("update lab_access set allowed=0,revision=revision+1 where allowed")
        db.execute("""update experiments set state='paused',rev=rev+1,reason='副本已暂停，请核实设备和进度'
                      where state in ('queued','running')""")
        db.execute("update trials set state='unknown' where state='running'")
        db.execute("""update public_checks set state=case
                  when state='sent' then 'unknown' when state in ('approved','pending') then 'withdrawn'
                  else state end,token=hex(randomblob(32)),device=null""")
        for table in ("automatic_queue", "automatic_turn"):
            db.execute(f"update {table} set tickets='[]'")
        # Never turn an unavailable fixed target into a workload on the host.
        db.execute("update queued_targets set stamp='restored-'||hex(randomblob(16))")
        db.execute("""update method_state set active=0,previous=0,policy='off',
                      revision=revision+1 where active!=0 or previous!=0""")
        # Only owner-confirmed imports belong in a portable copy.
        db.execute("delete from old_parts")
        db.execute("delete from old_packs where phase!='ready'")
        db.execute("delete from old_bytes where not exists(select 1 from old_data where digest=old_bytes.digest)")
        db.execute("update old_packs set device='backup-' || id")
        db.execute("update attention set destination=null, delivered=coalesce(delivered,unixepoch())")
        for table in ("discovery_receipts", "push_dispatch", "drafts_owner", "automatic_workers",
                      "executor_bindings", "enrolled", "executors", "devices", "seen", "actions",
                      "bindings", "work_actions", "quota_runtime", "quota_policy", "quota_workers",
                      "quota_holds", "quota_calls", "quota_samples", "quota_deferred"):
            db.execute(f"delete from {table}")
        db.execute("insert into quota_runtime(id) values(1)")
        pause_background_work(db)
        if restored:
            db.execute("UPDATE runtime SET restore_review=hex(randomblob(16)) WHERE id=1")
    db.execute("vacuum")


def pause_background_work(db):
    # An existing project grant from the environment must not resume work.
    db.execute("update follows set allowed=0,revision=revision+1 where allowed")
    db.execute("insert or ignore into follows(project,allowed) values(0,0)")
    db.execute("insert or ignore into follows(project,allowed) select id,0 from projects")
    db.execute("delete from exploration")
    db.execute("delete from discovery_failures")
    db.execute("update source_tasks set state='indexed' where state in ('review','stalled','unreviewed')")
    db.execute("""update assets set kind='original' where id in
                  (select asset from source_tasks where state='extract')""")
    db.execute("update source_tasks set state='unreadable' where state='extract'")
    db.execute("update conversions set running=0,status='恢复后已暂停，可重新转换' where running=1")


def backup(base, destination):
    require(not destination.is_symlink() and not destination.exists(), "choose a new backup directory")
    with stopped(base), tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        root = Path(tmp)
        with database(base / "data" / DB) as src, contextlib.closing(sqlite3.connect(root / DB)) as dst:
            require(not pending(src), "尚未核对恢复副本")
            src.backup(dst)
            prepare_copy(dst)
            dst.execute("pragma journal_mode=delete")
        meta = {"preview": VERSION, "sha256": digest(root / DB)}
        (root / "manifest.json").write_text(json.dumps(meta), encoding="utf-8")
        verify(root)
        os.rename(root, destination)


def restore(source, target):
    require(not target.is_symlink() and not target.exists(), "restore requires a new directory")
    checksum = verify(source)
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        root = Path(tmp)
        dest = root / "data" / DB
        dest.parent.mkdir()
        shutil.copyfile(source / DB, dest)
        require(digest(dest) == checksum, "backup changed during restore")
        with contextlib.closing(sqlite3.connect(dest)) as db:
            prepare_copy(db, restored=True)
        with database(dest):
            pass
        os.rename(root, target)


def pending(db):
    return db.execute("SELECT restore_review FROM runtime WHERE id=1").fetchone() != (None,)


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
    fields = legal.split()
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
                writer.execute("UPDATE runtime SET restore_review=NULL WHERE id=1")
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


def main(args):
    os.umask(0o077)
    command, base, *params = args
    base = Path(base)
    if command == "check-home":
        check_home(base)
        return
    if command == "doctor":
        doctor(base)
    elif command == "review-restore" and len(params) == 1:
        print(json.dumps(review_restore(base, Path(params[0])), ensure_ascii=False, indent=2))
        return
    elif command == "accept-restore" and len(params) == 2:
        review_restore(base, Path(params[0]), params[1])
    elif command == "backup" and len(params) == 1:
        backup(base, Path(params[0]))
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
