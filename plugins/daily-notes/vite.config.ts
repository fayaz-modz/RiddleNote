import { copyFileSync, existsSync } from "node:fs";
import { resolve } from "node:path";

export default {
  plugins: [
    {
      name: "copy-assets",
      closeBundle() {
        const mSrc = resolve(__dirname, "manifest.json");
        const mDst = resolve(__dirname, "dist/manifest.json");
        if (existsSync(mSrc)) copyFileSync(mSrc, mDst);
        const cSrc = resolve(__dirname, "src/styles.css");
        const cDst = resolve(__dirname, "dist/styles.css");
        if (existsSync(cSrc)) copyFileSync(cSrc, cDst);
      },
    },
  ],
  build: {
    outDir: "dist",
    emptyOutDir: true,
    lib: {
      entry: resolve(__dirname, "src/index.ts"),
      formats: ["es"],
      fileName: () => "main.js",
    },
    rollupOptions: {
      output: {
        inlineDynamicImports: true,
      },
    },
  },
};
