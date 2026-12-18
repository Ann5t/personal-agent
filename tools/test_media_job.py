import socket
import sqlite3
import unittest
from unittest.mock import patch
from types import SimpleNamespace

from media_job import Recording, transcript, endpoint, public_address, chunks, review


class MediaTests(unittest.TestCase):
    def test_in_progress_review_stops_when_history_changes(self):
        from media_job import review_is_current
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""
            CREATE TABLE assets(id,project,room);
            CREATE TABLE follows(project,allowed,revision);
            CREATE TABLE source_tasks(asset,state);
            INSERT INTO assets VALUES(1,5,NULL);
            INSERT INTO follows VALUES(5,1,2);
            INSERT INTO source_tasks VALUES(1,'review');
        """)
        self.assertTrue(review_is_current(db, 5, 1, 2))
        db.execute("UPDATE follows SET revision=3")
        self.assertFalse(review_is_current(db, 5, 1, 2))
        self.assertTrue(review_is_current(db, 5, 1, 3))
        db.execute("UPDATE follows SET allowed=0")
        self.assertFalse(review_is_current(db, 5, 1, 3))

    def test_public_text_without_speech_packages(self):
        from media_job import webpage
        source = ('<title>站点</title><nav>首页</nav><main><article>物<b>理</b>光学'
                  '<p>一&amp;二</p><script>不读取</script><div hidden>不读取</div>'
                  '</article><article>下文<br>继续</article></main>')
        self.assertEqual(webpage(source.encode()), "物理光学\n一&二\n下文\n继续")
        self.assertEqual(webpage(('<meta charset=gbk>' + source).encode("gbk")).splitlines()[0], "物理光学")

    def test_long_timestamps(self):
        words = [{"time":[5455000,5457000],"text":"四能级。"},
                 {"time":[9538000,9540000],"text":"下课"}]
        self.assertEqual(list(transcript([{"words":words}])),["[90:55] 四能级。","[158:58] 下课"])

    def test_schedule_filter(self):
        notes = [{"quote":"复习","note":"复习","kind":"exam"},
                 {"quote":"交报告","note":"交报告","kind":"homework"},
                 {"quote":"旧考试","note":"旧考试","kind":"exam","due":"2020-01-01"}]
        chosen = [{"line":i,"note":"交报告"} for i in (2,2,3,99)]
        with patch("media_job.ask", side_effect=[notes,chosen]):
            rows = review("复习\n交报告\n旧考试")
        self.assertEqual([r["line"] for r in rows if r.get("attention")],[2])
        self.assertEqual(rows[0]["kind"],"homework")

    def test_seek_across_chunks(self):
        import sqlite3
        db = sqlite3.connect(":memory:")
        db.executescript("""CREATE TABLE source_tasks(asset,source);
            INSERT INTO source_tasks VALUES(1,'audio');
            CREATE TABLE parts(asset,idx,data);
            INSERT INTO parts VALUES(1,1,x'6162'),(1,2,x'636465'),(2,1,x'00');""")
        src = Recording(db, 1)
        src.seek(-3, 2)
        self.assertEqual(src.read(3), b"cde")
        src.seek(1)
        self.assertEqual(src.read(1), b"b")
        self.assertEqual(src.read(1), b"c")
        db.close()

    def test_public_only(self):
        for value in ["http://example.org", "file:///book", "https://user@host", "https://host:81/"]:
            with self.assertRaises(ValueError):
                endpoint(value)
        for ip in ["127.0.0.1", "::1", "169.254.169.254", "10.0.0.7", "224.0.0.1"]:
            with patch("socket.getaddrinfo", return_value=[(socket.AF_INET,1,6,"",(ip,443))]):
                with self.assertRaises(ValueError):
                    public_address("sample.test")

    def test_tail_and_overlap(self):
        text = "课" * 27000 + "考试"
        blocks = list(chunks(text))
        self.assertTrue(blocks[-1][1].endswith("考试"))
        for i, body in blocks:
            self.assertEqual(text[i:i+len(body)], body)

    def test_unverified_quote_is_not_shown(self):
        import json
        notes = '[{"quote":"下周三","note":"确认时间"},{"quote":"星期一","note":"捏造"}]'
        fake = SimpleNamespace(stdout="\n".join(json.dumps(event) for event in [
            dict(type="item.completed", item=dict(type="agent_message", text=notes)),
            dict(type="turn.completed", usage=dict(input_tokens=128, output_tokens=29))]))
        with patch("subprocess.run", return_value=fake):
            self.assertEqual(review("开头\n下周三考试"), [{"line":2,"text":"确认时间"}])
