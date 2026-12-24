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


def form():
    """A fillable form: text boxes, a tick box, a pair of options, a drop-down and a list."""
    c = canvas.Canvas(str(OUT / "form.pdf"), pagesize=A4, invariant=1)
    c.setTitle("Form fixture")
    w, h = A4
    f = c.acroForm
    c.setFont("Helvetica", 16)
    c.drawString(72, h - 80, "Application form")
    c.setFont("Helvetica", 11)
    c.drawString(72, h - 125, "Full name")
    f.textfield(name="name", tooltip="Full name", x=180, y=h - 135, width=250, height=22, borderStyle="inset", forceBorder=True)
    c.drawString(72, h - 165, "Email")
    f.textfield(name="email", x=180, y=h - 175, width=250, height=22, value="old@example.com", forceBorder=True)
    c.drawString(72, h - 205, "Comments")
    f.textfield(name="comments", x=180, y=h - 275, width=250, height=82, fieldFlags="multiline", forceBorder=True)
    c.drawString(72, h - 305, "Subscribe")
    f.checkbox(name="subscribe", x=180, y=h - 312, size=16, buttonStyle="check", forceBorder=True)
    c.drawString(72, h - 340, "Contact by")
    f.radio(name="contact", value="phone", x=180, y=h - 347, size=16, selected=False, forceBorder=True)
    c.drawString(202, h - 340, "Phone")
    f.radio(name="contact", value="post", x=260, y=h - 347, size=16, selected=True, forceBorder=True)
    c.drawString(282, h - 340, "Post")
    c.drawString(72, h - 380, "Country")
    f.choice(name="country", x=180, y=h - 390, width=150, height=22, options=["Ireland", "Nigeria", "France"], value="Ireland", forceBorder=True)
    c.drawString(72, h - 420, "Interests")
    f.listbox(name="interests", x=180, y=h - 490, width=150, height=80, options=["Reading", "Music", "Sport", "Travel"], value="Music", forceBorder=True)
    c.drawString(72, h - 520, "Reference")
    f.textfield(name="reference", x=180, y=h - 530, width=150, height=22, value="REF-001", fieldFlags="readOnly", forceBorder=True)
    c.showPage()
    c.save()


def spaced():
    """One page whose lines are set with extra room after letters and after spaces
    (the settings a rewritten page loses), and a stamp kept apart as a form."""
    c = canvas.Canvas(str(OUT / "spaced.pdf"), pagesize=A4, invariant=1, pageCompression=1)
    w, h = A4
    lines = [
        (0.0, 0.0, "Minutes of the residents meeting held in the main hall"),
        (0.9, 0.0, "Every letter on this line stands a little apart"),
        (0.0, 4.5, "The words on this line are spread to fill the measure"),
        (0.6, 3.0, "Both settings at once, as a typesetter squares a line"),
        (-0.3, 0.0, "And this one is drawn tight to save a little room"),
        (0.0, 0.0, "The treasurer reported a balance of 4,310 in the account"),
    ]
    y = h - 100
    for letter, word, words in lines:
        t = c.beginText(72, y)
        t.setFont("Times-Roman", 13)
        t.setCharSpace(letter)
        t.setWordSpace(word)
        t.textLine(words)
        c.drawText(t)
        y -= 28
    c.beginForm("stamp")
    c.setFont("Helvetica-Bold", 16)
    c.rect(0, 0, 260, 40)
    c.drawString(12, 14, "Received by the secretary")
    c.endForm()
    c.saveState()
    c.translate(72, h - 340)
    c.doForm("stamp")
    c.restoreState()
    c.save()


def aligned():
    """A letter with lines set to the left, in the middle and to the right, to check
    that an edited line stays where its setting puts it."""
    c = canvas.Canvas(str(OUT / "aligned.pdf"), pagesize=A4, invariant=1, pageCompression=1)
    w, h = A4
    left, right = 72, w - 72
    c.setFont("Helvetica", 11)
    y = h - 80
    for words in ["14 Harbour Road", "Kinsale, County Cork", "3 March 2025"]:
        c.drawRightString(right, y, words)
        y -= 15
    c.setFont("Helvetica-Bold", 18)
    c.drawCentredString(w / 2, h - 170, "Notice of the Annual Meeting")
    c.setFont("Helvetica-Oblique", 12)
    c.drawCentredString(w / 2, h - 192, "to be held in the parish hall")
    c.setFont("Times-Roman", 12)
    y = h - 240
    body = [
        (20, "Members are asked to come to the annual meeting of the society, where the"),
        (0, "accounts for the year will be read and a new committee chosen. Tea will be"),
        (0, "served afterwards. Please bring this notice with you."),
        (20, "Anyone who cannot come may send a note to the secretary before the day."),
    ]
    for indent, words in body:
        c.drawString(left + indent, y, words)
        y -= 16
    c.setFont("Helvetica", 11)
    c.drawRightString(right, y - 30, "Signed, the secretary")
    c.save()


def broken():
    (OUT / "broken.pdf").write_bytes(b"This is not a PDF file at all.\n" * 20)


if __name__ == "__main__":
    basic()
    rotated()
    encrypted()
    long()
    form()
    spaced()
    aligned()
    broken()
    for p in sorted(OUT.glob("*.pdf")):
        print(f"{p.name}: {p.stat().st_size} bytes")
