"""Exercise schedules through two paired app processes without any model or search."""
import argparse
import contextlib
import tempfile
import time
import uuid
from pathlib import Path

from test_device import Device, wait


def exercise(root, exe):
    with contextlib.ExitStack() as stack:
        host, phone = [Device(root / n, exe) for n in ("host", "phone")]
        for device in (host, phone):
            stack.callback(device.stop)
            device.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "手机")
        request = str(uuid.uuid4())
        timing = dict(title="每晚复查", due=int(1000 * time.time()) + 60000,
                      repeat="daily", offset_minutes=480)
        add = dict(action="add", request=request, timing=timing)
        item = phone.api("reminder", change=add)
        assert host.api("reminder", change=add) == item
        assert host.api("reminders") == [item]
        phone.stop()
        new_time = dict(timing, due=int(1000 * time.time()) + 2300, title="复查测量")
        edit = dict(action="edit", id=item["id"], revision=1, timing=new_time)
        updated = host.api("reminder", change=edit)
        assert updated["revision"] == 2
        host.stop()
        time.sleep(2.6)
        host.start()
        phone.start()
        wait(lambda: phone.api("overview").get("linked"))
        wait(lambda: phone.api("inbox_signal").get("latest"), timeout=25)
        listing = host.api("inbox")
        assert len(listing["notices"]) == 1, listing
        notice, = listing["notices"]
        assert listing["calls"] == listing["model_calls"] == 0
        assert notice["title"] == "复查测量"
        assert notice["sources"][0]["message"] == item["anchor"]
        assert notice["via"] == "定时提醒" and not notice["url"]
        assert phone.api("inbox_signal") == {"latest": notice["id"]}
        try:
            phone.api("reminder", change=edit)
            raise AssertionError("outdated editor overwrote a rescheduled reminder")
        except RuntimeError as e:
            assert "已被修改" in str(e), e
        current, = phone.api("reminders")
        assert current["timing"]["due"] == new_time["due"] + 86400000
        paused = phone.api("reminder", change=dict(
            action="pause", revision=current["revision"], id=request))
        assert paused["paused"]
        assert host.api("reminders") == [paused]
        assert len(phone.api("inbox")["notices"]) == 1
        phone.api("notice", id=notice["id"], action="read")
        assert host.api("inbox_signal") == {"latest": None}
        phone.api("reminder", change=dict(
            action="remove", revision=paused["revision"], id=request))
        assert host.api("reminders") == []
        assert len(host.api("inbox")["notices"]) == 1
        print("PASS paired reminders, missed delivery on restart, revision, pause, remove; no external service")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    with tempfile.TemporaryDirectory() as home:
        exercise(Path(home), parser.parse_args().exe)
