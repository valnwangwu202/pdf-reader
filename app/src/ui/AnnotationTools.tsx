import { useEffect, useRef, useState, type ReactNode } from "react";
import { COLORS, WIDTHS } from "../annotations/palette";
import type { Tool, ToolStyle } from "../viewer/Viewer";
import {
  IconArrow,
  IconDashed,
  IconDiamond,
  IconDoubleArrow,
  IconHexagon,
  IconPentagon,
  IconStar,
  IconTriangle,
  IconCursor,
  IconEllipse,
  IconHighlight,
  IconLine,
  IconNote,
  IconPen,
  IconRect,
  IconRedo,
  IconSave,
  IconCaret,
  IconSign,
  IconStrike,
  IconText,
  IconTools,
  IconUnderline,
  IconUndo,
} from "./icons";

interface Props {
  tool: Tool;
  /** The colour and width the current tool will use; null for the select tool. */
  style: ToolStyle | null;
  /** Whether the current tool has a line width to choose. */
  hasWidth: boolean;
  canUndo: boolean;
  canRedo: boolean;
  dirty: boolean;
  onTool(tool: Tool): void;
  onStyle(style: ToolStyle): void;
  onUndo(): void;
  onRedo(): void;
  onSave(): void;
  /** Opens the signature pad. */
  onSign(): void;
}

type ToolItem = { tool: Tool; title: string; icon: ReactNode };

const TOOLS: ToolItem[] = [
  { tool: "select", title: "Select text and annotations (Esc)", icon: <IconCursor /> },
  { tool: "highlight", title: "Highlight text", icon: <IconHighlight /> },
  { tool: "underline", title: "Underline text", icon: <IconUnderline /> },
  { tool: "strikeout", title: "Strike through text", icon: <IconStrike /> },
  { tool: "note", title: "Add a note", icon: <IconNote /> },
  { tool: "text", title: "Type text onto the page", icon: <IconText /> },
  { tool: "pen", title: "Draw freehand", icon: <IconPen /> },
];

/** Tools of one kind share a button: it uses the one picked last, and a small arrow
 *  beside it opens the others. */
const GROUPS: { name: string; title: string; tools: ToolItem[] }[] = [
  {
    name: "lines",
    title: "Lines",
    tools: [
      { tool: "line", title: "Draw a line", icon: <IconLine /> },
      { tool: "arrow", title: "Draw an arrow", icon: <IconArrow /> },
      { tool: "doubleArrow", title: "Draw a two-way arrow", icon: <IconDoubleArrow /> },
      { tool: "dashed", title: "Draw a dashed line", icon: <IconDashed /> },
    ],
  },
  {
    name: "shapes",
    title: "Shapes",
    tools: [
      { tool: "rectangle", title: "Draw a rectangle", icon: <IconRect /> },
      { tool: "ellipse", title: "Draw an ellipse", icon: <IconEllipse /> },
      { tool: "triangle", title: "Draw a triangle", icon: <IconTriangle /> },
      { tool: "diamond", title: "Draw a diamond", icon: <IconDiamond /> },
      { tool: "pentagon", title: "Draw a pentagon", icon: <IconPentagon /> },
      { tool: "hexagon", title: "Draw a hexagon", icon: <IconHexagon /> },
      { tool: "star", title: "Draw a star", icon: <IconStar /> },
    ],
  },
];

const pick = (...names: Tool[]): (ToolItem & { label: string })[] =>
  names.map((name) => {
    const item = TOOLS.find((t) => t.tool === name)!;
    return { ...item, label: LABELS[name] ?? item.title };
  });

const LABELS: Partial<Record<Tool, string>> = {
  select: "Select",
  highlight: "Highlight",
  underline: "Underline",
  strikeout: "Strike through",
  note: "Sticky note",
  text: "Text box",
  pen: "Freehand pen",
};

/** The same tools, sorted under headings, for the menu a narrow window folds them into. */
const SECTIONS: { title: string; grid?: boolean; tools: (ToolItem & { label: string })[] }[] = [
  { title: "Pointer", tools: pick("select") },
  { title: "Mark text", tools: pick("highlight", "underline", "strikeout") },
  { title: "Write", tools: pick("note", "text") },
  { title: "Draw", tools: pick("pen") },
  ...GROUPS.map((g) => ({ title: g.title, grid: true, tools: g.tools.map((t) => ({ ...t, label: t.title })) })),
  { title: "Sign", tools: [{ tool: "sign" as Tool, title: "Sign: draw your signature and place it", label: "Signature", icon: <IconSign /> }] },
];

