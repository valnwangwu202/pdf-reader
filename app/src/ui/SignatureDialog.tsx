import { useEffect, useRef, useState } from "react";
import { normalise, type Signature } from "../annotations/signature";
import { smoothStroke } from "../annotations/shapes";

const PAD_W = 460;
const PAD_H = 180;

interface Props {
  /** The signature saved earlier, if there is one. */
  saved: Signature | null;
  /** Use this signature: it is kept for next time, and the next click on a page places it. */
  onUse(signature: Signature): void;
  onForget(): void;
  onClose(): void;
}

const pathOf = (stroke: number[], digits = 1): string => {
  const points = smoothStroke(stroke);
  let d = "";
  for (let i = 0; i < points.length; i += 2) d += `${i === 0 ? "M" : "L"}${points[i]!.toFixed(digits)} ${points[i + 1]!.toFixed(digits)}`;
  return d;
};

/** A pad to sign on with a pen, a finger or the mouse. The signature never leaves this computer. */
export function SignatureDialog({ saved, onUse, onForget, onClose }: Props) {
  const [drawing, setDrawing] = useState(saved === null);
  const [strokes, setStrokes] = useState<number[][]>([]);
  const current = useRef<number[] | null>(null);
  const pad = useRef<SVGSVGElement>(null);
  const first = useRef<HTMLButtonElement>(null);
  useEffect(() => first.current?.focus(), [drawing]);

  const pointOf = (event: React.PointerEvent): [number, number] => {
    const box = pad.current!.getBoundingClientRect();
    return [((event.clientX - box.left) / box.width) * PAD_W, ((event.clientY - box.top) / box.height) * PAD_H];
  };
  const down = (event: React.PointerEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    try {
      pad.current!.setPointerCapture(event.pointerId);
    } catch {
      // The pointer has already gone.
    }
    current.current = pointOf(event);
    setStrokes((old) => [...old, current.current!]);
  };
  const move = (event: React.PointerEvent) => {
    const stroke = current.current;
    if (!stroke) return;
    stroke.push(...pointOf(event));
    setStrokes((old) => [...old.slice(0, -1), stroke]);
  };
  const up = () => {
    current.current = null;
  };

  const made = drawing ? normalise(strokes) : saved;

  return (
    <div className="modal-backdrop" onKeyDown={(e) => e.key === "Escape" && onClose()}>
      <div className="modal signature-dialog" role="dialog" aria-modal="true" aria-label="Signature">
        <h2>{drawing ? "Draw your signature" : "Your signature"}</h2>
        {drawing ? (
          <svg
            ref={pad}
            className="signature-pad"
            viewBox={`0 0 ${PAD_W} ${PAD_H}`}
            onPointerDown={down}
            onPointerMove={move}
            onPointerUp={up}
            onPointerCancel={up}
          >
            <line x1="24" y1={PAD_H - 44} x2={PAD_W - 24} y2={PAD_H - 44} className="signature-line" />
            {strokes.map((s, i) => (
              <path key={i} d={pathOf(s)} />
            ))}
          </svg>
        ) : (
          <svg className="signature-pad saved" viewBox={`-0.05 -0.05 1.1 ${saved!.aspect + 0.1}`}>
            {saved!.strokes.map((s, i) => (
              <path key={i} d={pathOf(s, 4)} style={{ strokeWidth: 0.012 }} />
            ))}
          </svg>
        )}
        <p>
          {drawing
            ? "Sign with your pen, finger or mouse. It is kept on this computer only."
            : "Choose Place on page, then click where it should go. You can drag it afterwards."}
        </p>
        <div className="modal-actions">
          {drawing ? (
            <button type="button" className="signature-clear" onClick={() => setStrokes([])} disabled={strokes.length === 0}>
              Clear
            </button>
          ) : (
            <button
              type="button"
              className="signature-redo"
              onClick={() => {
                onForget();
                setStrokes([]);
                setDrawing(true);
              }}
            >
              Draw a new one
            </button>
          )}
          <span className="tool-spacer" />
          <button type="button" onClick={onClose} ref={drawing ? first : undefined}>
            Cancel
          </button>
          <button type="button" className="primary signature-use" disabled={!made} onClick={() => made && onUse(made)} ref={drawing ? undefined : first}>
            Place on page
          </button>
        </div>
      </div>
    </div>
  );
}
