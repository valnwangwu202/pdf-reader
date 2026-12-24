// Small things remembered between runs: recent files and where you were in each.
import type { FitMode } from "./layout";

export interface SavedPosition {
  page: number;
  offset: number;
  zoom: number;
  fit: FitMode;
}

const RECENT_KEY = "recent-files";
const POSITIONS_KEY = "positions";
const MAX_RECENT = 12;
const MAX_POSITIONS = 200;

function read<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}

function write(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Storage full or unavailable: remembering is a nicety, not a requirement.
  }
}

export function recentFiles(): string[] {
  const list = read<unknown>(RECENT_KEY, []);
  return Array.isArray(list) ? list.filter((p): p is string => typeof p === "string") : [];
}

export function addRecentFile(path: string): string[] {
  const list = [path, ...recentFiles().filter((p) => p !== path)].slice(0, MAX_RECENT);
  write(RECENT_KEY, list);
  return list;
}

export function removeRecentFile(path: string): string[] {
  const list = recentFiles().filter((p) => p !== path);
  write(RECENT_KEY, list);
  return list;
}

export function savedPosition(path: string): SavedPosition | undefined {
  const all = read<Record<string, SavedPosition>>(POSITIONS_KEY, {});
  const p = all[path];
  if (!p || typeof p.page !== "number" || typeof p.zoom !== "number") return undefined;
  return p;
}

export function savePosition(path: string, position: SavedPosition): void {
  const all = read<Record<string, SavedPosition>>(POSITIONS_KEY, {});
  delete all[path];
  all[path] = position;
  const keys = Object.keys(all);
  for (const key of keys.slice(0, Math.max(0, keys.length - MAX_POSITIONS))) delete all[key];
  write(POSITIONS_KEY, all);
}

export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

export function folderName(path: string): string {
  const parts = path.split(/[\\/]/);
  parts.pop();
  return parts.join(path.includes("\\") ? "\\" : "/");
}
