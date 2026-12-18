"""Immediately turn a MinerU result into a portable, offline HTML document."""
import argparse
import base64
import hashlib
from http.client import IncompleteRead
import html
from html.parser import HTMLParser
import io
import json
import os
import re
from pathlib import Path, PurePosixPath
import shutil
import tempfile
import time
from urllib.parse import unquote, urlsplit
import urllib.request
import urllib.error
import zipfile

from markdown_it import MarkdownIt
from PIL import Image


class SignedUpload(urllib.request.Request):
    # urllib otherwise injects application/x-www-form-urlencoded on PUT.
    # The storage URL was signed with an empty Content-Type.
    def has_header(self, name):
        return name.lower() == "content-type" or super().has_header(name)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def fetch(url, **kwargs):
    u = urlsplit(url)
    host = u.hostname or ""
    trusted = host == "mineru.net" or host.endswith(
        (".openxlab.org.cn", ".aliyuncs.com", ".mineru.net", ".mineru.com"))
    if (u.scheme != "https" or u.username or u.password or u.port not in (None, 443)
            or not trusted):
        raise ValueError("不受支持的下载域名，请使用本地结果压缩包")
    request = SignedUpload if kwargs.get("method") == "PUT" else urllib.request.Request
    return urllib.request.build_opener(NoRedirect).open(request(url, **kwargs), timeout=90)


class PageLimit(ValueError):
    def __init__(self, pages):
        super().__init__("MinerU 页数限制")
        self.pages = pages


def retry_read(read, progress):
    # Never replay a job submission or signed upload.
    for delay in (1, 3, 9, None):
        try:
            return read()
        except (urllib.error.URLError, ConnectionError, TimeoutError, IncompleteRead) as exc:
            if isinstance(exc, urllib.error.HTTPError):
                exc.close()
                if exc.code != 429 and exc.code < 500:
                    raise
            if delay is None:
                raise
            progress(f"网络暂时不可用，{delay} 秒后重试")
            time.sleep(delay)


def cloud(pdf, token, receive, *, progress=lambda message: None, checkpoint=None):
    def api(path, body=None):
        headers = {"Authorization": "Bearer " + token, "Content-Type": "application/json"}
        with fetch("https://mineru.net/api/v4/" + path, headers=headers,
                   data=json.dumps(body).encode() if body else None) as response:
            obj = json.load(response)
        if obj["code"] != 0:
            raise ValueError("MinerU 请求失败，错误编号 " + str(obj["code"]))
        return obj["data"]

    if checkpoint and checkpoint.exists():
        batch = checkpoint.read_text(encoding="ascii").strip()
    else:
        progress("正在上传至 MinerU")
        job = api("file-urls/batch", {"files": [{"name": "document.pdf"}], "model_version": "vlm"})
        with pdf.open("rb") as stream, fetch(job["file_urls"][0], method="PUT", data=stream,
                                             headers={"Content-Length": str(pdf.stat().st_size)}) as uploaded:
            if uploaded.status not in (200, 201, 204):
                raise ValueError("上传失败")
        batch = job["batch_id"]
        if checkpoint:
            checkpoint.write_text(batch, encoding="ascii")
    while True:
        result = retry_read(lambda: api("extract-results/batch/" + batch), progress)["extract_result"][0]
        counts = result.get("extract_progress") or {}
        pages = counts.get("total_pages")
        progress("正在解析" + (f" · {counts.get('extracted_pages', 0)}/{pages} 页" if pages else ""))
        if result["state"] == "failed":
            if checkpoint:
                checkpoint.unlink(missing_ok=True)
            reason = str(result.get("err_msg") or "").replace(token, "***")
            reason = re.sub(r"https?://\S+", "[链接]", reason)
            limit = re.search(r"exceeds limit.*?([0-9]+) pages", reason, re.I)
            if limit:
                raise PageLimit(int(limit.group(1)))
            raise ValueError("MinerU 解析失败 " + reason[:120])
        if result["state"] == "done":
            progress("正在下载解析包")
            def download():
                receive.seek(0)
                receive.truncate()
                with fetch(result["full_zip_url"]) as response:
                    shutil.copyfileobj(response, receive)
                    size = response.headers.get("Content-Length") if hasattr(response, "headers") else None
                    if size and receive.tell() != int(size):
                        raise ConnectionError("解析包下载不完整")
            retry_read(download, progress)
            receive.seek(0)
            return
        time.sleep(3)


