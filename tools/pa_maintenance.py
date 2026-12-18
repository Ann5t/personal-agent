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
        require(db.execute("pragma user_version").fetchone() == (3,), "unsupported schema")
        require(db.execute("pragma integrity_check").fetchall() == [("ok",)], "database damaged")
        for table in ("rooms", "turns", "assets", "parts", "projects", "devices"):
            db.execute(f"select 1 from {table} limit 1")
        yield db


def bound_threads(db):
    # A detached or imported conversation has its full text in SQLite. The
    # service starts a fresh model context on its next question. Do not copy
    # stale rollouts (which may include material the owner already removed).
    if db.execute("select 1 from sqlite_master where type='table' and name='bindings'").fetchone():
        return {row[0] for row in db.execute(
            "select r.remote from rooms r join bindings b on b.room=r.id and b.remote=r.remote")}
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


def remove_push_routes(db):
    # A restored server has a different identity. Keep unread chat results
    # but do not carry over a vendor ticket or a pending notification send.
    if db.execute("select 1 from sqlite_master where type='table' and name='push_dispatch'").fetchone():
        db.execute("pragma secure_delete=on")
        db.execute("delete from push_dispatch")


def backup(base, home, destination, locked=False):
    require(not destination.is_symlink() and not destination.exists(), "choose a new backup directory")
    with (contextlib.nullcontext() if locked else stopped(base)), tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        root = Path(tmp)
        with database(base / "data" / DB) as src, contextlib.closing(sqlite3.connect(root / DB)) as dst:
            src.backup(dst)
            remove_push_routes(dst)
            dst.commit()
            ids = bound_threads(src)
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
            # Restored servers get a new identity. Never resurrect paired credentials.
            remove_push_routes(db)
            db.execute("delete from devices")
            db.execute("delete from seen")
            # Keep ownership restrictions on unsent attachments from old devices.
            db.commit()
        with database(root / "data" / DB):
            pass
        os.rename(root, target)


def doctor(base):
    data = base / "data"
    with database(data / DB) as db:
        report = {"schema": 3, "integrity": "ok", "disk_free": shutil.disk_usage(base).free,
                  "binary_sha256": digest(base / "bin/agent-chat-service")}
        for table in ("rooms", "turns", "assets", "projects"):
            report[table] = db.execute(f"select count(*) from {table}").fetchone()[0]
        report["failed_turns"] = db.execute("select count(*) from turns where state='failed'").fetchone()[0]
    print(json.dumps(report))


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
        if (base / "data" / DB).exists():
            snapshot = base / ("backup-" + tag)
            backup(base, home, snapshot, locked=True)
            shutil.copyfile(snapshot / DB, stage / "data" / DB)
        # Exercise migrations on a disposable copy before touching the live installation.
        result = subprocess.run([candidate / "agent-chat-service", "--check-store", stage / "data"],
                                capture_output=True)
        require(result.returncode == 0 and result.stdout.strip() == b"store ok", "migration check failed")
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
    with stopped(base):
        # Only allow code rollback across the same supported database generation.
        verify(base / ("backup-" + tag))
        next_tag = str(time.time_ns())
        backup(base, home, base / ("backup-" + next_tag), locked=True)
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
