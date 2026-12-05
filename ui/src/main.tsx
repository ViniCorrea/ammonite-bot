import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./index.css";

const params = new URLSearchParams(window.location.search);
// `import.meta.env.DEV` é a constante `false` no build: o ramo e o import dinâmico somem dele.
const demo = import.meta.env.DEV && params.has("demo");
if (import.meta.env.DEV && demo) {
  const { startDemo } = await import("./demo/boot");
  startDemo(params.has("still"), params.get("conn"), params.get("ws"), params.has("palette"), params.get("bot"), params.get("tab"), params.has("away"));
}

// PERF: bundle único, sem divisão de código; é servido da própria máquina, então lazy loading
// só compensa quando telas pesadas (gráficos) entrarem.
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App demo={demo} />
  </StrictMode>,
);