def inline_image(raw):
    with Image.open(io.BytesIO(raw)) as pic:
        mime = Image.MIME.get(pic.format)
        pic.verify()
    with Image.open(io.BytesIO(raw)) as pic:
        pic.load()
    if mime not in ("image/png", "image/jpeg", "image/webp", "image/gif"):
        raise ValueError("图片格式不受支持")
    return "data:" + mime + ";base64," + base64.b64encode(raw).decode("ascii")


class Portable(HTMLParser):
    tags = set("p br hr h1 h2 h3 h4 h5 h6 pre code blockquote ol ul li em strong b i sub sup del table caption thead tbody tfoot tr td th div span figure figcaption".split())

    def __init__(self, read):
        super().__init__()
        self.read = read
        self.body = []
        self.search = []
        self.count = 0
        self.missing = []
        self.figures = {}
        self.regions = []

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "img":
            self.count += 1
            src = a.get("src") or ""
            self.figures[src] = self.count
            try:
                data = inline_image(self.read(src))
            except Exception as exc:
                name = "内嵌图" if src.startswith("data:") else PurePosixPath(src.split("?")[0]).name
                self.missing.append(f"图 {self.count} {name} ({type(exc).__name__})")
                return
            alt = a.get("alt") or ""
            self.body.append(f'<img src="{data}" alt="{html.escape(alt, quote=True)}">')
            self.search.append(f"[图 {self.count}] {alt}")
        elif tag in self.tags:
            spans = "".join(f' {k}="{a[k]}"' for k in ("rowspan", "colspan")
                            if (a.get(k) or "").isdigit() and tag in ("td", "th"))
            self.body.append(f"<{tag}{spans}>")
            if tag == "br":
                self.search.append("\n")
        elif tag in ("svg", "picture", "object", "iframe", "source", "canvas"):
            self.missing.append("未能归档的嵌入对象 " + tag)

    def handle_endtag(self, tag):
        if tag in self.tags:
            self.body.append(f"</{tag}>")
            if tag in ("td", "th"):
                self.search.append(" | ")
            if tag in ("p", "li", "tr", "div") or tag.startswith("h"):
                self.search.append("\n")

    def handle_data(self, data):
        self.body.append(html.escape(data))
        self.search.append(data)


def page_index(rows, parser, offset):
    # Keep the visual document from full.md. Use the structured blocks for
    # retrieval so repeated captions and identical equations retain their page.
    lines = []
    prev = 0
    line = 1
    for row in rows:
        page = offset + row["page_idx"] + 1
        if page != prev:
            lines.append(f"【PDF 原页 {page}】")
            prev = page
            line += 1
        kind = row["type"]
        if kind in ("page_number", "header", "footer"):
            continue
        start = len(lines)
        fig = parser.figures.get(row.get("img_path"))
        if fig:
            lines.append(f"[图 {fig}]")
        for key in ("text", "list_items", "table_body", "code_body", kind+"_caption", kind+"_footnote"):
            field = row.get(key)
            if isinstance(field, str):
                lines.append(field)
            elif isinstance(field, list):
                lines.extend(str(value) for value in field)
        if len(lines) > start:
            height = row.get("bbox")
            center = 0
            if (isinstance(height, list) and len(height) == 4
                    and all(isinstance(v, (float, int)) for v in height)
                    and 0 <= height[1] < height[3] <= 1000):
                center = int((height[1] + height[3]) / 2)
            end = line + sum(value.count("\n") + 1 for value in lines[start:])
            parser.regions.append([line, end - 1, page, center])
            line = end
    return "\n".join(lines) + "\n"


