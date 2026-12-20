import json
import sqlite3
import unittest

from project_review import decide, extract_facts, project_review


class ProjectReviewTests(unittest.TestCase):
    def test_resume_reuses_only_checked_facts_for_unchanged_batches(self):
        from project_review import extract_facts
        text = "甲" * 24000 + "\n最后一页"
        pages, calls = {}, []

        def ask(prompt, rows):
            calls.append(list(rows))
            line, value = next(iter(rows.items()))
            return [dict(line=int(line), text="线索", quote=value[:2], extra="丢弃"),
                    dict(line=1, text="摘要", quote="不在原文里")]

        first = extract_facts(text, ask, pages)
        self.assertEqual(2, len(first))
        self.assertNotIn("丢弃", str(pages))
        self.assertNotIn("不在原文里", str(pages))
        self.assertEqual(extract_facts(text, ask, pages), first)
        self.assertEqual(calls, [["1"], ["2"]])
        extract_facts(text.replace("最后", "补充"), ask, pages)
        self.assertEqual(calls, [["1"], ["2"], ["2"]])
        # A stale or malformed local entry cannot authorize a new quote.
        next(iter(pages.values()))[0]["quote"] = "没有这句话"
        self.assertEqual(len(extract_facts(text, ask, pages)), 1)

    def test_new_evidence_ids_survive_filtering_and_uncertainty_never_retires(self):
        facts = [dict(line=2, quote="北门"), dict(line=6, quote="西门")]
        guesses = [
            dict(source="4:0", text="未知来源", conflicts=["doc:8:0"], replaces=["2:0"]),
            dict(source="4:0", text="格式错", conflicts="2:0", replaces=["2:0"]),
            dict(source="4:0", text="自己", conflicts=["4:0"]),
            dict(source="4:0", text="地点待核", conflicts=["2:0","4:1","2:0"],
                 replaces=["2:0"], related=["chat:7","2:0"]),
            dict(source="4:1", text="另一个安排", related=["4:0"]),
        ]
        alerts = decide(4, facts, {"chat:7": ["地点"]}, {"2:0":"东门"}, lambda *_: guesses)
        self.assertEqual(len(alerts), 2)
        self.assertEqual(alerts[0]["replaces"], [])
        self.assertEqual(alerts[0]["conflicts"], ["2:0","doc:4:3"])
        self.assertEqual(alerts[0]["related"], ["chat:7","2:0","doc:4:3"])
        self.assertEqual(alerts[1]["related"], ["doc:4:2"])

    def test_unadopted_copy_cannot_retire_selected_notice(self):
        facts = [dict(line=1, quote="改到西门")]
        def suggestion(_, data):
            self.assertIn("versions", data)
            return [dict(source="4:0", text="地点变更", replaces=["2:0"])]
        for selected in (2,4):
            note = decide(4, facts, {}, {"2:0":"东门"}, suggestion, versions={"4":{"selected":selected}})[0]
            self.assertEqual(note["conflicts"], ["2:0"] if selected == 2 else [])
            self.assertEqual(note["replaces"], ["2:0"] if selected == 4 else [])

    def test_withdrawn_entries_keep_original_reference_numbers(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""
            CREATE TABLE projects(id,name);
            CREATE TABLE version_groups(project,name,selected);
            CREATE TABLE version_members(asset);
            CREATE TABLE assets(id,name,project,room);
            CREATE TABLE source_tasks(asset,notes,state);
            INSERT INTO projects VALUES(1,'观测');
            INSERT INTO assets VALUES(1,'新安排',1,NULL),(2,'通知',1,NULL),(3,'旧安排',1,NULL);
        """)
        for asset, entries in [
            (2, [{}, {"text": "东门"}, {}, {"attention": True, "text": "八点", "replaces": ["3:1"]}]),
            (3, [{}, {"attention": True, "text": "七点"}]),
        ]:
            db.execute("INSERT INTO source_tasks VALUES(?,?,'done')", (asset, json.dumps(entries)))

        def ask(_, data):
            if "history" not in data:
                return [{"line": 1, "quote": "九点", "text": "九点"}]
            self.assertEqual(set(data["history"]), {"doc:2:1"})
            self.assertEqual(data["prior"], {"2:3": "八点"})
            return [{"source": "1:0", "text": "改到九点", "related": ["doc:2:1"],
                     "replaces": ["2:0", "2:3"]}]

        notes = project_review(db, 1, 1, "改到九点", ask, lambda *_: [])
        self.assertEqual(notes[0]["replaces"], ["2:3"])
        self.assertEqual(notes[0]["related"], ["doc:2:1"])

    def test_quotes_and_tail(self):
        def ask(_, batch):
            return [{"line": k, "text": "new", "quote": "change"} for k in batch]
        rows = extract_facts("a" * 25000 + "\nchange\nother", ask)
        self.assertEqual([r["line"] for r in rows], [2])

    def test_bad_links_never_retire_unrelated_notes(self):
        result = decide(3, [{"quote": "new", "line": 7}], {}, {"1:0": "old"},
                        lambda *_: [{"source": "3:1", "text": "unknown"},
                                    {"source": "3:0", "text": "bad", "related": ["ghost"]},
                                    {"source": "3:0", "text": "new", "replaces": ["1:0", "ghost"]}])
        self.assertEqual(len(result), 1)
        self.assertEqual(result[0]["replaces"], ["1:0"])
        self.assertEqual(result[0]["line"], 7)

    def test_only_shared_sources_and_completed_user_messages(self):
        db = sqlite3.connect(":memory:")
        db.executescript("""
            CREATE TABLE projects(id,name);
            CREATE TABLE version_groups(project,name,selected);
            CREATE TABLE version_members(asset);
            CREATE TABLE rooms(id,project,folder);
            CREATE TABLE turns(seq,room,prompt,state);
            CREATE TABLE assets(id,name,project,room);
            CREATE TABLE source_tasks(asset,notes,state);
            INSERT INTO projects VALUES(1,'scope');
            INSERT INTO rooms VALUES(1,1,'inbox'),(2,2,'inbox'),(3,1,'trash');
            INSERT INTO turns VALUES(1,1,'goal','complete'),(2,2,'private','complete'),
                (3,3,'private','complete'),(4,1,'private','running');
            INSERT INTO assets VALUES(1,'new',1,NULL),(2,'doc',1,NULL),
                (3,'private',1,1),(4,'private',2,NULL);
        """)
        for i in (2,3,4):
            db.execute("INSERT INTO source_tasks VALUES(?,?,'done')",
                       (i, json.dumps([{"text": "source"}])))

        def reader(ids, query):
            return [{"id":1, "text":"goal"}] if ids else [{"id":1, "preview":"go"}]

        def ask(_, data):
            if "catalog" in data:
                return {"evidence":[{"id":1,"quote":"goal"}]} if "result" in data else {"ids":[1]}
            if "history" in data:
                self.assertEqual(set(data["history"]), {"chat:1", "doc:2:0"})
                self.assertNotIn("private", json.dumps(data))
                return []
            return [{"line": 1, "quote": "abc", "text": "abc"}]

        self.assertEqual(len(project_review(db, 1, 1, "abc", ask, reader)), 1)
        db.close()
