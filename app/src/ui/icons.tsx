// A small set of line icons, drawn inline so the app ships no icon font.
import type { ReactNode } from "react";

function Icon({ children }: { children: ReactNode }) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {children}
    </svg>
  );
}

export const IconSidebar = () => (
  <Icon>
    <rect x="3" y="4" width="18" height="16" rx="2" />
    <path d="M9 4v16" />
  </Icon>
);
export const IconOpen = () => (
  <Icon>
    <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
  </Icon>
);
export const IconUp = () => (
  <Icon>
    <path d="M6 15l6-6 6 6" />
  </Icon>
);
export const IconDown = () => (
  <Icon>
    <path d="M6 9l6 6 6-6" />
  </Icon>
);
export const IconMinus = () => (
  <Icon>
    <path d="M5 12h14" />
  </Icon>
);
export const IconPlus = () => (
  <Icon>
    <path d="M12 5v14M5 12h14" />
  </Icon>
);
export const IconSearch = () => (
  <Icon>
    <circle cx="11" cy="11" r="7" />
    <path d="M20 20l-3.5-3.5" />
  </Icon>
);
export const IconClose = () => (
  <Icon>
    <path d="M6 6l12 12M18 6L6 18" />
  </Icon>
);
export const IconPrint = () => (
  <Icon>
    <path d="M7 9V4h10v5" />
    <rect x="4" y="9" width="16" height="8" rx="2" />
    <path d="M7 14h10v6H7z" />
  </Icon>
);
export const IconChevron = ({ open }: { open: boolean }) => (
  <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={open ? "M6 9l6 6 6-6" : "M9 6l6 6-6 6"} />
  </svg>
);

