"""Local mixed workload. Optional argument: disposable PostgreSQL Unix socket."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from threading import Barrier, Lock
import sqlite3
import statistics
import sys
import tempfile
import time
import uuid


def run(connect, postgres, writers):
    def sql(s):
        return s.replace("?", "%s") if postgres else s

    with closing(connect()) as c:
        c.execute("create table msgs(id integer primary key,room integer,body text)")
        c.execute("create index history on msgs(room,id desc)")
        with c.cursor() if postgres else closing(c.cursor()) as cur:
            c.execute("begin")
            cur.executemany(
                sql("insert into msgs values(?,?,?)"),
                [(i, i % 50, "历史消息" * 180) for i in range(5000)],
            )
            c.execute("commit")
        c.execute("analyze msgs")
    start = Barrier(4 + writers, timeout=30)
    lock = Lock()

    def worker(i):
        samples = []
        with closing(connect()) as db:
            start.wait()
            for n in range(100):
                begin = time.perf_counter()
                if i == 0:
                    rows = db.execute(
                        "select room,max(id) from msgs group by room order by max(id) desc"
                    ).fetchall()
                    assert len(rows) == 50
                elif i < 4:
                    rows = db.execute(
                        sql(
                            "select id,body from msgs where room=? order by id desc limit 30"
                        ),
                        (n % 50,),
                    ).fetchall()
                    assert len(rows) == 30 and rows[0][0] > rows[-1][0]
                else:
                    # Include application-level writer wait in latency.
                    def write():
                        db.execute(
                            sql("insert into msgs values(?,?,?)"),
                            (
                                5000 + (i - 4) * 100 + n,
                                n % 50,
                                "写入内容" * (180 if i % 2 else 800),
                            ),
                        )

                    if postgres:
                        write()
                    else:
                        with lock:
                            write()
                samples.append((time.perf_counter() - begin) * 1000)
                time.sleep(0.004)
        return samples

    with ThreadPoolExecutor(max_workers=4 + writers) as pool:
        out = list(pool.map(worker, range(4 + writers)))
    with closing(connect()) as c:
        assert (
            c.execute("select count(*) from msgs").fetchone()[0] == 5000 + writers * 100
        )
        assert (
            c.execute(
                "select count(*) from msgs where id>=5000 and room=id%50"
            ).fetchone()[0]
            == writers * 100
        )
    for kind, group in [("list", out[:1]), ("history", out[1:4]), ("write", out[4:])]:
        times = sorted(sum(group, []))
        print(
            "postgres" if postgres else "sqlite",
            writers,
            kind,
            "median/p95/p99 ms",
            *[
                round(t, 3)
                for t in (
                    statistics.median(times),
                    times[len(times) * 95 // 100 - 1],
                    times[len(times) * 99 // 100 - 1],
                )
            ],
        )


def main():
    for writers in (2, 6):
        with tempfile.TemporaryDirectory() as tmp:

            def sqlite():
                c = sqlite3.connect(Path(tmp) / "chat.db", isolation_level=None)
                assert c.execute("pragma journal_mode=wal").fetchone() == ("wal",)
                c.execute("pragma synchronous=full")
                return c

            run(sqlite, False, writers)
        if len(sys.argv) > 1:
            import psycopg

            if not Path(sys.argv[1]).is_absolute():
                raise ValueError("private local socket path required")
            schema = "bench_" + uuid.uuid4().hex

            def pg():
                return psycopg.connect(
                    host=sys.argv[1],
                    dbname="postgres",
                    user="lab",
                    autocommit=True,
                    options="-c search_path=" + schema,
                )

            with closing(pg()) as db:
                db.execute("create schema " + schema)
                try:
                    run(pg, True, writers)
                finally:
                    db.execute("drop schema " + schema + " cascade")


if __name__ == "__main__":
    main()
