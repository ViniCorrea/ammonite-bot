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
  // PERF: um bundle só (~530 kB, ~175 kB gzip) passa do aviso padrão de 500 kB. É servido da
  // própria máquina, então dividir em pedaços não muda nada que se sinta; o limite sobe em vez
  // de esconder o aviso de vez, para um salto de tamanho ainda aparecer.
  build: { chunkSizeWarningLimit: 800 },
  server: { host: "127.0.0.1", port: 5173, strictPort: true },
  test: {
    environment: "jsdom",
    globals: true,
    setupFiles: ["src/test/setup.ts"],
  },
});
