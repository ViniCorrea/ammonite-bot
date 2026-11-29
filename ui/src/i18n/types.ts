// Idiomas suportados pela interface. Separado de `messages.ts` para evitar ciclos de importação
// entre a loja de preferências, os helpers puros e os dicionários.

export type Language = "pt-BR" | "en";

export const LANGUAGES: readonly Language[] = ["pt-BR", "en"];

export const DEFAULT_LANGUAGE: Language = "pt-BR";

export const LANGUAGE_NAME: Record<Language, string> = {
  "pt-BR": "Português (Brasil)",
  en: "English",
};
