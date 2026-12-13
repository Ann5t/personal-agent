"""Verify the optional, immutable Android package using real paired desktop binaries."""

from __future__ import annotations

import argparse
from contextlib import ExitStack
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request
from urllib.error import HTTPError

from test_device import Device, opener


def exercise(executable: Path, apk: Path, runner: Path | None = None):
    with TemporaryDirectory() as temp, ExitStack() as stack:
        host = Device(Path(temp) / "host", executable, runner=runner)
        phone = Device(Path(temp) / "phone", executable, runner=runner)
        for app in [host, phone]:
            stack.callback(app.stop)
            app.start()
        expected = apk.read_bytes()
        digest = sha256(expected).hexdigest()
        host.manage("host", ip="127.0.0.1", name="台式电脑")
        phone.pair(host, "移动端测试")
        info = phone.api("overview")
        version = info["linked"]["version"]
        assert info["android_update"] == dict(
            version=version, size=len(expected), digest=digest
        )
        action = f"api/android-update/{version}/{digest}"

        def read(status=200, *, path=action, auth=True, workspace=phone.workspace):
            headers = {"x-workspace": workspace}
            if auth:
                headers["Authorization"] = "Bearer " + phone.token
            try:
                with opener.open(
                    Request(phone.url + path, headers=headers), timeout=52
                ) as response:
                    assert response.status == status == 200
                    assert (
                        response.headers.get_content_type()
                        == "application/vnd.android.package-archive"
                    )
                    assert int(response.headers["Content-Length"]) == len(expected)
                    assert response.read() == expected
            except HTTPError as e:
                assert e.code == status, e.code

        read(401, auth=False)
        read(502, workspace="")
        read(400, path=action[:-1])
        read(502, path=action.replace(digest, "a" * 64))
        read(502, path=action.replace("/" + version + "/", "/1.99.17/"))
        read()
        assert phone.api("overview")["revision"] == info["revision"]
        phone.manage("switch", remote=False)
        read(502)
        phone.manage("switch", remote=True)
        read()
        peer = host.manage("status")["host"]["peers"][0]["device"]["id"]
        host.manage("remove", id=peer)
        read(502)
        print("PASS: paired package equals signed APK, no workspace change")
        print(
            "PASS: no token, wrong workspace, malformed or stale offer, switch and revocation"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("apk", type=Path)
    parser.add_argument("--runner", type=Path)
    args = parser.parse_args()
    exercise(args.executable, args.apk, args.runner)
