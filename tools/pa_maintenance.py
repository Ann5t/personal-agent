"""Offline maintenance of the standalone service. Only accept trusted local backups."""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import sqlite3
import sys
import tempfile


DB = "chat.sqlite3"
VERSION = Path(__file__).with_name("preview-version").read_text("ascii").strip()
LOCK = "chat-" + VERSION + ".lock"
BACKUP = "backup"


def require_current_folder(path):
    lock = path.parent / LOCK
    require(not lock.is_symlink() and lock.is_file(), "请使用本版服务建立的数据目录")
    return lock


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


@contextlib.contextmanager
def stopped(base):
    with require_current_folder(base / "data" / DB).open("r+b") as guard:
        if os.name == "nt":
            import msvcrt
            # Overlap the service's whole-file LockFileEx, including when
            # this marker is empty. Closing this same handle releases it.
            try:
                msvcrt.locking(guard.fileno(), msvcrt.LK_NBLCK, 1)
            except PermissionError as exc:
                raise BlockingIOError("请先暂停主服务，再试一次。") from exc
        else:
            import fcntl
            fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield guard


@contextlib.contextmanager
def database(path, immutable=False):
    require(path.is_file() and not path.is_symlink(), "missing database")
    if not immutable:
        require_current_folder(path)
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


def approval(path):
    # Only the reviewed destination may install over a nonempty data folder.
    return hashlib.sha256(os.fsencode(path.resolve()) + snapshot_digest(path).encode()).digest()


def check_home(base):
    if not any(base.iterdir()):
        return
    problem = "预览版换版请使用空目录。仅同版、已核对的恢复副本可在原位安装。"
    data = base / "data"
    require(not data.is_symlink() and data.is_dir() and set(base.iterdir()) == {data}, problem)
    if not any(data.iterdir()):
        return
    path = data / DB
    require(path.is_file() and all(p.name in (DB, DB + "-shm", DB + "-wal", LOCK)
                and p.is_file() and not p.is_symlink() for p in data.iterdir()), problem)
    with stopped(base) as guard:
        require(guard.read(33) == approval(path), problem)
        with database(path) as db:
            require(not pending(db), problem)


def install(base, binary, *, packaged):
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    check_home(base)
    helpers = """preview-version pa_maintenance.py assistant_archive.py task_trace.py
        media_job.py mineru_job.py mineru_archive.py project_review.py memory_discovery.py
        discovery_job.py notification_review.py history_terms.py explore.py private_model.py
        method_exam.py method_compare.py notification-cases.json bench_job.py window_job.py
        window_host.py window_web.py requirements-mineru.txt requirements-media.txt""".split()
    if packaged:
        helpers += "LICENSE COPYING THIRD-PARTY.txt window_cdp.py NotoSansSC.ttf OFL.txt".split()
    source = Path(__file__).resolve().parent
    # A killed installer can leave an unused sibling, never a half-live bin.
    with tempfile.TemporaryDirectory(prefix=".pa-install-", dir=base.parent) as tmp:
        stage = Path(tmp)
        for name in helpers:
            shutil.copyfile(source / name, stage / name)
        for src, name in ((binary, "agent-chat-service"), (source / "pa-server.sh", "pa")):
            shutil.copyfile(src, stage / name)
            (stage / name).chmod(0o700)
        (stage / "instance").write_text(VERSION + ":" + secrets.token_hex(16), encoding="ascii")
        (base / "data").mkdir(mode=0o700, exist_ok=True)
        stage.rename(base / "bin")


def model_home(base, home):
    problem = "模型目录不属于这次安装。请指定新的空目录，再运行 pa login。"
    require(home.is_absolute() and not home.is_symlink(), problem)
    owner = (base / "bin/instance").read_bytes()
    home.mkdir(mode=0o700, parents=True, exist_ok=True)
    marker = home / ".pa-service"
    if not any(home.iterdir()):
        with marker.open("xb") as file:
            file.write(owner)
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == owner, problem)


