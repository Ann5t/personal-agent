"""Read-only HTTPS pages. Chromium itself has no route to the network.

The trusted host fetches only validated public URLs on the site chosen at
launch. Each request uses an already checked IP and the original TLS name.
Never use account cookies, environment proxies, browser headers or POST.
"""
import base64
import http.client
import ipaddress
import re
import socket
import ssl
import time
from urllib.parse import parse_qsl, quote, urljoin, urlsplit, urlunsplit


class Rejected(ValueError):
    pass


def address(url, owner=None):
    if (not isinstance(url, str) or not 0 < len(url) <= 4096 or "\\" in url
            or any(ord(c) <= 32 or ord(c) == 127 for c in url)):
        raise Rejected("Invalid address")
    try:
        parsed = urlsplit(url)
        host = (parsed.hostname or "").encode("idna").decode("ascii").lower()
        private_keys = {"access_token", "id_token", "refresh_token", "token", "api_key", "apikey",
                        "password", "passwd", "sessionid", "session_id", "authorization",
                        "x-amz-signature", "x-goog-signature", "client_secret", "oauth_token"}
        for segment in (parsed.query, parsed.fragment.lstrip("?")):
            if any(k.lower() in private_keys for k, _ in parse_qsl(segment, keep_blank_values=True)):
                raise Rejected("No sign-in or signed URLs")
        if (parsed.scheme != "https" or not host or "@" in parsed.netloc
                or parsed.port not in (None, 443) or len(host) > 253
                or owner and owner != host or "." not in host
                or host.endswith((".local", ".localhost", ".internal", ".localdomain", ".home", ".arpa"))
                or not all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label)
                           for label in host.split("."))):
            raise Rejected("Use one HTTPS site")
    except (ValueError, UnicodeError) as error:
        raise Rejected("Invalid HTTPS address") from error
    path = quote(parsed.path or "/", safe="/%:!$&'()*+,-.;=@_~")
    query = quote(parsed.query, safe="/?%:!$&'()*+,-.;=@_~")
    return host, urlunsplit(("https", host, path, query, ""))


def resolve(host):
    choices = socket.getaddrinfo(host, 443, family=socket.AF_INET, type=socket.SOCK_STREAM)
    ips = [ipaddress.ip_address(c[4][0]) for c in choices]
    if not ips or not all(i.version == 4 and i.is_global and not i.is_multicast
                          and not i.is_reserved for i in ips):
        raise Rejected("No confirmed public address")
    return str(ips[0])


def get(url, owner, deadline):
    # Redirects are validated before any new request. Never relay the remote
    # Location header to Chromium as a browser-controlled network request.
    for _ in range(5):
        host, url = address(url, owner)
        ip = resolve(host)
        seconds = min(7, deadline - time.monotonic())
        if seconds <= 0:
            raise TimeoutError()
        stream = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        stream.settimeout(seconds)
        conn = http.client.HTTPConnection(host, 443, timeout=seconds)
        try:
            stream.connect((ip, 443))
            conn.sock = ssl.create_default_context().wrap_socket(stream, server_hostname=host)
            # Never reconnect through HTTPConnection's default DNS path.
            conn.auto_open = False
            parsed = urlsplit(url)
            conn.request("GET", urlunsplit(("", "", parsed.path, parsed.query, "")), headers={
                "Host": host, "Accept": "text/html,text/plain,text/css,image/*", "Connection": "close",
                "Accept-Encoding": "identity", "User-Agent": "PersonalAgent/0.17 (read-only)"})
            response = conn.getresponse()
            if response.status in (301, 302, 303, 307, 308) and response.getheader("Location"):
                url = urljoin(url, response.getheader("Location"))
                continue
            if (response.status != 200 or response.getheader("Content-Encoding", "identity") != "identity"
                    or response.getheader("Content-Disposition", "").lower().startswith("attachment")):
                raise Rejected("Page could not be loaded")
            data = response.read(4194305)
            if not data or len(data) > 4194304:
                raise Rejected("Unsupported page size")
            mime = response.headers.get_content_type()
            charset = response.headers.get_content_charset()
            if mime.startswith("text/") and charset in ("utf-8", "gbk", "gb2312", "gb18030",
                                                         "big5", "windows-1252", "shift_jis"):
                mime += "; charset=" + charset
            return url, mime, data
        finally:
            conn.close()
            stream.close()
    raise Rejected("Too many redirects")


