// Colours and line widths offered for annotations, and what each tool starts with.
import type { Tool, ToolStyle } from "../viewer/Viewer";

export const COLORS: { value: string; name: string }[] = [
  { value: "#ffeb3c", name: "Yellow" },
  { value: "#8be28f", name: "Green" },
  { value: "#7cc4ff", name: "Light blue" },
  { value: "#ff9ebb", name: "Pink" },
  { value: "#ffb347", name: "Orange" },
  { value: "#e53935", name: "Red" },
  { value: "#1e5bd8", name: "Blue" },
  { value: "#1c1c1f", name: "Black" },
];

export const WIDTHS = [1, 2, 4, 8];

/** Tools that share one remembered colour and width. */
export type StyleGroup = "highlight" | "textLine" | "draw" | "note" | "text";

export function groupOf(tool: Tool): StyleGroup | null {
  switch (tool) {
    case "highlight":
      return "highlight";
    case "underline":
    case "strikeout":
    case "squiggly":
      return "textLine";
    case "pen":
    case "line":
    case "arrow":
    case "doubleArrow":
    case "dashed":
    case "triangle":
    case "diamond":
    case "pentagon":
    case "hexagon":
    case "star":
    case "rectangle":
    case "ellipse":
      return "draw";
    case "note":
      return "note";
    case "text":
      return "text";
    default:
      return null;
  }
}

const DEFAULTS: Record<StyleGroup, ToolStyle> = {
  highlight: { color: "#ffeb3c", width: 2 },
  textLine: { color: "#e53935", width: 2 },
  draw: { color: "#e53935", width: 2 },
  note: { color: "#ffeb3c", width: 2 },
  text: { color: "#1c1c1f", width: 2 },
};

/** Type sizes offered for text boxes, in points. */
export const FONT_SIZES = [10, 12, 14, 18, 24, 36];
export const DEFAULT_FONT_SIZE = 14;

const KEY = "annotation-styles";

export function loadStyles(): Record<StyleGroup, ToolStyle> {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Partial<Record<StyleGroup, ToolStyle>>;
    const out = { ...DEFAULTS };
    for (const group of Object.keys(DEFAULTS) as StyleGroup[]) {
      const s = saved[group];
      if (s && /^#[0-9a-f]{6}$/i.test(s.color) && Number.isFinite(s.width) && s.width > 0) out[group] = { color: s.color, width: s.width };
    }
    return out;
  } catch {
    return { ...DEFAULTS };
  }
}

export function saveStyles(styles: Record<StyleGroup, ToolStyle>): void {
  localStorage.setItem(KEY, JSON.stringify(styles));
}

const KIND_NAMES: Record<string, string> = {
  highlight: "Highlight",
  underline: "Underline",
  strikeout: "Strikethrough",
  squiggly: "Squiggly underline",
  note: "Note",
  ink: "Drawing",
  rectangle: "Rectangle",
  ellipse: "Ellipse",
  text: "Text",
};

export function kindName(kind: string): string {
  return KIND_NAMES[kind] ?? "Annotation";
}
