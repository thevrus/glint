import { defineConfig } from "vite";

export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: "127.0.0.1" },
  build: {
    target: "safari15",
    minify: "esbuild",
    sourcemap: false,
    cssMinify: true,
    // Two pages: the main window, and the window that offers a new version.
    rollupOptions: { input: { main: "index.html", update: "update.html" } },
  },
});
