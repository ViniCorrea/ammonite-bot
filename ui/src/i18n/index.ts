// Ponto único de entrada de idioma para a UI: tipos, dicionários, tradutor do bot e hook React.
import { useSettings } from "@/state/settings";
import { messages, type Messages } from "./messages";
import type { Language } from "./types";

export { translateBot, translateRole } from "./bot";
export { MESSAGES, messages, stripAccents, type Messages } from "./messages";
export { DEFAULT_LANGUAGE, LANGUAGE_NAME, LANGUAGES, type Language } from "./types";

/** Assina só o idioma na loja de ajustes e devolve o dicionário correspondente. */
export function useI18n(): { lang: Language; t: Messages } {
  const lang = useSettings((s) => s.language);
  return { lang, t: messages(lang) };
}