def content_type(mime, data):
    # Some small sites rely solely on the HTTP header. Without a charset,
    # leave legacy pages to the browser but render ordinary UTF-8 correctly.
    if mime.startswith("text/") and ";" not in mime:
        try:
            data.decode("utf-8")
            return mime + "; charset=utf-8"
        except UnicodeDecodeError:
            pass
    return mime


def website(cdp):
    class Website(cdp.Session):
        def start(self, page):
            self.host, self.url = address(page["url"])
            self.note = ""
            self.new_tab()
            self.call("Network.setBlockedURLs", urls=[
                "file:*", "filesystem:*", "http:*", "ftp:*", "chrome:*", "devtools:*", "chrome-extension:*"])
            self.first_load = True
            self.clicked = False
            result = self.call("Page.navigate", url=self.url)
            if self.first_load or result.get("errorText"):
                raise Rejected(self.note or "Cannot open site")
            while not self.loaded:
                self.event(self.read())

        def event(self, reply):
            if reply.get("sessionId") != self.session:
                return
            if reply.get("method") != "Fetch.requestPaused":
                return super().event(reply)
            p = reply["params"]
            key = p["requestId"]
            kind = p["resourceType"]
            req = p["request"]
            try:
                host, url = address(req["url"], self.host)
                if req["method"] != "GET" or req.get("hasPostData"):
                    raise Rejected("No submissions")
                if kind == "Document" and (self.first_load or self.clicked):
                    self.clicked = False
                    self.deadline = time.monotonic() + 11
                    final, mime, data = get(url, host, self.deadline)
                    if mime.split(";", 1)[0] not in ("text/html", "text/plain"):
                        raise Rejected("Unsupported document")
                    if mime.split(";", 1)[0] == "text/html" and final != url:
                        # Preserve relative paths after a same-site redirect.
                        import html
                        data = ('<base href="' + html.escape(final, quote=True) + '">').encode() + data
                    self.first_load = False
                    self.url = final
                    self.note = ""
                    self.issues = 0
                    self.remaining = 8 * 1024 * 1024
                elif kind in ("Stylesheet", "Image") and not self.first_load and self.remaining > 0:
                    if self.deadline - time.monotonic() < 1:
                        raise Rejected("Page dependencies took too long")
                    _, mime, data = get(url, host, self.deadline)
                    self.remaining -= len(data)
                    if mime.split(";", 1)[0] not in ("text/css", "image/jpeg", "image/webp", "image/gif", "image/png", "image/avif"):
                        raise Rejected("Unsupported resource")
                else:
                    raise Rejected("Read only")
                # Keep the response scriptless, opaque and without storage.
                origin = "https://" + self.host
                headers = {**cdp.HEADERS, "Content-Type": content_type(mime, data), "Access-Control-Allow-Origin": "*",
                           "Content-Security-Policy": (
                               f"sandbox; default-src 'none'; style-src 'unsafe-inline' {origin}; "
                               f"img-src data: {origin}; base-uri {origin}; form-action 'none'; "
                               "frame-ancestors 'none'; connect-src 'none'")}
                self.post("Fetch.fulfillRequest", requestId=key, responseCode=200,
                          responseHeaders=[dict(name=k, value=v) for k, v in headers.items()],
                          body=base64.b64encode(data).decode())
            except (OSError, ValueError, http.client.HTTPException):
                if kind == "Document":
                    self.note = "只读模式仅打开本站的公开 HTTPS 页面，请检查网址、网络和域名解析。"
                self.issues += 1
                self.post("Fetch.failRequest", requestId=key, errorReason="BlockedByClient")

        def perform(self, action):
            self.clicked = action["action"] == "tap"
            try:
                result = super().perform(action)
                result.update(url=self.url, note=self.note)
                return result
            finally:
                self.clicked = False

    return Website