def archive(source, dest, pdf=None, *, figure_start=0, offset=0, regions=None):
    """No extraction to disk, no arbitrary local file references, no remote page assets."""
    with zipfile.ZipFile(source) as z:
        docs = [n for n in z.namelist() if PurePosixPath(n).name == "full.md"]
        if len(docs) != 1:
            raise ValueError("需要一个 full.md")
        root = PurePosixPath(docs[0]).parent
        md = z.read(docs[0]).decode("utf-8-sig")

        def read(src):
            if src.startswith("data:image/"):
                return base64.b64decode(src.split(",", 1)[1], validate=True)
            url = urlsplit(src)
            path = PurePosixPath(unquote(url.path))
            if url.scheme or url.netloc:
                if url.hostname != "cdn-mineru.openxlab.org.cn":
                    raise ValueError("外部图片未授权")
                local = [n for n in z.namelist() if PurePosixPath(n).name == path.name]
                if len(local) == 1:
                    return z.read(local[0])
                with fetch(src) as response:
                    return response.read()
            if path.is_absolute() or ".." in path.parts:
                raise ValueError("无效图片路径")
            return z.read(str(root / path))

        parser = Portable(read)
        parser.count = figure_start
        parser.feed(MarkdownIt("commonmark", {"html": True}).enable("table").render(md))
        parser.close()
        listing = [n for n in z.namelist() if n.endswith("_content_list.json")]
        if len(listing) == 1:
            rows = json.loads(z.read(listing[0]))
            if rows and all(isinstance(r.get("page_idx"), int) for r in rows):
                parser.search = [page_index(rows, parser, offset)]
    if parser.missing:
        raise ValueError("归档不完整，未生成成品\n" + "\n".join(parser.missing))
    if regions:
        regions.write_text(json.dumps(parser.regions), encoding="ascii")
    return save_html(parser, dest, pdf)


def save_html(parser, dest, pdf):
    title = html.escape(dest.stem)
    index = base64.b64encode("".join(parser.search).encode()).decode("ascii")
    digest = ""
    if pdf:
        with pdf.open("rb") as f:
            digest = hashlib.file_digest(f, "sha256").hexdigest()
    head = f"""<!doctype html><!--pa-mineru-v1-->
<html lang="zh"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'">
<meta name="source-sha256" content="{digest}"><title>{title}</title>
<style>body{{margin:3em auto;max-width:50em;padding:0 5%;font:17px/1.8 system-ui;color:#1c3335}}
h1,h2,h3{{line-height:1.4;margin-top:2em}}img{{display:block;max-width:100%;margin:1em auto}}
table,pre{{display:block;overflow:auto;border-collapse:collapse}}td,th{{padding:.4em;border:1px solid #bac8cb}}
@media print{{body{{margin:0}}table,pre{{overflow:visible}}}}</style></head><body>"""
    with tempfile.TemporaryDirectory(dir=dest.parent) as directory:
        tmp = Path(directory) / "document.html"
        with tmp.open("w", encoding="utf-8", newline="\n") as f:
            f.write(head)
            f.writelines(parser.body)
            f.write(f"\n<!--pa-text:{index}--></body></html>")
        os.link(tmp, dest)
    return parser.count