function ToolGroup({ group, tool, onTool }: { group: (typeof GROUPS)[number]; tool: Tool; onTool(tool: Tool): void }) {
  const [open, setOpen] = useState(false);
  const [last, setLast] = useState<Tool>(group.tools[0]!.tool);
  const box = useRef<HTMLDivElement>(null);
  const inGroup = group.tools.some((t) => t.tool === tool);
  useEffect(() => {
    if (inGroup) setLast(tool);
  }, [inGroup, tool]);
  useEffect(() => {
    if (!open) return;
    const onDown = (event: PointerEvent) => {
      if (!box.current?.contains(event.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", onDown, true);
    return () => window.removeEventListener("pointerdown", onDown, true);
  }, [open]);
  const shown = group.tools.find((t) => t.tool === (inGroup ? tool : last)) ?? group.tools[0]!;
  return (
    <div className={inGroup ? "tool-group active" : "tool-group"} ref={box}>
      {/* One button: it takes up the tool picked last and opens the list of the others.
          The small triangle in its corner says there is more inside. */}
      <button
        className={inGroup ? "tool active group-main" : "tool group-main"}
        data-tool={shown.tool}
        data-group={group.name}
        aria-pressed={inGroup}
        aria-expanded={open}
        aria-haspopup="menu"
        title={`${group.title}: ${shown.title.toLowerCase()}. Click for the others`}
        onClick={() => {
          onTool(shown.tool);
          setOpen((o) => !o);
        }}
      >
        {shown.icon}
        <span className="group-corner" aria-hidden="true" />
      </button>
      {open && (
        <div className="tools-popover group-popover" role="menu">
          {group.tools.map((t) => (
            <button
              key={t.tool}
              role="menuitem"
              className={tool === t.tool ? "menu-tool active" : "menu-tool"}
              data-group-tool={t.tool}
              onClick={() => {
                if (tool !== t.tool) onTool(t.tool);
                setLast(t.tool);
                setOpen(false);
              }}
            >
              {t.icon}
              <span>{t.title.replace(/^Draw an? /, "").replace(/^./, (c) => c.toUpperCase())}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export function AnnotationTools(props: Props) {
  const { tool, style } = props;
  const [open, setOpen] = useState(false);
  const menu = useRef<HTMLDivElement>(null);
  /** The list of tools, shown as a drop-down when the window is too narrow for a row. */
  const [toolsOpen, setToolsOpen] = useState(false);
  const toolsMenu = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!toolsOpen) return;
    const onDown = (event: PointerEvent) => {
      if (!toolsMenu.current?.contains(event.target as Node)) setToolsOpen(false);
    };
    window.addEventListener("pointerdown", onDown, true);
    return () => window.removeEventListener("pointerdown", onDown, true);
  }, [toolsOpen]);

  // Close the colour menu when clicking anywhere else.
  useEffect(() => {
    if (!open) return;
    const onDown = (event: PointerEvent) => {
      if (!menu.current?.contains(event.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", onDown, true);
    return () => window.removeEventListener("pointerdown", onDown, true);
  }, [open]);

  return (
    <div className="annot-tools" role="toolbar" aria-label="Annotation tools">
      <div className="tools-inline">
        {TOOLS.map((t) => (
          <button
            key={t.tool}
            className={tool === t.tool ? "tool active" : "tool"}
            data-tool={t.tool}
            aria-pressed={tool === t.tool}
            title={t.title}
            onClick={() => props.onTool(t.tool)}
          >
            {t.icon}
          </button>
        ))}
        {GROUPS.map((g) => (
          <ToolGroup key={g.name} group={g} tool={tool} onTool={props.onTool} />
        ))}
        <button className={tool === "sign" ? "tool active sign-button" : "tool sign-button"} title="Sign: draw your signature and place it" onClick={props.onSign}>
          <IconSign />
        </button>
      </div>
      <div className="tools-menu" ref={toolsMenu}>
        {/* Its own icon, whatever tool is in use: this is the whole box of tools. */}
        <button
          className={toolsOpen || tool !== "select" ? "tool tools-menu-button active" : "tool tools-menu-button"}
          title="Tools for marking up the page"
          aria-expanded={toolsOpen}
          aria-haspopup="menu"
          onClick={() => setToolsOpen((o) => !o)}
        >
          <IconTools />
          <IconCaret />
        </button>
        {toolsOpen && (
          <div className="tools-popover sorted" role="menu">
            {SECTIONS.map((section) => (
              <div className="menu-section" key={section.title} role="group" aria-label={section.title}>
                <div className="menu-heading">{section.title}</div>
                <div className={section.grid ? "menu-grid" : "menu-rows"}>
                  {section.tools.map((t) => (
                    <button
                      key={t.tool}
                      role="menuitem"
                      className={tool === t.tool ? "menu-tool active" : "menu-tool"}
                      data-menu-tool={t.tool}
                      title={t.title.replace(/ \(.*\)$/, "")}
                      onClick={() => {
                        if (t.tool === "sign") props.onSign();
                        else props.onTool(t.tool);
                        setToolsOpen(false);
                      }}
                    >
                      {t.icon}
                      {!section.grid && <span>{t.label}</span>}
                    </button>
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
      <div className="style-menu" ref={menu}>
        <button className="tool style-button" disabled={!style} title="Colour and thickness" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          <span className="swatch" style={{ background: style?.color ?? "transparent" }} />
        </button>
        {open && style && (
          <div className="style-popover">
            <div className="swatches">
              {COLORS.map((c) => (
                <button
                  key={c.value}
                  className={c.value === style.color ? "swatch-button current" : "swatch-button"}
                  title={c.name}
                  aria-label={c.name}
                  onClick={() => {
                    props.onStyle({ ...style, color: c.value });
                    setOpen(false);
                  }}
                >
                  <span className="swatch" style={{ background: c.value }} />
                </button>
              ))}
            </div>
            {props.hasWidth && (
              <div className="widths">
                {WIDTHS.map((w) => (
                  <button
                    key={w}
                    className={w === style.width ? "width-button current" : "width-button"}
                    title={`${w} pt`}
                    aria-label={`Thickness ${w} points`}
                    onClick={() => props.onStyle({ ...style, width: w })}
                  >
                    <span style={{ height: Math.max(1, w), background: "currentColor" }} />
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
      <div className="tool-sep" />
      <button className="tool undo-button" onClick={props.onUndo} disabled={!props.canUndo} title="Undo (Ctrl+Z)">
        <IconUndo />
      </button>
      <button className="tool redo-button" onClick={props.onRedo} disabled={!props.canRedo} title="Redo (Ctrl+Y)">
        <IconRedo />
      </button>
      <button className={props.dirty ? "tool save-button unsaved" : "tool save-button"} onClick={props.onSave} disabled={!props.dirty} title="Save (Ctrl+S)">
        <IconSave />
      </button>
    </div>
  );
}
