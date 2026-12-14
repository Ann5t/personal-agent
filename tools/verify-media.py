"""Exercise local video seek, embedded subtitles and optional offline speech recognition.
Requires a trusted local ffmpeg with fd support. Supplying the whisper.cpp environment
variables and PA_AUDIO_TEST (synthetic local speech file saying "735") enables speech.
"""
import contextlib
import os
import runpy
import shutil
import subprocess
from pathlib import Path
from test_device import Device

helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask, upload, replay = helper["ask"], helper["upload"], helper["replay"]


def read(name, mode, second=0, duration=8):
    return "read_media", dict(file=name, mode=mode, second=second, duration=duration)


def exercise(root, exe, server):
    with contextlib.ExitStack() as stack:
        host, peer = [Device(root / n, exe) for n in ("owner","mobile")]
        for item in host, peer:
            stack.callback(item.stop)
            item.start()
        host.manage("host",name="主设备",ip="127.0.0.1")
        peer.pair(host,"移动")
        cfg = host.api("configure",input={"service":{"name":"示例","api":"responses",
            "endpoint":f"http://127.0.0.1:{server.server_port}","models":[{"id":"reader","name":"v","images":True}]},"key":"local"})
        choice = dict(host.api("overview")["defaults"],service=cfg["id"],model="reader",web="off")
        space = peer.api("create",kind="project",title="采集记录")["id"]
        tool = os.getenv("PERSONAL_AGENT_FFMPEG") or shutil.which("ffmpeg")
        assert tool
        (root/"script.srt").write_text("1\n00:00:02,025 --> 00:00:03,400\nFixture 789\n",encoding="utf-8")
        subprocess.run([tool,"-loglevel","error","-f","lavfi","-i","testsrc2=size=240x150:rate=15:duration=4",
                        "-i","script.srt","-c:v","libvpx","-threads","2","-c:s","srt","test.mkv"],
                       cwd=root,check=True,timeout=30)
        v = peer.api("upload",space=space,files=[upload("样本.mkv",(root/"test.mkv").read_bytes())])[0]
        assert v["mime"].startswith("video"), v
        fixture = v["name"]
        answer = ask(peer,space,choice,"检查这些视频",server,[read(fixture,"info"),
                     read(fixture,"frame",0),read(fixture,"frame",2),read(fixture,"subtitles",0)])
        assert answer["phase"] == "complete" and len(server.calls)==5, answer
        for action in answer["details"]["activity"]:
            assert action["success"], action
        payload = replay(server.calls[-1])
        assert payload.count("data:image/jpeg;base64,")==2 and "Fixture 789" in payload and "240x150" in payload
        assert any(v.get("second")==2 for v in answer["details"]["citations"])
        assert str(root) not in payload
        print("PASS: local decode through stdin, duration, precise seeks, video frames, text captions and time references")
        fail = ask(peer,space,choice,"最后一帧还有吗",server,[read(fixture,"frame",96)])
        assert not fail["details"]["activity"][0]["success"]
        assert "data:image/jpeg" not in replay(server.calls[-1])
        print("PASS: no synthetic substitute for a missing video frame")
        if sample:=os.getenv("PA_AUDIO_TEST"):
            wav = peer.api("upload",space=space,files=[upload("测试语音.wav",Path(sample).read_bytes())])[0]
            ref=dict(id=wav["id"],version=1)
            assert peer.api("inspect",**ref,input={"mode":"media_status"})["speech"]
            transcript = peer.api("inspect",**ref,input={"mode":"transcribe","second":0})
            assert "735" in transcript.replace(" ", ""), transcript
            answer = ask(peer,space,choice,"读出录音的数字",server,[read("测试语音.wav","transcribe",0,15)])
            assert answer["details"]["activity"][0]["success"],answer
            assert "735" in replay(server.calls[-1]).replace(" ","")
            assert "data:audio/" not in replay(server.calls[-1]) and "data:video/" not in replay(server.calls[-1])
            print("PASS: original audio stays local, offline speech-to-text reaches peer and model, number recognized")


if __name__ == "__main__":
    helper["suite"](exercise)
