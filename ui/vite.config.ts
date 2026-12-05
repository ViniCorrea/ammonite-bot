import { fileURLToPath } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) },
  },
  // O bot só aceita origens na porta 5173; strictPort falha em vez de trocar de porta.
  // PERF: separa `recharts` (e dependências d3/victory) no chunk "charts" para manter o bundle
  // principal bem abaixo de `chunkSizeWarningLimit`. O restante continua junto porque a UI roda
  // localmente; o limite de 850 kB (a tela de Decisões passou de 800) ainda avisa se o bundle principal der um salto inesperado.
  build: {
    chunkSizeWarningLimit: 850,
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: "charts",
              test: /[\\/]node_modules[\\/](recharts|victory-vendor|d3-)/,
            },
          ],
        },
      },
    },
  },
  server: { host: "127.0.0.1", port: 5173, strictPort: true },
  test: {
    // `scripts/*.test.mjs` usa o `node:test`, rodado à parte.
    include: ["src/**/*.test.{ts,tsx}"],
    environment: "jsdom",
    globals: true,
    setupFiles: ["src/test/setup.ts"],
  },
});
