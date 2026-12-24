"""Generates the small PDFs used by the engine tests.

Run: python3 scripts/make_fixtures.py   (needs reportlab and pypdf)
The output is committed, so this only needs re-running when a fixture changes.
"""
import io
import pathlib

from pypdf import PdfReader, PdfWriter
from pypdf.generic import ArrayObject, FloatObject, NameObject, NumberObject
from reportlab.lib.pagesizes import A4, letter
from reportlab.pdfgen import canvas

OUT = pathlib.Path(__file__).resolve().parent.parent / "tests" / "fixtures"
OUT.mkdir(parents=True, exist_ok=True)


def basic():
    """Three pages with text, a two-level outline, an internal link and a web link."""
    c = canvas.Canvas(str(OUT / "basic.pdf"), pagesize=A4, invariant=1)
    c.setTitle("Basic fixture")
    c.setAuthor("Test Author")
    w, h = A4

    c.bookmarkPage("p1")
    c.addOutlineEntry("Chapter One", "p1", level=0)
    c.setFont("Helvetica", 24)
    c.drawString(72, h - 100, "Chapter One")
    c.setFont("Helvetica", 12)
    c.drawString(72, h - 140, "The annual")
    c.drawString(72, h - 156, "report covers Example topics and example cases.")
    c.drawString(72, h - 200, "Jump to chapter two")
    c.linkAbsolute("", "p2", Rect=(72, h - 204, 190, h - 188))
    c.drawString(72, h - 230, "Visit the website")
    c.linkURL("https://example.com/", (72, h - 234, 170, h - 218))
    c.showPage()

    c.bookmarkPage("p2")
    c.addOutlineEntry("Chapter Two", "p2", level=0)
    c.setFont("Helvetica", 24)
    c.drawString(72, h - 100, "Chapter Two")
    c.bookmarkHorizontal("sec", 72, h - 300)
    c.addOutlineEntry("Section 2.1", "sec", level=1)
    c.setFont("Helvetica", 12)
    c.drawString(72, h - 300, "Section 2.1 has one example.")
    c.showPage()

    c.setFont("Helvetica", 12)
    c.drawString(72, h - 100, "Last page. Nothing to find here.")
    # A solid red square in the top-left corner, for render checks.
    c.setFillColorRGB(1, 0, 0)
    c.rect(0, h - 72, 72, 72, stroke=0, fill=1)
    c.showPage()
    c.save()


def rotated():
    """Four letter pages rotated 0/90/180/270, each with a crop box offset from the origin.

    Every page has the word MARKER with its baseline starting at user-space (150, 500)
    and a blue square covering user-space (100..150, 100..150).
    """
    buf = io.BytesIO()
    c = canvas.Canvas(buf, pagesize=letter, invariant=1)
    for _ in range(4):
        c.setFont("Helvetica", 20)
        c.drawString(150, 500, "MARKER")
        c.setFillColorRGB(0, 0, 1)
        c.rect(100, 100, 50, 50, stroke=0, fill=1)
        c.setFillColorRGB(0, 0, 0)
        c.showPage()
    c.save()
    reader = PdfReader(io.BytesIO(buf.getvalue()))
    writer = PdfWriter()
    for i, page in enumerate(reader.pages):
        page[NameObject("/CropBox")] = ArrayObject([FloatObject(v) for v in (50, 40, 562, 752)])
        page[NameObject("/Rotate")] = NumberObject(i * 90)
        writer.add_page(page)
    with open(OUT / "rotated.pdf", "wb") as f:
        writer.write(f)


def encrypted():
    reader = PdfReader(str(OUT / "basic.pdf"))
    writer = PdfWriter()
    for page in reader.pages:
        writer.add_page(page)
    writer.encrypt("secret", algorithm="AES-256")
    with open(OUT / "encrypted.pdf", "wb") as f:
        writer.write(f)


def long():
    """500 pages of text, for scrolling and search performance."""
    c = canvas.Canvas(str(OUT / "long.pdf"), pagesize=A4, invariant=1, pageCompression=1)
    w, h = A4
    for n in range(1, 501):
        c.setFont("Helvetica", 11)
        for line in range(45):
            c.drawString(72, h - 72 - line * 15, f"Page {n} line {line + 1}: the quick brown fox jumps over the lazy dog.")
        if n == 321:
            c.drawString(72, 60, "The needle is hidden here.")
        c.showPage()
    c.save()


def broken():
    (OUT / "broken.pdf").write_bytes(b"This is not a PDF file at all.\n" * 20)


if __name__ == "__main__":
    basic()
    rotated()
    encrypted()
    long()
    broken()
    for p in sorted(OUT.glob("*.pdf")):
        print(f"{p.name}: {p.stat().st_size} bytes")
