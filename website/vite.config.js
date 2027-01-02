import react from "@vitejs/plugin-react";
import tailwind from "@tailwindcss/vite";
import { fileURLToPath } from "node:url";
export default {
  base: "./",
  resolve: { dedupe: ["react", "react-dom", "force-graph", "lucide-react"] },
  build: process.env.OFFLINE
    ? { rollupOptions: { output: { inlineDynamicImports: true } } }
    : {},
  plugins: [
    {
      name: "memory-actions",
      enforce: "pre",
      resolveId(id, importer) {
        if (id === "./shared" && importer?.endsWith("/MemoryGraph.tsx"))
          return fileURLToPath(new URL("./Action.jsx", import.meta.url));
      },
    },
    react(),
    tailwind(),
  ],
  server: {
    fs: {
      allow: [
        ".",
        fileURLToPath(new URL("../console/src/components", import.meta.url)),
        fileURLToPath(new URL("../console/public/providers", import.meta.url)),
        fileURLToPath(new URL("../console/public/icons", import.meta.url)),
        fileURLToPath(new URL("../docs/images", import.meta.url)),
      ],
    },
  },
};
