import { defineConfig } from "vite";

export default defineConfig({
  clearScreen: false,
  // the app's content policy allows fonts and pictures from itself only, not inlined as data:
  build: { assetsInlineLimit: 0, chunkSizeWarningLimit: 700 },
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
