import unittest
from unittest.mock import Mock

from discovery_compare import compare
from memory_discovery import research
from explore import public_host


class DiscoveryComparison(unittest.TestCase):
    def test_no_promotion_from_output_alone(self):
        urls = ["https://sample.org/news?token=x", "https://invented.org/page"]
        sources = {}
        answer = dict(messages=[dict(text="new", urls=urls)], reusable=urls)
        call = Mock(return_value=(answer, [dict(type="search", queries=["news site:sample.org"])], {}))
        research(["event"], call, sources=sources)
        self.assertEqual(list(sources), ["sample.org"])
        self.assertEqual(sources["sample.org"]["trace"], "search_and_citation_only")
        call.side_effect = [(dict(messages=[], recall_sources=True), [dict(type="search")], {}),
                            (dict(messages=[]), [], {})]
        research(["other"], call, sources=sources)
        self.assertEqual(call.call_args.args[1]["source_hints"], ["sample.org"])
        self.assertEqual(call.call_args.args[1]["public_queries"], ["other"])

    def test_silent_open(self):
        url = "https://news.example.org/post"
        sources = {}
        call = Mock(return_value=(dict(messages=[], reusable=[url]),
                                  [dict(type="open_page", url=url)], {}))
        research(["topic"], call, sources=sources)
        self.assertEqual(sources["news.example.org"]["trace"], "open_action")
        for host in ["127.0.0.1", "localhost", "private.local", "u@sample.org", "sample.org:443"]:
            self.assertIsNone(public_host("https://" + host))

    def test_order_bias(self):
        for choices, expected in [("AA", "unstable"), ("AB", "A"), (["neither"]*2, "neither")]:
            call = Mock(side_effect=[(dict(choice=c, reason="test"), [], {}) for c in choices])
            self.assertEqual(compare({}, [], [], call)[0], expected)
            self.assertFalse(call.call_args.args[-1])

    def test_recall_requires_search_and_request(self):
        from explore import investigate
        for requested, actions in [(True, []), (False, [{"type": "search"}])]:
            recall = Mock()
            call = Mock(return_value=(dict(messages=[], recall_sources=requested), actions, {}))
            investigate(dict(now="now"), call, {"sample.org": {}}, recall=recall)
            recall.assert_not_called()
            self.assertEqual(call.call_count, 1)

    def test_prior_candidate_is_not_a_delivery(self):
        from explore import investigate
        item = dict(text="candidate", urls=["https://new.org/page"])
        call = Mock(side_effect=[
            (dict(messages=[item], recall_sources=True), [{"type":"search"}], {}),
            (dict(messages=[]), [{"type":"search"}], {}),
        ])
        result, _, _ = investigate(dict(now="now"), call, {"sample.org": {}, "removed.org": {}},
                                   recall=lambda hosts: ["sample.org", "injected.org"])
        self.assertEqual(call.call_args.args[1]["source_hints"], ["sample.org"])
        self.assertEqual(call.call_args.args[1]["unsent_research"]["messages"], [item])
        self.assertEqual(result["independent_candidates"], [item])
        self.assertFalse(result["messages"])
