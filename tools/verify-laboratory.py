"""Run real MXC/bubblewrap processes from a scripted model and paired client."""
import base64
import contextlib
import io
import runpy
import time
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from test_device import Device, wait

helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask, upload = helper["ask"], helper["upload"]


def write(path, content, deliver=True):
    return "write_file", dict(path=path, content=content, deliver=deliver, append=False)


def check(code, *inputs):
    return "run_python", dict(code=code, inputs=list(inputs))



def wheel_fixture(bad=False, native=False):
    import hashlib
    output=io.BytesIO()
    root="readout_math-1.0.dist-info/"
    wheel=("Wheel-Version: 1.0\nRoot-Is-Purelib: " + ("false" if native else "true") + "\nTag: py3-none-any\n")
    entries={root+"WHEEL": wheel.encode(),
             root+"METADATA": b"Metadata-Version: 2.4\nName: readout_math\nVersion: 1.0\n",
             "readout_math/__init__.py": b"def measured(x): return sum(x) + 2\n"}
    with zipfile.ZipFile(output,"w",compression=zipfile.ZIP_DEFLATED) as z:
        record=""
        for name, data in entries.items():
            h=base64.urlsafe_b64encode(hashlib.sha256(data).digest()).decode().rstrip("=")
            z.writestr(name,data)
            if bad and name.startswith("readout_math/"):
                h="stale-checksum"
            record+=f"{name},sha256={h},{len(data)}\n"
        z.writestr(root+"RECORD",record+root+"RECORD,,\n")
    return output.getvalue()


def exercise(root, exe, server):
    with contextlib.ExitStack() as stack:
        host, phone = (Device(root / n, exe) for n in ("host", "phone"))
        for d in (host, phone):
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "平板")
        host.api("configure",input={"service":{"name":"验证","api":"chat",
            "endpoint":f"http://127.0.0.1:{server.server_port}", "models":[{"id":"qa"}]}})
        choice=phone.api("overview")["defaults"]
        scope=phone.api("create",kind="project",title="验收项目")["id"]

        def run(*actions):
            answer=ask(phone,scope,choice,"请执行并核对输出",server,list(actions))
            assert answer["phase"]=="complete", answer
            return answer["details"]

        simple=check("print(12)")
        for d in (host,phone):
            try:
                d.manage("auto_checks",enabled=True)
                raise AssertionError("unverified sandbox or paired client granted auto checks")
            except RuntimeError:
                pass
        host.manage("executor",enabled=True,workspace="")
        def unoffered():
            refused=ask(phone,scope,choice,"只测试拒绝",server,[simple])
            assert refused["phase"]=="failed" and len(server.calls)==1, refused
            assert not refused["details"].get("activity") and not refused["details"]["files"]
        unoffered()
        assert not any(t.get("function",{}).get("name")=="run_python" for t in server.calls[0]["tools"])
        print("PASS auto checks are separate from approved jobs")
        state=host.manage("auto_checks",enabled=True)
        assert state["executor"]["auto_checks"]
        host.stop()
        host.start()
        wait(lambda:host.manage("status")["executor"]["ready"])
        assert host.manage("status")["executor"]["auto_checks"]

        original=b"\0\0\0\x03\x07\x05"
        doc,=phone.api("upload",space=scope,files=[upload("测量.dat",original)])
        dataset=dict(file="测量.dat",path="data/reading.bin",offset=3,bytes=3)
        code=("from sensor.core import total\nfrom pathlib import Path\n"
              "data=Path('data/reading.bin').read_bytes()\n"
              "assert data==bytes([3,7,5]),data\nassert total(data)==15, 'formula-error'\n"
              "print('sum=', total(data))\nemit('统计.csv','total\\n15\\n')\n"
              "emit('原始数据.dat',data)\n")
        bad=write("sensor/core.py","def total(values): return min(values)\n")
        good=write("sensor/core.py","def total(values): return sum(values)\n")
        actions=run(write("sensor/__init__.py","# package\n"),bad,
                    check("emit('not-ready.txt','bad')\n"+code,dataset),
                    good,check(code,dataset),("read_work_file",dict(path="统计.csv",start=0)))
        steps=actions["activity"]
        assert not steps[2]["success"] and "formula-error" in steps[2].get("check",{}).get("output",""), steps
        assert steps[4]["success"] and "sum= 15" in steps[4]["check"]["output"],steps
        assert "formula-error" in helper["replay"](server.calls[3])
        assert "sum= 15" in helper["replay"](server.calls[5])

        def content(identifier):
            return base64.b64decode(phone.api("content",id=identifier,download=True)["data"])

        files={d["name"]:content(d["id"]) for d in phone.api("files",space=scope)}
        assert files["统计.csv"]==b"total\n15\n" and files["原始数据.dat"]==original[3:], files.keys()
        assert files["测量.dat"]==original and "not-ready.txt" not in files
        with zipfile.ZipFile(io.BytesIO(files["项目文件.zip"])) as archive:
            assert b"sum" in archive.read("sensor/core.py")
        assert any(c["id"]==doc["id"] for c in actions["citations"])
        print("PASS real Python, multi-file package, fix after assertion, exact text and binary output")


        libs=['readout_math-1.0-py3-none-any.whl','corrupt.whl','native.whl']
        wheels=[wheel_fixture(),wheel_fixture(bad=True),wheel_fixture(native=True)]
        phone.api("upload", space=scope, files=[upload(n,b) for n,b in zip(libs,wheels)])
        def call(name):
            return check("install_wheel('pkg/input.whl')\nimport readout_math as rm\nprint(rm.measured([7,8]))",
                         dict(file=name,path="pkg/input.whl",offset=0,bytes=0))
        steps=run(call(libs[0]),check("import readout_math"),call(libs[1]),call(libs[2]))["activity"]
        assert steps[0]["success"] and "17" in steps[0]["check"]["output"],steps
        assert not any(s["success"] for s in steps[1:]),steps
        for step, phrase in zip(steps[1:],["ModuleNotFoundError","wheel digest mismatch","portable Python"]):
            assert phrase in step["check"]["output"],step
        print("PASS local wheel dependency, no carry-over, digest and platform checks")

        blocked=run(check("print('no')",dict(dataset,path="../outside.bin")),
                    check("from pathlib import Path\nPath('d.bin').write_bytes(b'bad')",dict(dataset,path="d.bin")),
                    check("emit('../bad.txt','wrong')"))
        assert not any(s["success"] for s in blocked["activity"]),blocked["activity"]
        assert content(doc["id"])==original and not blocked["files"]
        print("PASS readonly inputs and safe output names")

        with ThreadPoolExecutor(1) as pool:
            start=time.monotonic()
            job=pool.submit(run,check("import time\ntime.sleep(15)\nemit('must-not-exist.txt','late')"))
            def in_progress():
                thread=phone.api("thread",id=scope)["messages"]
                return any(m["phase"]=="running" and any(a["action"]=="正在隔离验证"
                           for a in m["details"].get("activity",[])) for m in thread)
            wait(in_progress)
            time.sleep(.5)
            host.manage("auto_checks",enabled=False)
            stopped=job.result(timeout=10)
            assert time.monotonic()-start<13
            assert not stopped["files"] and not stopped["activity"][0]["success"],stopped
        unoffered()
        print("PASS revocation cancels active code and disables further calls")
        host.manage("auto_checks",enabled=True)
        host.manage("executor",enabled=False,workspace="")
        assert not host.manage("status")["executor"]["auto_checks"]


if __name__=="__main__":
    helper["suite"](exercise)
