import unittest
from unittest.mock import Mock
from discovery_job import run

NEXT = "2099-01-01T00:00:00+00:00"


def reader(ids, query):
    return [dict(id=1, text="private feedback")] if ids else [dict(id=1, preview="private")]


class WorkerTest(unittest.TestCase):
    def test_private_review_and_abstention(self):
        for send in [True, False]:
            history = ["earlier message"]
            item = dict(title="example", text="new", urls=["https://example.org/post"])
            ref = dict(id=1, quote="private feedback")
            call = Mock(side_effect=[
                (dict(ids=[1]), [], {}),
                (dict(search=True, next=NEXT, queries=["public"], evidence=[ref]), [], {}),
                (dict(items=[item], next=NEXT), [dict(type="search")], {}),
                (dict(ids=[1]), [], {}),
                (dict(evidence=[ref]), [], {}),
                (dict(votes=[dict(id=0, send=send, reason="reason")]), [], {})])
            out = run(reader, history, call)
            self.assertEqual(out["items"], [item] if send else [])
            online = [c.args[1] for c in call.call_args_list if c.args[2]]
            self.assertEqual(len(online), 1)
            self.assertEqual(set(online[0]), {"now", "public_queries"})
            self.assertEqual(call.call_args.args[1]["evidence"], [ref])
            self.assertEqual(call.call_args.args[1]["delivered"], history)

    def test_prior_domains_are_optional_and_only_after_independent_search(self):
        ref=dict(id=1,quote="private feedback")
        call=Mock(side_effect=[
            (dict(ids=[1]),[],{}),
            (dict(search=True,queries=["公开词"],evidence=[ref],next=NEXT),[],{}),
            (dict(items=[],recall_sources=True,next=NEXT),[dict(type="search")],{}),
            (dict(items=[],next=NEXT),[dict(type="search")],{})])
        out=run(reader,["旧回复\nhttps://example.org/thing?id=private\nhttps://user:password@nowhere.org/"],call)
        self.assertEqual(out["items"],[])
        first,second=[x.args[1] for x in call.call_args_list if x.args[2]]
        self.assertNotIn("public_domains",first)
        self.assertEqual(second["public_domains"],["example.org"])
        self.assertNotIn("private",str(second))

    def test_empty_and_no_search(self):
        call = Mock(return_value=(dict(search=False, next=NEXT), [], {}))
        self.assertIsNone(run(lambda *_: [], [], call)["next"])
        call.assert_not_called()
        self.assertFalse(run(reader, [], call)["items"])
        self.assertFalse(call.call_args.args[2])
