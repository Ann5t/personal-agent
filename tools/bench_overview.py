"""Compare local engines. Use a private, disposable PostgreSQL cluster only."""

import json
import sqlite3
import statistics
import sys
import tempfile
import time
from pathlib import Path
import uuid


def measure(name, db):
    sql = db.execute
    if name == "sqlite":
        sql("pragma journal_mode=wal")
        sql("pragma synchronous=full")
        print(name, sqlite3.sqlite_version)
    else:
        print(name, db.info.server_version)
    sql(
        "create table rooms (id integer primary key, title text not null, updated integer not null, config text not null)"
    )
    sql("create index recent on rooms(updated desc,id desc)")
    rows = [(i, "合成对话 " + str(i), i, "x" * 200) for i in range(10000)]
    with db.transaction() if name == "postgres" else db:
        cur = db.cursor()
        cur.executemany(
            "insert into rooms values("
            + ",".join(["?" if name == "sqlite" else "%s"] * 4)
            + ")",
            rows,
        )
        cur.close()
    sql("analyze rooms")
    for label, q in [
        ("full", "select * from rooms order by updated desc,id desc"),
        (
            "page",
            "select id,title,updated from rooms order by updated desc,id desc limit 50",
        ),
        ("write", "update rooms set updated=updated+1 where id=2"),
    ]:
        samples = []
        for _ in range(33):
            t = time.perf_counter()
            res = sql(q)
            if label == "write":
                db.commit()
                size = 0
            else:
                result = res.fetchall()
                assert len(result) == (50 if label == "page" else 10000)
                size = len(
                    json.dumps(
                        result, ensure_ascii=False, separators=(",", ":")
                    ).encode()
                )
            samples.append((time.perf_counter() - t) * 1000)
        s = samples[3:]
        print(label, size, round(statistics.median(s), 3), round(sorted(s)[28], 3))
    assert sql("select updated from rooms where id=2").fetchone() == (35,)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as root:
        db = sqlite3.connect(Path(root) / "test.sqlite")
        try:
            measure("sqlite", db)
        finally:
            db.close()
    if len(sys.argv) > 1:
        import psycopg

        if not Path(sys.argv[1]).is_absolute():
            raise ValueError("expected private socket directory")
        with psycopg.connect(
            host=sys.argv[1], dbname="postgres", user="lab", autocommit=True
        ) as con:
            schema = "bench_" + uuid.uuid4().hex
            con.execute("create schema " + schema)
            try:
                con.execute("set search_path=" + schema)
                print(
                    "fsync, synchronous_commit:",
                    con.execute(
                        "select current_setting('fsync'), current_setting('synchronous_commit')"
                    ).fetchone(),
                )
                measure("postgres", con)
            finally:
                con.execute("drop schema " + schema + " cascade")
