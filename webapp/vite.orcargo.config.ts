import { appendFileSync, readFileSync } from "node:fs";
import path from "node:path";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin, searchForWorkspaceRoot } from "vite";

const page = path.resolve(import.meta.dirname, "page");
const inter = path.resolve(import.meta.dirname, "node_modules/@fontsource-variable/inter");

/**
 * The font comes in through the stylesheet, which the list of licences does not read: its licence is added to
 * that list here, so that the program serves the notice of everything it holds.
 */
const fontLicence = (): Plugin => ({
  name: "orcargo-font-licence",
  apply: "build",
  closeBundle() {
    const { version } = JSON.parse(readFileSync(path.join(inter, "package.json"), "utf8"));
    const text = readFileSync(path.join(inter, "LICENSE"), "utf8").trim();
    appendFileSync(
      path.join(page, "licenses.md"),
      `\n## @fontsource-variable/inter - ${version} (OFL-1.1)\n\nThe file app.woff2: Inter, Latin letters.\n\n${text}\n`,
    );
  },
});

// The page inside the `orcargo` program: four files with fixed names (the last is its font), which Rust reads in when it is compiled
// (src/http/). They are committed, so building the program needs no Node. No service worker: the page is only
// worth something while the program behind it answers.
export default defineConfig({
  root: path.resolve(import.meta.dirname, "src/orcargo"),
  base: "./",
  css: { postcss: import.meta.dirname },
  resolve: { alias: { "@": path.resolve(import.meta.dirname, "src") } },
  plugins: [react(), fontLicence()],
  build: {
    outDir: page,
    emptyOutDir: true,
    modulePreload: false,
    cssCodeSplit: false,
    license: { fileName: "licenses.md" },
    rolldownOptions: {
      output: {
        codeSplitting: false,
        entryFileNames: "app.js",
        assetFileNames: "app[extname]",
      },
    },
  },
  server: {
    fs: {
      allow: [
        searchForWorkspaceRoot(import.meta.dirname),
        path.resolve(import.meta.dirname, "../assets/logo"),
      ],
    },
    proxy: { "/api": "http://127.0.0.1:7410" },
  },
});
