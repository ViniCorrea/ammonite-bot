import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./index.css";

// PERF: bundle único, sem divisão de código; é servido da própria máquina, então lazy loading
// só compensa quando telas pesadas (gráficos) entrarem.
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