def verify(folder):
    meta = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    require(meta.get("preview") == VERSION, "仅可恢复同版预览备份")
    path = folder / DB
    require(set(folder.iterdir()) == {path, folder / "manifest.json"} and not path.is_symlink()
            and path.is_file() and digest(path) == meta["sha256"], "备份校验失败，请选择完整、未改动的备份文件夹。")
    with database(path, True) as db:
        require(db.execute("SELECT restore_review FROM runtime WHERE id=1").fetchone() == (BACKUP,),
                "请选择本版服务生成的备份")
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
        for table in ("passages", "recordings", "source_tasks"):
            db.execute(f"delete from {table} where asset in (select id from discard)")
        db.execute("delete from assets where id in (select id from discard)")
        # Filter by what survived. A detached block has no row to enter discard.
        db.execute("delete from parts where not exists(select 1 from assets where id=parts.asset)")
        db.execute("drop table discard")
        db.execute("update uploads set device=''")
        # A backup preserves the manuscript, its provenance and printing
        # receipts. Even re-pairing a known client cannot restart a promise.
        db.execute("""update document_tasks set state='closed',dirty=0,
                   reason=case when state='check' or exists (
                       select 1 from document_runs r where r.task=document_tasks.id and r.state='sent')
                     then '恢复前的请求可能已发出，请先核对结果。需要跟进时重新交办。'
                     else '恢复后已结束。如需继续跟进，请重新交办。' end
                   where state in ('open','running','check')""")
        db.execute("update document_tasks set device=''")
        db.execute("update document_runs set state='interrupted' where state='sent'")
        db.execute("delete from document_runs where state='preparing'")
        for table in ("document_reads", "document_intents", "document_requests", "portable_methods"):
            db.execute(f"delete from {table}")
        db.execute("delete from method_questions where applied is null")
        db.execute("update method_reviews set device=''")
        db.execute("update exploration_recall set enabled=0,rev=rev+1 where enabled")
        db.execute("""insert into build_log(note,kind)
                      select note,'paused' from build_steps where mode='active'""")
        db.execute("""update build_steps set mode='paused',rev=rev+1,lookup=null,
                      revisit=null,dirty=0 where mode='active'""")
        db.execute("update build_log set device=null")
        # The two archival markers cannot be paired device identifiers.
        # A second copy must not revive a previously revoked source.
        for table in ("turn_senders", "accepted_guides", "build_steps"):
            db.execute(f"""update {table} set device=case when device='' or
                        device in (select id from devices where not revoked)
                        then '' else 'withdrawn' end""")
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
                      "quota_holds", "quota_calls", "quota_samples", "quota_demand", "quota_deferred", "review_progress"):
            db.execute(f"delete from {table}")
        db.execute("insert into quota_runtime(id) values(1)")
        pause_background_work(db)
        db.execute("UPDATE runtime SET restore_review=coalesce(?,hex(randomblob(16))) WHERE id=1",
                   (None if restored else BACKUP,))
    db.execute("vacuum")


def pause_background_work(db):
    # A restored copy never resumes research automatically.
    db.execute("update follows set allowed=0,revision=revision+1 where allowed")
    db.execute("delete from exploration")
    db.execute("delete from discovery_failures")
    db.execute("update source_tasks set state='indexed' where state in ('review','stalled','unreviewed')")
    db.execute("""update assets set kind='original' where id in
                  (select asset from source_tasks where state='extract')""")
    db.execute("update source_tasks set state='unreadable' where state='extract'")
    db.execute("update conversions set running=0,status='恢复后已暂停，可重新转换' where running=1")


def backup(base, destination):
    require(not destination.is_symlink() and not destination.exists(), "请指定尚不存在的新备份目录。")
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
    require(not target.is_symlink() and not target.exists(), "请恢复到尚不存在的新目录。")
    checksum = verify(source)
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        root = Path(tmp)
        dest = root / "data" / DB
        dest.parent.mkdir()
        (dest.parent / LOCK).touch(mode=0o600)
        shutil.copyfile(source / DB, dest)
        require(digest(dest) == checksum, "备份在恢复过程中发生变化，请重新校验。")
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
    "turns": "seq room prompt reply state", "assets": "id project room turn name bytes kind content",
    "version_groups": "project name stamp selected version high", "version_members": "asset number",
    "version_history": "project name version asset", "material_pins": "room project family asset",
    "material_choices": "project digest muted revision", "material_spans": "turn asset first last kind",
    "uploads": "asset digest", "personal": "id topic kind quote retired", "stale_personal": "turn",
    "old_removed": "source kind uid", "old_data": "id source uid revision state digest",
    "history_reviews": "id node prior adopted split correction undoable", "work_steps": "id state output",
    "waiting": "id room body", "reply_files": "asset message",
    "method_defs": "note fingerprint version", "method_reviews": "note revision feedback",
    "personal_sources": "entry source", "margin_versions": "margin revision body origin",
    "margin_posts": "id margin question answer", "route_notes": "id room turn document",
    "method_exams": "id note version fingerprint receipt summary",
    "method_challenges": "note revision", "method_retests": "exam revision",
    "method_tastes": "note turn choice revision", "method_impact": "id note turn issue output kind detail linked",
    "method_questions": "asked note destination topic signal answer mode applied decision effect",
    "research_paths": "id project root method probe previous experiment",
    "research_findings": "room path", "research_basis": "path turn quote statement",
    "work_probes": "experiment item step hypothesis distinction",
    "documents": "id project source goal version high scope", "document_versions": "doc version author detail pages",
    "document_edits": "doc part version anchor kind body kept owner",
    "document_reviews": "id doc part version based proposed reason seen proposed_at decision",
    "document_links": "doc turn version reason", "document_prints": "doc version sha pages bytes",
    "printed_copies": "doc version", "document_withdrawals": "doc version asset notice",
    "document_citations": "turn doc version", "prior_reads": "turn source",
    "cited_requests": "turn source chars",
    "project_guides": "turn project room first_char",
    "document_tasks": "id doc origin project room kind request needs cue deadline occasion first_file state reason schedule_source",
    "request_files": "turn exam_task",
    # Use the service's effective quote, even when the rest of that reply is stale.
    "current_corrections": "seq id project room topic kind quote event",
    "document_runs": "id task fingerprint state version companion",
    "document_bases": "run asset turn digest part quote",
    "build_steps": "note part tool spec drawing due mode",
    "build_offers": "id origin check_id evidence recorded", "build_archive": "note offer",
    "trial_receipts": "trial program_digest output_digest success",
    "experiments": "id plan state", "trials": "id state", "public_checks": "id state",
}


