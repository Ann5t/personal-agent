import io
import unittest
from unittest.mock import Mock, patch

import window_job as job
import window_web as web


class WindowRules(unittest.TestCase):
    def test_public_https_scope_is_set_only_by_owner(self):
        name, url = web.address("https://Example.org:443/图书#section")
        self.assertEqual((name, url), ("example.org", "https://example.org/%E5%9B%BE%E4%B9%A6"))
        for bad in ("http://example.org", "https://name:pass@example.org",
                    "https://example.org:8000", "file:///tmp/hello", "https://other.example.org",
                    "https://example.org\\", "https://example.org/\n"):
            with self.subTest(bad=bad), self.assertRaises(web.Rejected):
                web.address(bad, name)

    def test_unsupported_or_mixed_network_answers_fail_closed(self):
        with patch.object(web.socket, "getaddrinfo") as resolver:
            for ips in ([], ["127.0.0.1"], ["198.18.1.17"], ["203.0.113.4"],
                        ["8.8.8.8", "192.168.1.1"], ["224.1.1.1"], ["169.254.2.3"]):
                resolver.return_value = [(0, 0, 0, "", (ip, 443)) for ip in ips]
                with self.subTest(ips=ips), self.assertRaises(web.Rejected):
                    web.resolve("site.example")
            resolver.return_value = [(0, 0, 0, "", ("8.8.8.8", 443))]
            self.assertEqual(web.resolve("site.example"), "8.8.8.8")

    def test_get_uses_the_checked_ip_and_tls_name_with_no_redirect_to_other_hosts(self):
        headers = b"HTTP/1.1 302 Found\r\nLocation: https://other.example/page\r\nContent-Length: 0\r\n\r\n"
        with (patch.object(web, "resolve", return_value="8.8.8.8") as resolve,
              patch.object(web.socket, "socket") as sock, patch.object(web.ssl, "create_default_context") as ctx):
            tls = ctx.return_value.wrap_socket
            tls.return_value.makefile.return_value = io.BytesIO(headers)
            with self.assertRaises(web.Rejected):
                web.get("https://site.example/read", "site.example", web.time.monotonic() + 10)
            sock.return_value.connect.assert_called_once_with(("8.8.8.8", 443))
            tls.assert_called_once_with(sock.return_value, server_hostname="site.example")
            resolve.assert_called_once_with("site.example")
            data = tls.return_value.sendall.call_args.args[0]
            self.assertIn(b"GET /read HTTP", data)
            self.assertNotIn(b"Cookie:", data)
            self.assertNotIn(b"Authorization:", data)

    def test_public_text_keeps_the_language_without_changing_binary_content(self):
        self.assertEqual(web.content_type("text/plain", "中文".encode()), "text/plain; charset=utf-8")
        self.assertEqual(web.content_type("text/html; charset=gbk", b""), "text/html; charset=gbk")
        self.assertEqual(web.content_type("image/png", b"123"), "image/png")
        self.assertEqual(web.content_type("text/html", b"\xff"), "text/html")

    def test_new_navigation_requires_an_explicit_tap(self):
        cls = web.website(job.cdp)
        site = cls.__new__(cls)
        site.session = "abc"
        site.host = "site.example"
        site.post = Mock()
        site.first_load = False
        site.clicked = False
        site.issues = 0
        params = dict(requestId=1, resourceType="Document",
                      request=dict(url="https://site.example/page", method="GET"))
        event = dict(sessionId="abc", method="Fetch.requestPaused", params=params)
        with patch.object(web, "get", return_value=("https://site.example/page", "text/html", b"<p>Hi</p>")) as fetch:
            site.event(event)
            fetch.assert_not_called()
            site.clicked = True
            params["request"]["method"] = "POST"
            site.event(event)
            fetch.assert_not_called()
            params["request"]["method"] = "GET"
            site.event(event)
            site.event(event)
            fetch.assert_called_once()
            self.assertEqual(site.post.call_args_list[-2].args[0], "Fetch.fulfillRequest")
            headers = site.post.call_args_list[-2].kwargs["responseHeaders"]
            csp = next(h["value"] for h in headers if h["name"] == "Content-Security-Policy")
            self.assertIn("form-action 'none'", csp)
            self.assertNotIn("allow-scripts", csp)

    def test_external_credentials_and_file_actions_never_reach_network(self):
        with patch.object(web, "resolve") as dns:
            for url in ("https://docs.example/?access_token=sample", "https://docs.example/#id_token=sample",
                        "https://docs.example/?pass%77ord=sample", "https://docs.example/?X-Amz-Signature=sample"):
                with self.subTest(url=url), self.assertRaises(web.Rejected):
                    web.get(url, "docs.example", 1e12)
            dns.assert_not_called()
        for action in ("login", "send", "upload", "file", "download", "buy"):
            with self.assertRaises(ValueError):
                job.validate({"action": action, "path": "private"}, "web")

    def test_only_supported_input_is_forwarded(self):
        job.validate(dict(action="text", value="圆周率"), "pad")
        job.validate(dict(action="text", value="2+3="), "calc")
        job.validate(dict(action="tap", x=1, y=2), "web")
        for op, kind in ((dict(action="text", value="a"), "web"), (dict(action="paste"), "pad"),
                         (dict(action="text", value="no"), "calc"), (dict(action="key", key="Alt"), "html"),
                         (dict(action="tap", x=True, y=2), "web"), (dict(action="extract"), "web"),
                         (dict(action="start", kind="file"), "file")):
            with self.subTest(op=op), self.assertRaises(ValueError):
                job.validate(op, kind)


if __name__ == "__main__":
    unittest.main()
