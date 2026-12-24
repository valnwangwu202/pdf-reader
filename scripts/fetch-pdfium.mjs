// Downloads the prebuilt PDFium library for this machine into vendor/pdfium/<platform>/.
// Usage: node scripts/fetch-pdfium.mjs [platform]   e.g. win-x64, linux-x64, mac-arm64
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// Pinned so every machine builds against the same engine. Bump deliberately.
const RELEASE = "chromium/8230";

const detected = {
  "win32-x64": "win-x64",
  "win32-arm64": "win-arm64",
  "linux-x64": "linux-x64",
  "linux-arm64": "linux-arm64",
  "darwin-x64": "mac-x64",
  "darwin-arm64": "mac-arm64",
}[`${process.platform}-${process.arch}`];

const platform = process.argv[2] ?? detected;
if (!platform) {
  console.error(`No prebuilt PDFium for ${process.platform}-${process.arch}`);
  process.exit(1);
}

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dest = join(root, "vendor", "pdfium", platform);
const marker = join(dest, ".release");
const libPath = platform.startsWith("win") ? join(dest, "bin", "pdfium.dll") : join(dest, "lib");

if (existsSync(marker) && existsSync(libPath)) {
  console.log(`PDFium ${RELEASE} already present in ${dest}`);
  process.exit(0);
}

const url = `https://github.com/bblanchon/pdfium-binaries/releases/download/${encodeURIComponent(RELEASE)}/pdfium-${platform}.tgz`;
console.log(`Downloading ${url}`);
const response = await fetch(url);
if (!response.ok) {
  console.error(`Download failed: ${response.status} ${response.statusText}`);
  process.exit(1);
}
rmSync(dest, { recursive: true, force: true });
mkdirSync(dest, { recursive: true });
const archive = join(dest, "pdfium.tgz");
writeFileSync(archive, Buffer.from(await response.arrayBuffer()));
// tar ships with Windows 10 and later, macOS and Linux.
execFileSync("tar", ["-xzf", "pdfium.tgz"], { cwd: dest, stdio: "inherit" });
rmSync(archive);
writeFileSync(marker, RELEASE + "\n");
console.log(`PDFium ${RELEASE} ready in ${dest}`);
