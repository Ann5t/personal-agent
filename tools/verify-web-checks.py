"""A local provider steers real offline mobile/desktop page checks."""
from contextlib import ExitStack
from pathlib import Path
from test_device import Device,wait
import base64
import runpy

tools=runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask,replay=tools["ask"],tools["replay"]

def write(path,text):
    return ("write_file",dict(path=path,content=text,append=False,deliver=True))

def look(wide=False,steps=(),photo=""):
    return ("check_webpage",dict(path="app/index.html",wide=wide,steps=steps,screenshot=photo))

def step(kind,x=0,y=0,value=""):
    return dict(action=kind,x=x,y=y,value=value)

def exercise(root,exe,server):
    with ExitStack() as stack:
        host, phone = (Device(root/k, exe) for k in ("owner","phone"))
        for d in [host,phone]:
            stack.callback(d.stop)
            d.start()
        host.manage("host",name="开发主机",ip="127.0.0.1")
        phone.pair(host,"手机")
        host.api("configure",input={"service":{"name":"测试","api":"chat",
            "endpoint":f"http://127.0.0.1:{server.server_port}",
            "models":[{"id":"vision","images":True},{"id":"text"}]}})
        scope=phone.api("create",kind="project",title="远程开发")["id"]
        choice=phone.api("overview")["defaults"]
        def run(actions):
            return ask(phone,scope,choice,"校验页面",server,actions)
        def blocked():
            absent=run([look()])
            assert absent["phase"]=="failed" and len(server.calls)==1
            assert not any(t.get("function",{}).get("name")=="check_webpage" for t in server.calls[0]["tools"])
        blocked()
        host.manage("preview",enabled=True,workspace="")
        wait(lambda:host.manage("status")["preview"]["ready"])
        blocked()
        try:
            phone.manage("page_checks",enabled=True)
        except RuntimeError:
            pass
        else:
            raise AssertionError("a different device granted browser access")
        host.manage("page_checks",enabled=True)
        print("PASS manual preview does not grant automatic checks, permission stays local",flush=True)
        html=write("app/index.html",'''<!doctype html><meta charset=utf-8>
        <link rel="stylesheet" href="style.css"><input placeholder="测试文本"><button>计算</button>
        <p>初始</p><script type="module" src="run.js"></script>''')
        js=write("app/run.js",'''document.querySelector('button').onclick=()=>{
        document.querySelector('p').textContent=document.querySelector('input').value+'完成'
        }''')
        css=write("app/style.css","body{margin:0}input,button{box-sizing:border-box;width:100%;height:100px;display:block}")
        wide=write("app/style.css","body{width:813px}")
        actions=[step("tap",30,36),step("text",value="求导"),step("key",value="Tab"),step("tap",30,137)]
        result=run([html,wide,js,look(),css,look(steps=actions,photo="窄屏.jpg"),look(True)])
        steps=result["details"]["activity"]
        assert result["phase"]=="complete" and len(steps)==7,steps
        assert not steps[3]["success"] and "超宽" in steps[3]["check"]["output"],steps
        assert steps[5]["success"] and steps[5]["check"]["created"]==["窄屏.jpg"],steps
        assert "求导完成" in replay(server.calls[6]),steps
        assert "data:image/jpeg;base64," in replay(server.calls[6])
        assert steps[6]["success"] and "1100×700" in steps[6]["check"]["output"]
        images=[x for x in phone.api("files",space=scope) if x["name"]=="窄屏.jpg"]
        raw=base64.b64decode(phone.api("content",id=images[0]["id"],download=True)["data"])
        assert raw.startswith(b'\xff\xd8')
        print("PASS vision, real JS modules, failed width check, isolated edits, input, click, screenshot and new desktop check",flush=True)
        plain=dict(choice,model="text")
        response=ask(phone,scope,plain,"再测一次文字",server,
            [html,css,js,look(steps=[step("tap",9999,100)]),look(steps=actions)])
        last=response["details"]["activity"]
        assert not last[-2]["success"] and last[-1]["success"],last
        wire=replay(server.calls[-1])
        assert "求导完成" in wire and "data:image" not in wire
        host.manage("preview",enabled=False,workspace="")
        assert not host.manage("status")["preview"]["checks"]
        blocked()
        print("PASS text-only observation, outside input rejected, runtime shutdown clears grant")

if __name__=="__main__":
    tools["suite"](exercise)
