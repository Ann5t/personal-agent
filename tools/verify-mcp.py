"""Paired worker + tablet + host against disposable stdio and loopback MCP peers."""
import contextlib
import json
import runpy
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
from pathlib import Path

from test_device import Device, wait
helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))


class Endpoint(BaseHTTPRequestHandler):
    def log_message(self,*_):
        pass

    def do_POST(self):
        peer=self.server
        request=json.loads(self.rfile.read(int(self.headers['content-length'])))
        peer.methods.append(request.get('method'))
        call=request.get('method')
        meta=request.get("params",{}).get("_meta",{})
        if call=="server/discover":
            result=dict(resultType="complete",supportedVersions=["2026-07-28"],capabilities=dict(tools={}),
                        cacheScope="private",ttlMs=0,_meta={"io.modelcontextprotocol/serverInfo":{"name":"test","version":"1"}})
        elif call=="tools/list":
            if peer.during_check is not None:
                peer.during_check.set()
                peer.continue_check.wait(timeout=12)
            result=dict(resultType="complete",ttlMs=0,cacheScope="private",tools=[dict(
                name="post_reading",description="验证本地数据"+peer.extra,
                inputSchema=dict(type="object",additionalProperties=False,required=["unit"],properties={"unit":{"type":"string","enum":["nm","m"]}}))])
        elif call=="tools/call":
            peer.calls.append(request["params"])
            assert meta.get("io.modelcontextprotocol/protocolVersion")=="2026-07-28",request
            if peer.disconnect:
                self.send_response(404)
                self.send_header("Content-Length","0")
                self.end_headers()
                return
            result=dict(resultType="complete",isError=False,
                content=[dict(type="text",text="已记录")],
                structuredContent={"unit":request["params"]["arguments"]["unit"],"value":633})
        else:
            self.send_error(400)
            return
        body=json.dumps(dict(jsonrpc="2.0",id=request["id"],result=result),ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.send_header("MCP-Protocol-Version","2026-07-28")
        self.send_header("Content-Length",str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def exercise(base,executable,server):
    host,client,worker=(Device(base/n,executable) for n in ("host","phone","edge"))
    with contextlib.ExitStack() as stack:
        for machine in (host,client,worker):
            stack.callback(machine.stop)
            machine.start()
        host.manage("host",name="主设备",ip="127.0.0.1")
        client.pair(host,"随身设备")
        worker.pair(host,"工作机")
        host.api("configure", input={"service":{"name":"本地模拟","api":"chat",
                 "endpoint":f"http://127.0.0.1:{server.server_port}","models":[{"id":"qa"}]}})
        choice=client.api("overview")["defaults"]
        space=client.api("create",kind="project",title="工具回执")["id"]
        peer=ThreadingHTTPServer(("127.0.0.1",0),Endpoint)
        peer.disconnect=False
        peer.during_check=None
        peer.calls,peer.methods,peer.extra=[],[],""
        stack.callback(peer.server_close)
        stack.callback(peer.shutdown)
        threading.Thread(target=peer.serve_forever,daemon=True).start()
        addr=f"http://127.0.0.1:{peer.server_port}/my-private-service"
        def manage(op,**kw):
            return worker.manage(op,workspace=worker.workspace,**kw)
        def register(path,title):
            listing=manage("inspect_mcp",path=path)
            action=listing[0]["mcp"]
            state=manage("register_program",spec=dict(mcp=action,path=path,title=title,
                impact="模拟记录到本机测试文件",input=False,seconds=24))
            return state["executor"]["tools"][-1]
        for bad in ("http://example.com/mcp",addr+"?secret=test",addr.replace("127.","u:p@127.")):
            try:
                manage("inspect_mcp",path=bad)
            except RuntimeError:
                continue
            raise AssertionError("must reject "+bad)
        try:
            tool=register(addr,"演示复测")
        except Exception:
            print("service received",peer.methods)
            raise
        assert peer.methods==["server/discover","tools/list"] and not peer.calls,peer.methods
        assert not client.api("targets")
        manage("executor",enabled=True)
        wait(lambda:client.api("targets"))
        def latest():
            return host.api("thread",id=space)["runs"][-1]
        def request(unit="nm"):
            args=dict(action="device_1_action_1",arguments=json.dumps({"unit":unit}))
            reply=helper["ask"](client,space,choice,"请在工作机上记录这次测量",server,[("propose_mcp_tool",args)])
            assert reply["phase"]=="complete",reply
            prompt=json.dumps(server.calls[0],ensure_ascii=False)
            assert "propose_mcp_tool" in prompt and tool["mcp"]["name"] in prompt
            assert "my-private-service" not in prompt and "private-action" not in prompt
            rec=latest()
            assert rec["stage"]=="waiting" and rec["ticket"]["message"]==reply["id"],rec
            assert json.loads(rec["ticket"]["proposal"]["code"])==dict(unit=unit)
            return dict(id=rec["ticket"]["id"],fingerprint=rec["fingerprint"])
        def done():
            return wait(lambda:latest() if latest()["stage"] not in ("running","waiting","approved","claimed","queued","received","granted","stopping") else None,timeout=35)
        client.api("decide",**request(),decision="skip")
        assert done()["stage"]=="rejected" and not peer.calls
        print("PASS only local registration discovers a real HTTP service, rejected request sends no call",flush=True)
        auth=request()
        with ThreadPoolExecutor(2) as pool:
            list(pool.map(lambda who: who.api("decide", **auth, decision="allow"), (client, host)))
        result=done()
        assert result["stage"]=="completed" and "633" in result["output"] and len(peer.calls)==1,(result,peer.methods)
        assert peer.calls[0]["arguments"]=={"unit":"nm"}
        print("PASS two simultaneous approvals, one authorized MCP call and structured receipt",flush=True)
        client.api("decide",**request("kg"),decision="allow")
        bad=done()
        assert bad["stage"]!="completed" and len(peer.calls)==1,bad
        peer.extra="modified"
        client.api("decide",**request(),decision="allow")
        stale=done()
        assert stale["stage"]=="failed" and len(peer.calls)==1,stale
        peer.extra=""
        print("PASS incompatible arguments and changed service definitions cannot be executed",flush=True)
        auth=request()
        peer.during_check=threading.Event()
        peer.continue_check=threading.Event()
        try:
            client.api("decide",**auth,decision="allow")
            assert peer.during_check.wait(timeout=12)
            assert client.api("decide",**auth,decision="stop")["stage"]=="stopping"
        finally:
            peer.continue_check.set()
            peer.during_check=None
        cancelled=done()
        assert cancelled["stage"] in ("stopped","failed") and len(peer.calls)==1,cancelled
        print("PASS stop while the endpoint is still checking its tools prevents the actual call",flush=True)
        peer.disconnect=True
        client.api("decide",**request(),decision="allow")
        result=done()
        assert result["stage"]=="uncertain",result
        worker.stop()
        worker.start()
        time.sleep(.8)
        assert len(peer.calls)==2 and latest()["stage"]=="uncertain",peer.methods
        print("PASS missing response after tools/call is never replayed, even on restart",flush=True)
        manage("remove_program",key=tool["key"])
        script=base/"private-action.py"
        record=base/"counter.txt"
        script.write_text("""import json,sys,pathlib
for line in sys.stdin:
    q=json.loads(line)
    if 'id' not in q:continue
    data={'jsonrpc':'2.0','id':q['id']}
    if q['method']=='initialize':
        data['result']={'protocolVersion':'2025-11-25','serverInfo':{'name':'stdio','version':'1'},'capabilities':{'tools':{}}}
    elif q['method']=='tools/list':
        data['result']={'tools':[{'name':'take_reading','inputSchema':{'type':'object','required':['unit'],'properties':{'unit':{'type':'string'}}}}]}
    elif q['method']=='tools/call':
        with pathlib.Path("""+repr(str(record))+""").open('a') as f:f.write(q['params']['arguments']['unit']+'\\n')
        data['result']={'content':[{'type':'text','text':'OK-997'},{'type':'image','mimeType':'image/png','data':'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='}]}
    else:
        data['error']={'code':-32601,'message':'not implemented'}
    print(json.dumps(data),flush=True)
""",encoding="utf-8")
        tool=register(str(script),"本机采集")
        manage("executor",enabled=True)
        wait(lambda:any(tool in t.get("tools",[]) for t in client.api("targets")))
        assert not record.exists()
        client.api("decide",**request("m"),decision="allow")
        local=done()
        assert local["stage"]=="completed" and "OK-997" in local["output"],local
        assert local["files"][0]["title"]=="result-1.png" and record.read_text().splitlines()==["m"]
        print("PASS trusted stdio program, one immutable invocation, text and image returned to the tablet",flush=True)


if __name__=="__main__":
    helper["suite"](exercise)
