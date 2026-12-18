import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from chat_link import Cache


class CacheTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.profile = Path(directory.name)
        self.cache = Cache(self.profile)
        self.addCleanup(self.cache.db.close)

    def test_ack_after_disconnect_preserves_new_draft(self):
        request = dict(op="queue", text="first")
        self.cache.outgoing(request)
        self.cache.outgoing(dict(op="draft", text="second"))
        reconnect = Cache(self.profile)
        self.addCleanup(reconnect.db.close)
        self.assertEqual(reconnect.attach()["pending"], request["key"])
        self.assertNotIn("text", reconnect.attach())
        ack = dict(event="accepted", key=request["key"])
        reconnect.incoming(ack)
        self.assertTrue(ack["preserve"])
        self.assertIsNone(reconnect.attach()["pending"])
        self.assertEqual(reconnect.get("draft0/0"), "second")

    def test_draft_and_history_scope(self):
        self.cache.incoming(dict(event="history", project=1, active=2, turns=["answer"]))
        self.cache.outgoing(dict(op="draft", text="local"))
        for project, room in [(1, 0), (0, 2), (1, 2)]:
            pipe = io.BytesIO()
            self.cache.offline(pipe, project, room)
            history = json.loads(pipe.getvalue().splitlines()[0])
            same = (project, room) == (1, 2)
            self.assertEqual(history["draft"], "local" if same else "")
            self.assertEqual(history["turns"], ["answer"] if same else [])

    def test_mobile_reattach_restores_location_before_offline_snapshot(self):
        phone = Cache(self.profile, resume=True)
        phone.incoming(dict(event="history", project=3, active=7, turns=["first"]))
        phone.outgoing(dict(op="draft", text="unsent"))
        phone.db.close()
        again = Cache(self.profile, resume=True)
        self.addCleanup(again.db.close)
        pipe = io.BytesIO()
        again.offline(pipe, again.project, again.room)
        self.assertEqual(again.attach()["id"], 7)
        self.assertEqual(again.attach()["project"], 3)
        self.assertEqual(json.loads(pipe.getvalue().splitlines()[0])["draft"], "unsent")
        desktop = Cache(self.profile)
        self.addCleanup(desktop.db.close)
        self.assertEqual(desktop.attach()["id"], 0)


    def test_reading_cache_keeps_anchor_and_ratio_together(self):
        self.cache.incoming(dict(event="history", project=0, active=4, turns=[], anchor="old"))
        self.cache.outgoing(dict(op="bookmark", id=4, offset=470, anchor="8/3", ratio=0.4))
        self.cache.outgoing(dict(op="bookmark", id=3, offset=1))
        pipe = io.BytesIO()
        self.cache.offline(pipe, 0, 4)
        row = json.loads(pipe.getvalue().splitlines()[0])
        self.assertEqual((row["bookmark"], row["anchor"], row["ratio"]), (470, "8/3", 0.4))
