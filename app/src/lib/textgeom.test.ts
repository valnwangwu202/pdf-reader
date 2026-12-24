import { describe, expect, it } from "vitest";
import { caretAt, charAt, isOverText, lineAt, plainText, prepareText, rangeRects, wordAt } from "./textgeom";

/** Two lines: "Hi there" at y=10 and "you" at y=30; every glyph 10 wide and 12 tall. */
function sample() {
  const text = "Hi there\r\nyou";
  const boxes: number[] = [];
  let x = 100;
  let y = 10;
  for (const c of text) {
    if (c === "\r" || c === "\n") {
      boxes.push(0, 0, 0, 0);
      if (c === "\n") {
        x = 100;
        y = 30;
      }
    } else {
      boxes.push(x, y, 10, 12);
      x += 10;
    }
  }
  return prepareText({ text, boxes });
}

describe("text geometry", () => {
  const page = sample();

  it("finds the character under a point", () => {
    expect(charAt(page, 105, 15)).toBe(0);
    expect(charAt(page, 135, 15)).toBe(3);
    expect(charAt(page, 105, 35)).toBe(10);
  });

  it("stays on the line when the point is past its end", () => {
    expect(charAt(page, 500, 16)).toBe(7);
    expect(charAt(page, 0, 36)).toBe(10);
  });

  it("puts the caret after a character clicked on its right half", () => {
    expect(caretAt(page, 102, 15)).toBe(0);
    expect(caretAt(page, 108, 15)).toBe(1);
  });

  it("knows when a point is over text", () => {
    expect(isOverText(page, 105, 15)).toBe(true);
    expect(isOverText(page, 300, 15)).toBe(false);
    expect(isOverText(page, 105, 80)).toBe(false);
  });

  it("gives one rectangle per line for a range", () => {
    const rects = rangeRects(page, 3, 13);
    expect(rects).toEqual([
      { x: 130, y: 10, w: 50, h: 12 },
      { x: 100, y: 30, w: 30, h: 12 },
    ]);
    expect(rangeRects(page, 4, 4)).toEqual([]);
  });

  it("selects words and lines", () => {
    expect(wordAt(page, 4)).toEqual([3, 8]);
    expect(wordAt(page, 0)).toEqual([0, 2]);
    expect(wordAt(page, 2)).toEqual([0, 2]); // caret just after "Hi"
    expect(lineAt(page, 4)).toEqual([0, 8]);
    expect(lineAt(page, 11)).toEqual([10, 13]);
  });

  it("copies text with ordinary line breaks", () => {
    expect(plainText(page, 3, 13)).toBe("there\nyou");
  });

  it("keeps characters outside the basic plane whole", () => {
    const emoji = prepareText({ text: "a😀b", boxes: [0, 0, 5, 5, 5, 0, 5, 5, 10, 0, 5, 5] });
    expect(emoji.chars.length).toBe(3);
    expect(plainText(emoji, 1, 2)).toBe("😀");
  });
});
