"""Use paired disposable apps, an opt-in local runtime and real isolated JS/TS checks."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
import runpy
import shutil
import sys
import time

from test_device import Device, wait

helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))


def javascript(code, *inputs):
    return "run_javascript", dict(code=code, inputs=inputs)


def exercise(root, exe, server):
    with ExitStack() as stack:
        host, phone = [Device(root / name, exe) for name in ("host", "phone")]
        for d in (host, phone):
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "手机")
        host.api("configure", input={"service": dict(
            name="测试", api="chat", endpoint=f"http://127.0.0.1:{server.server_port}",
            models=[dict(id="fake")],
        )})
        space = phone.api("create", kind="project", title="终端工具")["id"]
        choice = phone.api("overview")["defaults"]
        def run(*actions):
            response = helper["ask"](phone, space, choice, "检查运行结果", server, list(actions))
            assert response["phase"] == "complete", response
            return response["details"]

        def status():
            return host.manage("status")["executor"]["node"]

        def refuse(device):
            try:
                device.manage("node_runtime", enabled=True)
            except RuntimeError:
                return
            raise AssertionError("unapproved install")

        refuse(host)
        refuse(phone)
        assert not status()["ready"]
        host.manage("executor", enabled=True, workspace="")
        wait(lambda: host.manage("status")["executor"]["ready"])
        host.manage("auto_checks", enabled=True)
        run()
        assert all(t["function"]["name"] != "run_javascript" for t in server.calls[0]["tools"])
        print("PASS only local device can opt in, default is off", flush=True)
        if args.live:
            if args.public_dns:
                host.api("public_dns", expected="system", chosen="cloudflare")
            host.manage("node_runtime", enabled=True)
            host.manage("node_runtime", enabled=False)
            assert not status()["installing"]
            host.manage("node_runtime", enabled=True)
            wait(lambda: not status()["installing"], timeout=630)
            s = status()
            assert s["ready"] and s["bytes"] == s["total"], s
            print("PASS canceled first transfer, verified download and sandbox probe", flush=True)
        host.stop()
        cache = host.home / "node-lab.pack"
        if args.offline:
            shutil.copyfile(args.offline, cache)
        host.start()
        wait(lambda: host.manage("status")["executor"]["ready"])
        assert status()["ready"], status()
        dataset = dict(file="采样.dat", path="input/raw.bin", offset=1, bytes=3)
        raw = b"\x00\x01\x04\x07"
        phone.api("upload", space=space, files=[helper["upload"]("采样.dat", raw)])
        code = """const {sum} = await import('./calc/sum.mts')
const data = require('node:fs').readFileSync('input/raw.bin')
const assert = require('node:assert/strict')
assert.equal(sum(data), 12, 'incorrect total')
console.log('verified', sum(data))
emit('测量.csv','total\\n'+sum(data)+'\\n')
emit('摘取.bin',data)
"""
        def module(impl):
            return "write_file", dict(path="calc/sum.mts", content="export const sum=(values:Uint8Array)=>"+impl,
                                      append=False, deliver=True)
        result = run(
            module("values[0]"),
            javascript(code, dataset),
            module("values.reduce((a,b)=>a+b,0)"),
            javascript(code, dataset),
        )
        steps = result["activity"]
        assert not steps[1]["success"] and "incorrect total" in steps[1].get("check",{}).get("output",""), steps
        assert steps[3]["success"] and "verified 12" in steps[3]["check"]["output"], steps
        assert "Node.js" in steps[3]["check"]["runtime"]
        assert "incorrect total" in helper["replay"](server.calls[2])
        contents = {d["name"]:base64.b64decode(phone.api("content", id=d["id"], download=True)["data"])
                    for d in phone.api("files",space=space)}
        assert contents["测量.csv"]==b"total\n12\n" and contents["摘取.bin"]==raw[1:] and contents["采样.dat"]==raw
        print("PASS real JS and TS, failed assertion fixed, return binary and CSV to phone", flush=True)
        two = run(
            javascript("require('node:fs').writeFileSync('input/raw.bin','no')",dataset),
            javascript("emit('../bad.csv','bad')"),
        )
        assert all(not a["success"] for a in two["activity"]) and not two["files"]
        print("PASS protected inputs and output names", flush=True)

        def flip():
            with cache.open("r+b") as f:
                f.seek(-50, 2)
                old = f.read(1)
                f.seek(-1, 1)
                f.write(bytes([old[0]^1]))
        flip()
        rejected = run(javascript("console.log('never')"))
        assert not rejected["activity"][0]["success"] and not status()["ready"], rejected
        flip()
        print("PASS executable integrity checked at launch", flush=True)
        host.stop()
        host.start()
        wait(lambda: host.manage("status")["executor"]["ready"])
        with ThreadPoolExecutor(1) as pool:
            started = time.monotonic()
            job = pool.submit(run, javascript(
                "await new Promise(r=>setTimeout(r,16000));emit('late.txt','late')"
            ))
            def started_check():
                rows = phone.api("thread", id=space)["messages"]
                return any(m["phase"] == "running" and any(a["action"] == "正在隔离验证"
                           for a in m["details"].get("activity",[])) for m in rows)
            wait(started_check)
            time.sleep(.6)
            host.manage("node_runtime", enabled=False)
            outcome = job.result(timeout=12)
            assert not cache.exists() and not status()["ready"]
            assert time.monotonic() - started < 14
            assert not outcome["activity"][0]["success"] and not outcome["files"]
        run()
        names = [t["function"]["name"] for t in server.calls[0]["tools"]]
        assert "run_javascript" not in names and "run_python" in names
        print("PASS removal interrupts the active check and preserves Python access", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--offline", type=Path, help="Already verified raw Node binary for this platform")
    inputs.add_argument("--live", action="store_true")
    parser.add_argument("--public-dns",action="store_true")
    args = parser.parse_args()
    sys.argv = sys.argv[:2]
    helper["suite"](exercise)
