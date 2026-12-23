#!/usr/bin/env python3
"""Makes one small file of each kind in DIR, for trying the viewer by hand and for
tests/formats.rs. Uses ImageMagick and ffmpeg where they are installed."""
import gzip, io, json, os, shutil, sqlite3, struct, subprocess, sys, tarfile, zipfile

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
os.chdir(out)


def put(name, data):
    open(name, "wb").write(data.encode() if isinstance(data, str) else data)


def zipped(name, files):
    with zipfile.ZipFile(name, "w", zipfile.ZIP_DEFLATED) as z:
        for k, v in files.items():
            z.writestr(k, v)


def run(*args):
    if shutil.which(args[0]):
        subprocess.run(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)


run("magick", "-size", "640x400", "plasma:tomato-steelblue", "-seed", "1", "picture.png")
if not os.path.exists("picture.png"):
    import zlib
    rows = b"".join(b"\0" + bytes([x * 8 % 256, 90, 160]) * 32 for x in range(32))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    put("picture.png", b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 32, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
png = open("picture.png", "rb").read()
for ext in "jpg webp gif bmp tiff ico tga qoi ppm heic avif jxl jp2 psd xcf".split():
    size = "128x128!" if ext == "ico" else "100%"
    run("magick", "picture.png", "-resize", size, f"picture.{ext}")
run("magick", "-delay", "20", "-size", "200x120", "xc:tomato", "xc:gold", "xc:seagreen", "moving.gif")
put("drawing.svg", '<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200"><rect width="300" height="200" rx="24" fill="#335"/><circle cx="150" cy="100" r="60" fill="#fb8"/></svg>')
put("notes.txt", "Plain words.\nA second line.\n")
put("latin1.txt", "caf\xe9 na\xefve\n".encode("latin-1"))
put("code.rs", 'fn main() {\n    // greets\n    println!("hello");\n}\n')
put("data.json", json.dumps({"name": "Toren", "list": list(range(300))}))
put("table.csv", "Name,Amount,Note\n" + "".join(f"Row {i},{i * 7},\"a, b\"\n" for i in range(400)))
put("readme.md", "# Title\n\nWords in **bold**, *italic*, `code` and a [link](https://example.org).\n\n- one\n- two\n    - inner\n\n1. first\n2. second\n\n> A quote.\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|---|\n| 1 | two words |\n\n- [x] done\n- [ ] open\n\n![pic](picture.png)\n")
put("page.html", "<html><head><title>x</title><style>p{}</style></head><body><h1>Hi &amp; bye</h1><p>Some <b>bold</b> text.</p><ul><li>a<li>b</ul><script>no()</script></body></html>")
put("letter.rtf", r"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\b Dear\b0  reader,\par caf\'e9 \u8364? done.\par}")
put("book.ipynb", json.dumps({"cells": [{"cell_type": "markdown", "source": ["# Notes"]}, {"cell_type": "code", "source": ["print(1)"], "outputs": [{"text": ["1\n"]}]}]}))
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
zipped("letter.docx", {
    "word/document.xml": f'<w:document {W}><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Report</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">Fish &amp; </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>chips</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:drawing><a:blip r:embed="rId1"/></w:drawing></w:r></w:p></w:body></w:document>',
    "word/_rels/document.xml.rels": '<Relationships><Relationship Id="rId1" Target="media/i.png"/></Relationships>',
    "word/media/i.png": png})
P = W + ' xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"'
zipped("talk.pptx", {f"ppt/slides/slide{i}.xml": f'<p:sld {P}><p:sp><p:nvPr><p:ph type="title"/></p:nvPr><a:p><a:r><a:t>Slide title {i}</a:t></a:r></a:p></p:sp></p:sld>' for i in (1, 2, 10)})
O = 'xmlns:office="o" xmlns:text="t" xmlns:table="tb" xmlns:draw="d" xmlns:style="s"'
zipped("letter.odt", {"content.xml": f'<office:document-content {O}><office:body><office:text><text:h text:outline-level="1">Heading</text:h><text:p>Open <text:span>document</text:span> words.</text:p></office:text></office:body></office:document-content>'})
zipped("sheet.xlsx", {
    "[Content_Types].xml": '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>',
    "_rels/.rels": '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>',
    "xl/workbook.xml": '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>',
    "xl/_rels/workbook.xml.rels": '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>',
    "xl/worksheets/sheet1.xml": '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>42</v></c><c r="B1"><v>7.5</v></c></row></sheetData></worksheet>'})
zipped("story.epub", {
    "META-INF/container.xml": '<container><rootfiles><rootfile full-path="OPS/book.opf"/></rootfiles></container>',
    "OPS/book.opf": '<package xmlns:dc="d"><metadata><dc:title>A Story</dc:title><dc:creator>Someone</dc:creator></metadata><manifest><item id="a" href="one.xhtml"/></manifest><spine><itemref idref="a"/></spine></package>',
    "OPS/one.xhtml": "<html><body><h1>Chapter 1</h1><p>It began.</p><img src='i.png'/></body></html>", "OPS/i.png": png})
zipped("strip.cbz", {f"{i}.png": png for i in range(1, 4)})
zipped("things.zip", {"a/b.txt": "x", "a/c/d.txt": "y" * 5000, "e.txt": "z"})
with tarfile.open("things.tar.gz", "w:gz") as t:
    t.add("notes.txt"); t.add("code.rs", "src/code.rs")
put("log.txt.gz", gzip.compress(b"packed words\n"))
run("7z", "a", "things.7z", "notes.txt")
put("empty.txt", "")
put("mystery.bin", bytes(range(256)) * 8)
put("wrongname.txt", png)
put("broken.png", png[:min(200, len(png) // 2)])
put("broken.docx", b"PK\x03\x04 not really")
db = sqlite3.connect("things.sqlite"); db.execute("drop table if exists people")
db.execute("create table people(id integer, name text)"); db.executemany("insert into people values(?,?)", [(i, f"Person {i}") for i in range(50)]); db.commit(); db.close()
cube = [(x, y, z) for x in (0, 1) for y in (0, 1) for z in (0, 1)]
quads = [(1, 2, 4, 3), (5, 7, 8, 6), (1, 5, 6, 2), (3, 4, 8, 7), (1, 3, 7, 5), (2, 6, 8, 4)]
put("cube.obj", "".join("v %d %d %d\n" % c for c in cube) + "".join("f %d %d %d %d\n" % q for q in quads))
tris = [t for q in quads for t in ((q[0], q[1], q[2]), (q[0], q[2], q[3]))]
put("cube.stl", b"\0" * 80 + struct.pack("<I", len(tris)) + b"".join(struct.pack("<3f", 0, 0, 0) + b"".join(struct.pack("<3f", *cube[i - 1]) for i in t) + b"\0\0" for t in tris))
put("cube.ply", "ply\nformat ascii 1.0\nelement vertex 8\nproperty float x\nproperty float y\nproperty float z\nelement face 6\nproperty list uchar int vertex_indices\nend_header\n" + "".join("%d %d %d\n" % c for c in cube) + "".join("4 %d %d %d %d\n" % tuple(i - 1 for i in q) for q in quads))


def pdf(pages):
    objects = [b"<</Type/Catalog/Pages 2 0 R>>", None, b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"]
    kids = []
    for i in range(pages):
        body = f"BT /F 40 Tf 80 700 Td (Page {i + 1}) Tj ET 0.9 0.4 0.3 rg 80 400 300 200 re f".encode()
        objects.append(b"<</Length %d>>stream\n" % len(body) + body + b"\nendstream")
        kids.append(len(objects) + 1)
        objects.append(b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents %d 0 R/Resources<</Font<</F 3 0 R>>>>>>" % len(objects))
    objects[1] = b"<</Type/Pages/Count %d/Kids[%s]>>" % (pages, b" ".join(b"%d 0 R" % k for k in kids))
    b, at = io.BytesIO(b"%PDF-1.4\n"), []
    b.seek(0, 2)
    for i, o in enumerate(objects):
        at.append(b.tell()); b.write(b"%d 0 obj\n" % (i + 1) + o + b"\nendobj\n")
    x = b.tell()
    b.write(b"xref\n0 %d\n0000000000 65535 f \n" % (len(at) + 1) + b"".join(b"%010d 00000 n \n" % a for a in at))
    b.write(b"trailer<</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % (len(at) + 1, x))
    return b.getvalue()


put("paper.pdf", pdf(12))
run("ffmpeg", "-y", "-f", "lavfi", "-i", "testsrc=s=640x360:d=3", "-f", "lavfi", "-i", "sine=d=3", "clip.mp4")
run("ffmpeg", "-y", "-f", "lavfi", "-i", "sine=f=330:d=3", "-metadata", "title=Tone", "tone.mp3")
