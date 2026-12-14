"""Offline package fixtures or opt-in HTTPS transfer at the local device only."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import runpy
import sys

from test_device import Device, wait

helper=runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask=helper["ask"]
mods=json.loads((Path(__file__).resolve().parents[1]/"apps/hub/src/python-packages.json").read_text())


def supply(home, path):
    header=hashlib.sha256(''.join(m['sha256'] for m in mods).encode()).hexdigest()
    with (home/'python-lab.pack').open('xb') as file:
        file.write(f"PA-PY-1\n{header}\n".encode())
        for m in mods:
            b=(path / m['filename']).read_bytes()
            assert hashlib.sha256(b).hexdigest()==m['sha256']
            file.write(b)


def suite(root, exe, server):
    with contextlib.ExitStack() as stack:
        host, phone = (Device(root/n, exe) for n in ("host","phone"))
        for node in (host, phone):
            stack.callback(node.stop)
            node.start()
        host.manage("host",name="设备",ip="127.0.0.1")
        phone.pair(host,"手机")
        host.api("configure",input={"service":{"name":"验证","api":"chat",
            "endpoint":f"http://127.0.0.1:{server.server_port}","models":[{"id":"qa"}]}})
        choice=phone.api("overview")["defaults"]
        scope=phone.api("create",kind="project",title="离线环境")["id"]
        def status():
            return host.manage('status')['executor']['packages']
        def refused(client):
            try:
                client.manage("python_packages",enabled=True)
            except RuntimeError:
                return
            raise AssertionError("installed without local consent")
        assert not status()["ready"]
        refused(phone)
        refused(host)
        host.manage("executor",enabled=True,workspace="")
        wait(lambda:host.manage("status")["executor"]["ready"])
        host.manage("auto_checks",enabled=True)
        if args.live:
            if args.public_dns:
                host.api("public_dns",expected="system",chosen="cloudflare")
            host.manage('python_packages',enabled=True)
            host.manage('python_packages',enabled=False)
            assert not status()['installing']
            host.manage('python_packages',enabled=True)
            wait(lambda: not status()['installing'],timeout=320)
            s=status()
            assert s['ready'] and s['bytes']==s['total'],s
            print('PASS canceled first transfer, downloaded pinned wheels, checked lengths and hashes',flush=True)
        host.stop()
        if args.offline:
            supply(host.home,args.offline)
        host.start()
        wait(lambda:host.manage("status")["executor"]["ready"])
        assert status()['ready']
        def use(code,names):
            action="run_python",dict(code=code,packages=names,inputs=[])
            result=ask(phone,scope,choice,"请校验",server,[action])
            assert result['phase']=='complete',result
            return result['details']['activity'][0]
        def real(code,names):
            step=use(code,names)
            assert step['success'],step
            assert 'checked' in step['check']['output'],step
        real("""from sympy import symbols, diff
x=symbols('x')
assert diff(x**3,x)==3*x**2
print('checked')""", ["sympy"])
        print("PASS real symbolic derivative with automatic mpmath",flush=True)
        real("""import io,xlsxwriter,openpyxl
out=io.BytesIO()
workbook=xlsxwriter.Workbook(out,{'in_memory': True})
workbook.add_worksheet().write('A1',17)
workbook.close()
assert openpyxl.load_workbook(io.BytesIO(out.getvalue())).active['A1'].value==17
emit('结果.xlsx',out.getvalue())
print('checked')""", ["xlsxwriter","openpyxl"])
        real("""from markdown_it import MarkdownIt
from tabulate import tabulate
from pypdf import PdfWriter
assert PdfWriter() and '<strong>' in MarkdownIt().render('**X**')
assert '37' in tabulate([[37]])
print('checked')""", ["markdown_it","pypdf","tabulate"])
        print("PASS real spreadsheet round trip, table, markdown and document modules",flush=True)
        assert not use("print(1)",["private-not-an-installed-distribution"])['success']
        assert not use("import sympy",[])['success']
        with (host.home/"python-lab.pack").open("r+b") as f:
            f.seek(-2, os.SEEK_END)
            data = f.read(1)
            f.seek(-2, os.SEEK_END)
            f.write(bytes([data[0]^1]))
        assert not use("import xlsxwriter",["xlsxwriter"])['success']
        assert not status()['ready']
        host.manage('python_packages',enabled=False)
        assert not (host.home/"python-lab.pack").exists()
        assert not use("import xlsxwriter",["xlsxwriter"])['success']
        print("PASS foreign name denied, modules scoped to one call, altered wheel rejected, cache removed")


if __name__ == '__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument("exe",type=Path)
    group=parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--live",action="store_true")
    group.add_argument("--offline",type=Path)
    parser.add_argument("--public-dns",action="store_true")
    args=parser.parse_args()
    sys.argv=sys.argv[:2]
    helper["suite"](suite)
