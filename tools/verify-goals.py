"""Race real paired clients against a controlled model with delayed responses.

The model stops inside one sub-request until another HTTP request has reached it.
Passage proves actual parallel dispatch, independent of scheduling speed.
"""
import argparse
import contextlib
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import runpy
import tempfile
import threading
import time
import uuid

from test_device import Device, wait

base = runpy.run_path(str(Path(__file__).with_name("test-provider.py")))
marker = "这项工作的记录（含补充要求、待核对材料和回执）\n"


class Team(base["Fixture"]):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/other/chat/completions":
            assert body["model"] == "reader"
            assert self.headers.get("Authorization") == "Bearer worker-test"
            self.server.received.append(body)
        elif self.path != "/chat/completions" or body["model"] not in ("qa", "reader"):
            return self.data({}, 400)
        messages = body["messages"]
        last = messages[-1]["content"]
        ordinary = marker not in last
        text, state = last.rsplit(marker, 1) if not ordinary else (last, "{}")
        state = json.loads(state)
        assigned = state.get("本次分工")
        changed = state.get("补充要求")
        reports = state.get("已收到的分析结果")
        with self.server.lock:
            self.server.models.append(body["model"])
            self.server.calls.append((text.strip(), assigned, body.get("tools"), messages))
        if ordinary:
            answer = "单独回答"
        elif changed:
            answer = "新要求生效 " + changed[-1]["内容"]
        elif assigned:
            if "并行" in text or "中断" in text:
                try:
                    self.server.gate.wait(10)
                except threading.BrokenBarrierError:
                    return self.data({}, 503)
            if assigned == "检查费用" and "并行" in text:
                self.server.release.wait(15)
            if assigned == "检查费用" and "中断" in text:
                self.server.finish.wait(20)
            answer = "星期五" if assigned == "检查日期" else "已结算"
        elif reports:
            answer = "汇总 " + " ".join(part["返回"] for part in reports)
        elif "不用核对" in text:
            answer = "直接完成"
        elif "需要信息" in text:
            answer = json.dumps({"action": "ask", "question": "请补充地点"})
        elif "指定用途" in text:
            answer = json.dumps({"action":"divide","jobs":[{"kind":"code","title":"检查日期"},{"kind":"research","title":"检查费用"}]})
        else:
            answer = json.dumps({"action": "divide", "jobs": ["检查日期", "检查费用"]})
        try:
            self.data({"choices": [{"message": {"role": "assistant", "content": answer},
                                    "finish_reason": "stop"}]})
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass


def exercise(root, exe, server):
    desktop, mobile = [Device(root / n, exe) for n in ("owner", "mobile")]
    with contextlib.ExitStack() as stack:
        for device in (desktop, mobile):
            stack.callback(device.stop)
            device.start()
        desktop.manage("host", name="主设备", ip="127.0.0.1")
        mobile.pair(desktop, "手机")
        endpoint = f"http://127.0.0.1:{server.server_port}"
        desktop.api("configure", input={"service": {"name": "测试模型", "api": "chat",
                    "endpoint": endpoint, "models": [{"id": "qa"}, {"id": "reader"}]}, "key": "loopback-only"})
        choice = mobile.api("overview")["defaults"]
        space = mobile.api("create", kind="project", title="课程")["id"]

        def submit(text, calls=6, worker=None, solo=False):
            args = {"request": str(uuid.uuid4()), "text": text, "space": space, "choice": choice}
            if solo:
                args["solo"]=True
            if worker:
                args["worker"] = worker
            if calls:
                args.update(goal={"minutes": 5, "calls": calls})
            sent = mobile.api("send", input=args)
            assert sent == desktop.api("send", input=args)
            return sent["answer"]

        def work(id_):
            return mobile.api("goal", message=id_)

        def answer(id_):
            return next(m for m in desktop.api("thread", id=space)["messages"] if m["id"] == id_)

        def partially_done(id_):
            return any(s["result"] == "星期五" for s in work(id_)["steps"])

        a = submit("并行核对两份说明")
        wait(lambda: partially_done(a))
        assert len(server.calls) == 3
        def allowed(index):
            return {entry['function']['name'] for entry in server.calls[index][2] or []}
        readonly = {'recall', 'list_files', 'read_file', 'find_in_files', 'read_archive', 'read_media'}
        assert 'write_file' in allowed(0)
        assert allowed(1) <= readonly and allowed(2) <= readonly
        b = submit("再问另一件事", 0)
        wait(lambda: answer(b)["phase"] == "complete")
        assert answer(b)["body"] == "单独回答" and len(server.calls) == 4
        assert work(a)["progress"]["used"] == 3
        print("PASS: one send despite replay, workers meet at HTTP barrier, independent question proceeds")

        def revise(client, value):
            try:
                client.api("adjust_goal", message=a, revision=1, change={"action": "guide", "text": value})
                return True
            except RuntimeError as e:
                assert "422" in str(e), str(e)
                return False

        with ThreadPoolExecutor(max_workers=2) as pool:
            winners = list(pool.map(revise, [desktop, mobile], ["只看周末", "只看周五"]))
        assert sum(winners) == 1
        server.release.set()
        wait(lambda: work(a)["progress"]["state"] == "done")
        winner = ["只看周末", "只看周五"][winners.index(True)]
        assert answer(a)["body"] == "新要求生效 " + winner and len(server.calls) == 5
        assert len(work(a)["guidance"]) == 1
        print("PASS: concurrent amendments accept one, superseded receipt cannot overwrite, limit retained")

        selected = {"service": choice["service"], "model": "reader"}
        c = submit("中断核对", worker=selected)
        wait(lambda: partially_done(c))
        desktop.stop()
        server.finish.set()
        desktop.start()
        wait(lambda: work(c)["progress"]["state"] == "paused")
        assert len(server.calls) == 8 and work(c)["progress"]["used"] == 3
        assert partially_done(c)
        rev = work(c)["progress"]["revision"]
        mobile.api("adjust_goal", message=c, revision=rev, change={"action": "resume", "extra": 0})
        wait(lambda: answer(c)["phase"] == "complete")
        assert answer(c)["body"] == "汇总 星期五" and len(server.calls) == 9
        assert work(c)["progress"]["worker"] == selected
        assert server.models[5:] == ["qa", "reader", "reader", "qa"]
        print("PASS: restart does not replay calls, explicit resume preserves only received results")

        d = submit("核对额度", 3)
        wait(lambda: work(d)["progress"]["state"] == "paused")
        assert len(server.calls) == 10 and work(d)["progress"]["used"] == 1
        e = submit("需要信息")
        wait(lambda: work(e)["progress"]["state"] == "paused")
        assert work(e)["progress"]["label"] == "请补充地点"
        mobile.api("adjust_goal", message=e, revision=work(e)["progress"]["revision"],
                   change={"action": "guide", "text": "上海"})
        time.sleep(.25)
        assert len(server.calls) == 11
        mobile.api("adjust_goal", message=e, revision=work(e)["progress"]["revision"],
                   change={"action": "resume", "extra": 0})
        wait(lambda: answer(e)["phase"] == "complete")
        assert answer(e)["body"] == "新要求生效 上海"
        assert all("loopback-only" not in str(messages) for _, _, _, messages in server.calls)
        print("PASS: group exceeding budget sends no child request, paused edits never issue a call")
        previous = len(server.calls)
        delegated = submit("核对模型分工", worker=selected)
        wait(lambda: answer(delegated)["phase"] == "complete")
        assert server.models[previous:] == ["qa", "reader", "reader", "qa"]
        assert all(allowed(i) <= readonly for i in [previous+1, previous+2])
        count = len(server.calls)
        for invalid in ({"service": "unrelated", "model": "reader"}, dict(selected, model="gone")):
            try:
                submit("不能发送", worker=invalid)
                raise AssertionError("invalid contributor accepted")
            except RuntimeError as error:
                assert "422" in str(error)
        assert len(server.calls) == count
        print("PASS: one service, two models, coordinator resumes, invalid assignments rejected")
        direct = submit("不用核对", worker=selected)
        wait(lambda: answer(direct)["phase"] == "complete")
        assert answer(direct)["body"] == "直接完成"
        assert server.models[count:] == ["qa"] and work(direct)["progress"]["used"] == 1
        try:
            submit("普通提问", calls=0, worker=selected, solo=True)
            raise AssertionError("contributor accepted despite explicit solo request")
        except RuntimeError as error:
            assert "422" in str(error)
        assert len(server.calls) == count + 1
        print("PASS: direct answers cost one call and solo requests reject incompatible worker selection")
        for two in (False,True):
            count=len(server.calls)
            routed=mobile.api("send",input=dict(space=space,text="指定用途",request=str(uuid.uuid4()),
                choice=dict(choice,team={"code":"reader"}), goal={"minutes":5,"calls":6},
                **({"worker":selected} if two else {})))["answer"]
            wait(lambda:answer(routed)["phase"]=="complete")
            models={task:server.models[count+i] for i,(_,task,*_) in enumerate(server.calls[count:]) if task}
            assert models=={"检查日期":"reader","检查费用":"reader" if two else "qa"},models
            steps=[s for s in work(routed)["steps"] if s["role"]=="contributor"]
            if not two:
                assert steps[0].get("model")=="reader"
        print("PASS durable specialty preferences, one-message overrides, per-step receipts")

        server.received = []
        other = mobile.api("configure",input={"service":{"name":"分工服务","api":"chat",
              "endpoint":endpoint+"/other","models":[{"id":"reader"}]},"key":"worker-test"})
        helper={"service":other["id"],"model":"reader"}
        grant={"service":other,"model":"reader","message_only":True}
        def cross(text, permission):
            value=dict(space=space,choice=choice,worker=helper,goal={"minutes":5,"calls":6},
                text=text,message_only=True,request=str(uuid.uuid4()))
            if permission:
                value["worker_access"]=permission
            return mobile.api("send",input=value)["answer"]

        count=len(server.calls)
        for invalid in (None,dict(grant,model="qa"),dict(grant,message_only=False),
                        dict(grant,service=dict(other,endpoint=endpoint))):
            try:
                cross("不能发送",invalid)
                raise AssertionError("undisclosed transfer accepted")
            except RuntimeError as error:
                assert "422" in str(error),error
        assert len(server.calls)==count
        identifier=cross("需要分工",grant)
        wait(lambda: answer(identifier)["phase"]=="complete")
        assert len(server.received)==2
        assert all("单独回答" not in str(req) and "loopback-only" not in str(req) and "worker-test" not in str(req)
                   for req in server.received)
        assert not any(req.get("tools") for req in server.received)
        assert work(identifier)["progress"]["used"]==4
        print("PASS: per-goal worker consent is bound to service, model and scope, separate credentials used")
        paused=cross("需要信息",grant)
        wait(lambda: work(paused)["progress"]["state"]=="paused")
        desktop.api("configure",input={"service":other,"key":"changed-test"})
        assert work(paused)["progress"]["state"]=="stopped"
        assert len(server.received)==2
        print("PASS: replacement account cannot resume a paused worker grant")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    provider = base["ThreadingHTTPServer"](("127.0.0.1", 0), Team)
    provider.calls, provider.models, provider.lock = [], [], threading.Lock()
    provider.gate, provider.release, provider.finish = threading.Barrier(2), threading.Event(), threading.Event()
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pa-goals-") as temp:
            exercise(Path(temp), parser.parse_args().executable, provider)
    finally:
        provider.release.set()
        provider.finish.set()
        provider.shutdown()
        provider.server_close()
