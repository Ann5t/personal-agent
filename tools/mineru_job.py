"""Service helper. Reads one private task directory and emits safe progress only."""
import os
import sys
from contextlib import contextmanager
from pathlib import Path
from urllib.error import HTTPError


@contextmanager
def exclusive(task):
    with (task / "conversion.lock").open("a+b") as guard:
        try:
            if os.name == "nt":
                import msvcrt
                guard.seek(0)
                msvcrt.locking(guard.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as error:
            raise ValueError("这个文件已在后台解析") from error
        yield


def report(message):
    print(message, flush=True)


def run(task):
    from mineru_archive import merged_archive
    with exclusive(task):
        merged_archive(task / "source.pdf", task, os.getenv("MINERU_TOKEN"), report)


if __name__ == "__main__":
    try:
        run(Path(sys.argv[1]))
    except Exception as exc:
        message = type(exc).__name__
        if isinstance(exc, HTTPError):
            message = f"HTTP {exc.code}"
        elif isinstance(exc, ImportError):
            message = "服务端缺少解析依赖"
        elif type(exc) is ValueError:
            message = str(exc).splitlines()[0][:150] if str(exc) else "无效结果"
        report("失败 · " + message)
        sys.exit(1)