export const IconCursor = () => (
  <Icon>
    <path d="M6 4l11 7.5-4.8 1.2L15 18l-2.2 1-2.8-5.3L6.5 17z" />
  </Icon>
);
export const IconHighlight = () => (
  <Icon>
    <path d="M14.5 4.5l5 5L11 18H6v-5z" />
    <path d="M4 21h16" />
  </Icon>
);
export const IconUnderline = () => (
  <Icon>
    <path d="M7 4v7a5 5 0 0 0 10 0V4M5 20h14" />
  </Icon>
);
export const IconStrike = () => (
  <Icon>
    <path d="M16.5 7.5C16 5.5 14.3 4.5 12 4.5c-2.6 0-4.5 1.3-4.5 3.5 0 1.6 1 2.5 2.5 3.200M7 16.500c.6 2 2.4 3 5 3 2.8 0 4.8-1.4 4.8-3.7 0-.8-.2-1.4-.6-1.900M4 12h16" />
  </Icon>
);
export const IconNote = () => (
  <Icon>
    <path d="M5 5h14v10l-4 4H5z" />
    <path d="M15 19v-4h4M8 9h8M8 12.500h5" />
  </Icon>
);
export const IconPen = () => (
  <Icon>
    <path d="M4 20l1.2-4.500L16.5 4.200a1.7 1.7 0 0 1 2.4 0l.9.900a1.7 1.7 0 0 1 0 2.400L8.5 18.800z" />
    <path d="M14.5 6.200l3.3 3.3" />
  </Icon>
);
export const IconLine = () => (
  <Icon>
    <path d="M5 19L19 5" />
  </Icon>
);
export const IconArrow = () => (
  <Icon>
    <path d="M5 19L19 5M10 5h9v9" />
  </Icon>
);
export const IconRect = () => (
  <Icon>
    <rect x="4" y="6" width="16" height="12" rx="1" />
  </Icon>
);
export const IconEllipse = () => (
  <Icon>
    <ellipse cx="12" cy="12" rx="8.5" ry="6" />
  </Icon>
);
export const IconUndo = () => (
  <Icon>
    <path d="M8 6L4 10l4 4" />
    <path d="M4 10h10a5 5 0 0 1 0 10h-3" />
  </Icon>
);
export const IconRedo = () => (
  <Icon>
    <path d="M16 6l4 4-4 4" />
    <path d="M20 10H10a5 5 0 0 0 0 10h3" />
  </Icon>
);
export const IconSave = () => (
  <Icon>
    <path d="M5 4h11l3 3v13H5z" />
    <path d="M8 4v5h7V4M8 20v-6h8v6" />
  </Icon>
);
export const IconTrash = () => (
  <Icon>
    <path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6" />
  </Icon>
);
export const IconRotateLeft = () => (
  <Icon>
    <path d="M4 5v5h5" />
    <path d="M4.6 10A8 8 0 1 1 6 17" />
  </Icon>
);
export const IconRotateRight = () => (
  <Icon>
    <path d="M20 5v5h-5" />
    <path d="M19.4 10A8 8 0 1 0 18 17" />
  </Icon>
);
export const IconExtract = () => (
  <Icon>
    <path d="M13 4H6v16h12V9z" />
    <path d="M13 4v5h5M12 18v-6M9.5 14.5L12 12l2.500 2.500" />
  </Icon>
);
export const IconInsert = () => (
  <Icon>
    <path d="M13 4H6v16h12V9z" />
    <path d="M13 4v5h5M12 12v6M9 15h6" />
  </Icon>
);
export const IconSign = () => (
  <Icon>
    <path d="M3 17c2.500-6 4.500-9 6-9 2 0 0 7 1.500 7 1.200 0 2-3 3.200-3 1 0 .8 2.500 2 2.500.8 0 1.500-.7 2.300-1.500" />
    <path d="M3 21h18" />
  </Icon>
);
export const IconWord = () => (
  <Icon>
    <path d="M13 3H6v18h12V8z" />
    <path d="M13 3v5h5M8.500 12l1.200 5 2.300-4 2.300 4 1.200-5" />
  </Icon>
);
export const IconReadText = () => (
  <Icon>
    <path d="M4 8V5h3M17 5h3v3M20 16v3h-3M7 19H4v-3M8 10h8M8 14h5" />
  </Icon>
);
export const IconBlackOut = () => (
  <Icon>
    <path d="M4 6h16M4 18h9" />
    <path d="M4 10h16v4H4z" fill="currentColor" />
  </Icon>
);
export const IconEdit = () => (
  <Icon>
    <path d="M4 20h4L19 9l-4-4L4 16zM13.500 6.500l4 4" />
  </Icon>
);
export const IconText = () => (
  <Icon>
    <path d="M5 6V4h14v2M12 4v16M9 20h6" />
  </Icon>
);
export const IconLock = ({ open }: { open?: boolean }) => (
  <Icon>
    <path d="M6 11h12v9H6z" />
    <path d={open ? "M9 11V7a3 3 0 0 1 6 0" : "M9 11V7a3 3 0 0 1 6 0v4"} />
  </Icon>
);
export const IconCaret = () => (
  <svg className="caret" width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="M1.5 3l2.500 2.500 2.500-2.500" />
  </svg>
);
export const IconBookmark = () => (
  <Icon>
    <path d="M7 4h10v16l-5-4-5 4z" />
  </Icon>
);
export const IconMore = () => (
  <Icon>
    <path d="M6 12h.010M12 12h.010M18 12h.010" strokeWidth="2.600" />
  </Icon>
);
export const IconHome = () => (
  <Icon>
    <path d="M4 11l8-7 8 7M6 10v9h4v-5h4v5h4v-9" />
  </Icon>
);

export const IconDoubleArrow = () => (
  <Icon>
    <path d="M5 19L19 5M12 5h7v7M5 12v7h7" />
  </Icon>
);
export const IconDashed = () => (
  <Icon>
    <path d="M5 19l3-3M10.500 13.500l3-3M16 8l3-3" />
  </Icon>
);
export const IconTriangle = () => (
  <Icon>
    <path d="M12 5l8 14H4z" />
  </Icon>
);
export const IconDiamond = () => (
  <Icon>
    <path d="M12 4l8 8-8 8-8-8z" />
  </Icon>
);
export const IconPentagon = () => (
  <Icon>
    <path d="M12 4l8.500 6.200-3.200 9.800H6.700L3.500 10.200z" />
  </Icon>
);
export const IconHexagon = () => (
  <Icon>
    <path d="M7.500 4.500h9L21 12l-4.500 7.500h-9L3 12z" />
  </Icon>
);
export const IconStar = () => (
  <Icon>
    <path d="M12 3.500l2.600 5.400 5.900.800-4.300 4.100 1.100 5.900L12 16.900l-5.300 2.800 1.100-5.900-4.300-4.100 5.900-.800z" />
  </Icon>
);

/** A pencil crossed with a ruler: the whole box of marking tools. */
export const IconTools = () => (
  <Icon>
    <path d="M4 20l1-4L16 5l3 3L8 19z" />
    <path d="M14 7l3 3" />
    <path d="M5 4l15 15M8.500 7.500l1.500-1.500M11.500 10.500l1.500-1.500" opacity="0.55" />
  </Icon>
);
