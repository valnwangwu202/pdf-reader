import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { COLORS, FONT_SIZES, WIDTHS, kindName } from "../annotations/palette";
import type { Annotation } from "../backend";
import { IconTrash } from "./icons";

interface Props {
  annotation: Annotation;
  /** Where to draw the popup: an element the viewer keeps just below the annotation. */
  anchor: HTMLElement;
  onColor(color: string): void;
  onWidth(width: number): void;
  onFontSize(size: number): void;
  onComment(text: string): void;
  onDelete(): void;
}

/** The small panel shown under a picked annotation: colour, thickness, comment, delete. */
export function AnnotationPopup({ annotation, anchor, onColor, onWidth, onFontSize, onComment, onDelete }: Props) {
  const [text, setText] = useState(annotation.contents);
  const saved = useRef(annotation.contents);
  const latest = useRef({ text, onComment });
  latest.current = { text, onComment };
  const box = useRef<HTMLTextAreaElement>(null);

  // A different annotation was picked, or its comment changed elsewhere (undo).
  useEffect(() => {
    setText(annotation.contents);
    saved.current = annotation.contents;
  }, [annotation.id, annotation.contents]);

  // A new, empty note is waiting for its text.
  useEffect(() => {
    if (annotation.kind === "note" && annotation.contents === "") box.current?.focus();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [annotation.id]);

  const commit = () => {
    const { text, onComment } = latest.current;
    if (text !== saved.current) {
      saved.current = text;
      onComment(text);
    }
  };

  // Save shortly after typing stops, and when the popup goes away.
  useEffect(() => {
    if (text === saved.current) return;
    const timer = window.setTimeout(commit, 700);
    return () => window.clearTimeout(timer);
  }, [text]);
  useEffect(() => commit, [annotation.id]);

  const hasWidth = annotation.kind === "ink" || annotation.kind === "rectangle" || annotation.kind === "ellipse";

  return createPortal(
    <div className="annot-popup" onPointerDown={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}>
      <div className="annot-popup-row">
        <span className="annot-popup-kind">{kindName(annotation.kind)}</span>
        <button className="tool delete-annotation" title="Delete (Del)" onClick={onDelete}>
          <IconTrash />
        </button>
      </div>
      <div className="swatches">
        {COLORS.map((c) => (
          <button
            key={c.value}
            className={c.value === annotation.color.toLowerCase() ? "swatch-button current" : "swatch-button"}
            title={c.name}
            aria-label={c.name}
            onClick={() => onColor(c.value)}
          >
            <span className="swatch" style={{ background: c.value }} />
          </button>
        ))}
      </div>
      {hasWidth && (
        <div className="widths">
          {WIDTHS.map((w) => (
            <button
              key={w}
              className={w === annotation.width ? "width-button current" : "width-button"}
              title={`${w} pt`}
              aria-label={`Thickness ${w} points`}
              onClick={() => onWidth(w)}
            >
              <span style={{ height: Math.max(1, w), background: "currentColor" }} />
            </button>
          ))}
        </div>
      )}
      {annotation.kind === "text" && (
        <label className="font-size">
          Size
          <select value={annotation.fontSize} aria-label="Text size" onChange={(e) => onFontSize(Number(e.target.value))}>
            {[...new Set([...FONT_SIZES, annotation.fontSize])]
              .sort((a, b) => a - b)
              .map((size) => (
                <option key={size} value={size}>
                  {size} pt
                </option>
              ))}
          </select>
        </label>
      )}
      <textarea
        ref={box}
        className="annot-comment"
        value={text}
        placeholder={annotation.kind === "text" ? "Text" : "Add a comment"}
        rows={3}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
      />
    </div>,
    anchor,
  );
}
