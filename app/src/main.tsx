import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./ui/App";
import "./styles.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

// The window never magnifies itself as a web page would: a pinch or Ctrl + wheel
// belongs to the document view, which zooms the pages and redraws them sharply, and
// Ctrl with + - 0 belongs to the app's own zoom shortcuts.
window.addEventListener(
  "wheel",
  (event) => {
    if (event.ctrlKey || event.metaKey) event.preventDefault();
  },
  { capture: true, passive: false },
);
window.addEventListener(
  "keydown",
  (event) => {
    if ((event.ctrlKey || event.metaKey) && ["+", "-", "=", "0", "_"].includes(event.key)) event.preventDefault();
  },
  { capture: true },
);
