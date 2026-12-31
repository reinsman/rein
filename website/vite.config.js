import react from "@vitejs/plugin-react";
import tailwind from "@tailwindcss/vite";
import { fileURLToPath } from "node:url";
export default {
  base: "./",
  plugins: [react(), tailwind()],
  server: {
    fs: {
      allow: [".", fileURLToPath(new URL("../docs/images", import.meta.url))],
    },
  },
};
