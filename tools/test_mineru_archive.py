import base64
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from PIL import Image
from mineru_archive import archive, cloud


class ArchiveTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.dest = Path(directory.name) / "book.html"
        self.pdf = self.dest.with_suffix(".pdf")
        self.pdf.write_bytes(b"PDF fixture")
        png = io.BytesIO()
        Image.new("RGB", (3, 4)).save(png, format="PNG")
        self.png = png.getvalue()

    def result(self, md):
        buf = io.BytesIO()
        with ZipFile(buf, "w") as z:
            z.writestr("nested/full.md", md)
            z.writestr("nested/images/a.png", self.png)
        return buf.getvalue()

    def test_cloud_to_independent_html(self):
        doc = self.result('![figure](images/a.png)\n\n<table><tr><td><img src="images/a.png"></td></tr></table>\n\n<script>bad()</script>')
        responses = [
            io.BytesIO(json.dumps({"code": 0, "data": v}).encode())
            for v in ({"batch_id": "test", "file_urls": ["upload"]},
                      {"extract_result": [{"state": "done", "full_zip_url": "result"}]})
        ]
        reply = io.BytesIO()
        reply.status = 200
        responses.insert(1, reply)
        responses.append(io.BytesIO(doc))
        result = io.BytesIO()
        with patch("mineru_archive.fetch", side_effect=responses) as fetch:
            cloud(self.pdf, "test-token", result)
            self.assertEqual(fetch.call_count, 4)
            self.assertNotIn("Authorization", fetch.call_args_list[1].kwargs["headers"])
            self.assertNotIn("headers", fetch.call_args_list[3].kwargs)
            self.assertEqual(archive(result, self.dest, self.pdf), 2)
        result.close()
        page = self.dest.read_text(encoding="utf-8")
        self.assertNotIn("<script", page)
        self.assertNotIn("images/a.png", page)
        self.assertEqual(page.count(base64.b64encode(self.png).decode()), 2)
        self.assertEqual(self.pdf.read_bytes(), b"PDF fixture")
        with self.assertRaises(FileExistsError):
            archive(io.BytesIO(doc), self.dest, self.pdf)

    def test_expired_links_and_missing_files(self):
        md = "![a](https://cdn-mineru.openxlab.org.cn/result/a.png)"
        with patch("mineru_archive.fetch", side_effect=OSError):
            self.assertEqual(archive(io.BytesIO(self.result(md)), self.dest), 1)
            bad = md.replace("a.png", "missing.png") + "\n\n![b](../local.png)"
            other = self.dest.with_name("broken.html")
            with self.assertRaisesRegex(ValueError, "missing.png"):
                archive(io.BytesIO(self.result(bad)), other)
            self.assertFalse(other.exists())

    def test_split_resume_and_figure_numbers(self):
        from pypdf import PdfReader, PdfWriter
        from mineru_archive import merged_archive
        writer = PdfWriter()
        for _ in range(3):
            writer.add_blank_page(width=100, height=100)
        writer.write(self.pdf)
        task = self.dest.parent
        (task / "max-pages").write_text("2")
        calls = []

        def parse(pdf, token, stream, **kwargs):
            calls.append(len(PdfReader(pdf).pages))
            if len(calls) == 2:
                self.assertTrue((task / "pages-1-2.html").exists())
                raise ConnectionError()
            stream.write(self.result("![figure](images/a.png)"))

        with patch("mineru_archive.cloud", side_effect=parse):
            with self.assertRaises(ConnectionError):
                merged_archive(self.pdf, task, "fixture", print)
            self.assertEqual(merged_archive(self.pdf, task, "fixture", print), 2)
        self.assertEqual(calls, [2, 1, 1])
        page = (task / "offline.html").read_text(encoding="utf8")
        index = base64.b64decode(page.split("<!--pa-text:")[1].split("-->")[0]).decode()
        self.assertIn("[图 1]", index)
        self.assertIn("[图 2]", index)

    def test_reconnect_without_new_job(self):
        checkpoint = self.pdf.with_suffix(".batch")
        checkpoint.write_text("existing")
        ready = {"state": "done", "full_zip_url": "result"}
        status = io.BytesIO(json.dumps({"code": 0, "data": {"extract_result": [ready]}}).encode())
        data = io.BytesIO(b"old partial bytes")
        replies = [TimeoutError(), status, ConnectionResetError(), io.BytesIO(b"zip")]
        with patch("mineru_archive.fetch", side_effect=replies) as get, patch("time.sleep"):
            cloud(self.pdf, "fixture", data, checkpoint=checkpoint)
        self.assertEqual(data.read(), b"zip")
        self.assertFalse(any(call.kwargs.get("data") for call in get.call_args_list))

    def test_regions_across_volumes_with_repeated_formula(self):
        from pypdf import PdfWriter
        from mineru_archive import merged_archive
        task = self.pdf.parent
        writer = PdfWriter()
        for volume in [1, 2]:
            writer.add_blank_page(width=100, height=100)
            rows = [
                dict(type="equation", text="a\nb", page_idx=0, bbox=[0, 230, 456, 270]),
                dict(type="image", img_path="a.png", page_idx=0, bbox=[0, 0, 500, 800]),
            ]
            with ZipFile(task / f"pages-{volume}-{volume}.zip", "w") as z:
                z.writestr("full.md", "a\nb\n\n![figure](a.png)")
                z.writestr("a.png", self.png)
                z.writestr("book_content_list.json", json.dumps(rows))
        writer.write(self.pdf)
        (task / "max-pages").write_text("1")
        merged_archive(self.pdf, task, None, lambda _: None)
        doc = (task / "offline.html").read_text(encoding="utf8")
        index = base64.b64decode(doc.split("<!--pa-text:")[1].split("-->")[0]).decode().splitlines()
        regions = json.loads((task / "regions.json").read_text())
        self.assertEqual(len(regions), 4)
        for first, last, page, center in regions:
            if center == 250:
                self.assertEqual(index[first-1:last], ["a", "b"])
            else:
                self.assertEqual(index[first-1:last], [f"[图 {page}]"])
        self.assertEqual([r[2] for r in regions], [1, 1, 2, 2])