def merged_archive(pdf, task, token, progress):
    """Each volume becomes offline HTML before the next one starts."""
    from pypdf import PdfReader, PdfWriter
    reader = PdfReader(pdf)
    total = len(reader.pages)
    if not total:
        raise ValueError("空 PDF")
    # Some MinerU endpoints enforce 200 pages, others accept more.
    limit_file = task / "max-pages"
    limit = int(limit_file.read_text()) if limit_file.exists() else 200
    merged = Portable(None)
    first = 0
    line_offset = 0
    while first < total:
        end = min(total, first + limit)
        label = f"原件第 {first+1}–{end} 页"
        stem = task / f"pages-{first+1}-{end}"
        source = stem.with_suffix(".pdf")
        part = stem.with_suffix(".html")
        mapping = stem.with_suffix(".json")
        package = stem.with_suffix(".zip")
        if not part.exists():
            if not package.exists():
                if not token:
                    raise ValueError("请先配置 MINERU_TOKEN 再启动客户端")
                if first or end < total:
                    writer = PdfWriter()
                    writer.append(reader, pages=(first, end), import_outline=False)
                    writer.write(source)
                    writer.close()
                else:
                    source = pdf
                temp = stem.with_suffix(".partial")
                try:
                    with temp.open("wb") as stream:
                        cloud(source, token, stream, progress=lambda msg: progress(label + " · " + msg),
                              checkpoint=stem.with_suffix(".batch"))
                    temp.replace(package)
                except PageLimit as err:
                    if not 0 < err.pages < end-first:
                        raise
                    limit = err.pages
                    limit_file.write_text(str(limit))
                    continue
                finally:
                    if source != pdf:
                        source.unlink(missing_ok=True)
            progress(label + " · 正在嵌入图片")
            archive(package, part, pdf, figure_start=merged.count, offset=first, regions=mapping)
        doc = part.read_text(encoding="utf-8")
        body, marker, tail = doc.partition("<body>")[2].rpartition("<!--pa-text:")
        if not marker:
            raise ValueError("分卷 HTML 损坏")
        merged.body.extend([f"<h2>{label}</h2>", body])
        index = base64.b64decode(tail.split("-->")[0]).decode()
        merged.search.extend(["\n", label, "\n", index])
        line_offset += 2
        if mapping.exists():
            for a, b, page, center in json.loads(mapping.read_text(encoding="ascii")):
                merged.regions.append([a + line_offset, b + line_offset, page, center])
        line_offset += index.count("\n")
        merged.count += body.count('<img src="data:image/')
        first = end
    (task / "regions.json").write_text(json.dumps(merged.regions), encoding="ascii")
    return save_html(merged, task / "offline.html", pdf)


def main():
    cli = argparse.ArgumentParser(description="保留原始 PDF，生成配套的离线单文件 HTML")
    cli.add_argument("pdf", type=Path)
    mode = cli.add_mutually_exclusive_group(required=True)
    mode.add_argument("--zip", type=Path)
    mode.add_argument("--cloud", action="store_true", help="将指定 PDF 发送给 MinerU")
    args = cli.parse_args()
    dest = args.pdf.with_suffix(".html")
    if args.pdf.suffix.lower() != ".pdf" or not args.pdf.is_file() or dest.exists():
        cli.error("请选择已有 PDF，且目标 HTML 不得已存在")
    try:
        if args.cloud:
            token = os.environ.get("MINERU_TOKEN")
            if not token:
                raise ValueError("需要设置 MINERU_TOKEN")
            # Keep the downloaded response on conversion failure so expiring
            # links never force the user to pay for the same extraction twice.
            with tempfile.NamedTemporaryFile(dir=dest.parent, suffix=".mineru.zip", delete=False) as tmp:
                result = Path(tmp.name)
                try:
                    cloud(args.pdf, token, tmp)
                except Exception:
                    tmp.close()
                    result.unlink(missing_ok=True)
                    raise
            try:
                count = archive(result, dest, args.pdf)
            except Exception:
                print("已保留解析包供离线重试", result.name)
                raise
            result.unlink(missing_ok=True)
        else:
            count = archive(args.zip, dest, args.pdf)
    except ValueError as error:
        cli.error(str(error))
    except Exception as error:
        cli.error(f"未完成归档 ({type(error).__name__})，请检查环境、登录和网络")
    print(f"已保存 {dest.name}，内嵌 {count} 张图片")


if __name__ == "__main__":
    main()
