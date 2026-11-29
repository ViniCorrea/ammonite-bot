// Atalhos globais: Ctrl/Cmd+K abre e fecha a paleta; 1–4 e "," trocam de tela.
import { useEffect } from "react";
import { WORKSPACE_SHORTCUT } from "@/lib/commands";
import { useSettings, type Workspace } from "@/state/settings";

const BY_KEY = new Map(Object.entries(WORKSPACE_SHORTCUT).map(([w, key]) => [key, w as Workspace]));

/** Onde uma tecla solta já tem dono: campos de texto, menus e diálogos abertos. */
const OWNS_KEYS =
  'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="menu"], [role="dialog"]';

function onKeyDown(e: KeyboardEvent) {
  const s = useSettings.getState();
  // Sem Alt: em vários teclados AltGr chega como Ctrl+Alt e serve para digitar.
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") {
    // Sempre cancela o padrão (Ctrl+K é a busca do navegador), mesmo na repetição da tecla,
    // que não alterna para a paleta não piscar.
    e.preventDefault();
    if (!e.repeat) s.setPaletteOpen(!s.paletteOpen);
    return;
  }
  const workspace = BY_KEY.get(e.key);
  if (workspace === undefined || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
  if (s.paletteOpen || e.defaultPrevented) return;
  if (e.target instanceof Element && e.target.closest(OWNS_KEYS)) return;
  s.go(workspace);
}

export function useShortcuts(): void {
  // Um ouvinte só, lendo o estado na hora da tecla: não precisa reassinar quando algo muda.
  useEffect(() => {
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