def review_rows(db, table, legal):
    if db is None:
        return {}
    fields = legal.split()
    if table == "cited_requests":
        # Revoking the source can hide a citation without changing its length.
        fields.append("""EXISTS(SELECT 1 FROM visible_prior_reads v
            WHERE v.turn=cited_requests.turn AND v.source=cited_requests.source)""")
    found = {}
    sql = f"SELECT {','.join(fields)} FROM {table}"
    if table == "request_files":
        # Zero means several exams matched. Ordinary messages have no binding.
        sql += " WHERE exam_task IS NOT NULL"
    for row in db.execute(sql):
        value = hashlib.sha256(repr(row).encode()).digest()
        # Project/room ID and the chosen original only. Neither file names
        # nor the family fingerprint should appear in the difference report.
        if table in ("version_groups", "version_history", "material_pins"):
            found[value] = (row[0], row[3])
        else:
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
        guard = stack.enter_context(stopped(target))
        current = None
        if old.exists():
            stack.enter_context(stopped(base))
            current = stack.enter_context(database(old))
        db = stack.enter_context(database(new))
        marker, = db.execute("SELECT restore_review FROM runtime WHERE id=1").fetchone()
        require(marker and marker != BACKUP, "this directory is not awaiting review")
        changes = {}
        for table, columns in _REVIEW.items():
            incoming = review_rows(db, table, columns)
            existing = review_rows(current, table, columns)
            changeset = incoming.keys() - existing.keys()
            missing = existing.keys() - incoming.keys()
            if incoming or existing:
                item = changes[table] = dict(recovered=len(incoming), recovered_only=len(changeset),
                                             current_only=len(missing))
                for side, rows, keys in (("recovered", incoming, changeset), ("current", existing, missing)):
                    values = [rows[k] for k in keys if rows[k] is not None]
                    if table in ("version_groups", "version_history", "material_pins"):
                        item[side + "_references"] = sorted(values, key=lambda v: (v[0], v[1] or 0))[:20]
                        values = [v[0] for v in values]
                    item[side + "_ids"] = sorted(set(values))[:20]
        state = (str(new.resolve()), snapshot_digest(new),
                 snapshot_digest(old) if current is not None else "no-original")
        token = hashlib.sha256(json.dumps(state).encode()).hexdigest()[:20]
        if acceptance is not None:
            require(token == acceptance, "数据有变化，请重新核对差异。")
            with contextlib.closing(sqlite3.connect(new)) as writer, writer:
                writer.execute("pragma trusted_schema=off")
                writer.execute("BEGIN IMMEDIATE")
                require(snapshot_digest(new) == state[1] and
                        (not old.exists() if current is None else snapshot_digest(old) == state[2]),
                        "数据有变化，请重新核对差异。")
                writer.execute("UPDATE runtime SET restore_review=NULL WHERE id=1")
            guard.write(approval(new))
            guard.truncate()
            guard.flush()
            os.fsync(guard.fileno())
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
    if command == "install":
        install(base, Path(params[0]), packaged=params[1] == "package")
        return
    if command == "model-home":
        model_home(base, Path(params[0]))
        return
    if command == "doctor":
        doctor(base)
    elif command in ("review-restore", "inspect-restore") and len(params) == 1:
        target = Path(params[0])
        if command == "inspect-restore":
            # A previous setup may have stopped between accepting the copy
            # and creating its new, local installation identity.
            with stopped(target), database(target / "data" / DB) as db:
                accepted = not pending(db)
            if accepted:
                check_home(target)
                print(json.dumps({"accepted": True}))
                return
        print(json.dumps(review_restore(base, target), ensure_ascii=False, indent=2))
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
