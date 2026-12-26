"""Build the per-user preview installer using native or cross-host NSIS 3."""
from pathlib import Path, PurePosixPath
import os
import re
import subprocess
import tempfile

from check import ROOT, VERSION

# Only the host jobs that run on Windows. Linux isolation tools and desktop
# capture backends have system requirements that Windows does not meet.
HOST_FILES = (
    "preview-version", "pa_maintenance.py", "discovery_job.py", "history_terms.py", "private_model.py",
    "project_review.py", "method_exam.py", "method_compare.py",
    "explore.py", "memory_discovery.py", "notification_review.py", "notification-cases.json",
)


def contents(paths):
    """Generate matching installation and *non-recursive* removal lists."""
    install = ["!macro InstallContents"]
    remove = ["!macro RemoveContents path"]
    for sub in ("", "host/"):
        suffix = r"\host" if sub else ""
        if sub:
            install.append(r'  SetOutPath "$INSTDIR\incoming\host"')
        for name in sorted(paths):
            path = PurePosixPath(name)
            if path.as_posix() != name or path.parent.as_posix() not in (".", "host") or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", path.name):
                raise ValueError(f"Unsafe payload name {name!r}")
            if name == sub + path.name:
                install.append('  File "${PAYLOAD}/' + name + '"')
                remove.append('  Delete "${path}' + suffix + '\\' + path.name + '"')
    remove.append(r'  RMDir "${path}\host"')
    return "\n".join([*install, "!macroend", *remove, "!macroend", ""])


def build(dest, files):
    dest = Path(dest).resolve()
    if dest.exists() or dest.is_symlink():
        raise FileExistsError(dest)
    spec = Path(__file__).with_name("windows.nsi").resolve()
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        root = Path(tmp)
        (root / "host").mkdir()
        (root / "contents.nsh").write_text(contents(files), encoding="utf8", newline="\n")
        for name, data in files.items():
            if not data:
                raise ValueError(f"Empty Windows input {name}")
            (root / name).write_bytes(data)
        options = {
            "PAYLOAD": root.as_posix(),
            "VERSION": VERSION,
            "NUMERIC_VERSION": VERSION.replace("-preview.", "."),
            "MARK_ICON": (ROOT / "apps/hub/mark.ico").as_posix(),
            "OUTPUT": dest.as_posix(),
        }
        if any(set(value) & set('$"\r\n') for value in options.values()):
            raise ValueError("Use a simple build path without dollar signs or quotes")
        flag = "/" if os.name == "nt" else "-"
        subprocess.run([os.getenv("MAKENSIS", "makensis"), flag + "V2", flag + "WX",
                        *(f"{flag}D{key}={value}" for key, value in options.items()), str(spec)], check=True)
        if not dest.is_file() or dest.stat().st_size < 1024:
            raise ValueError("NSIS produced no installer")
