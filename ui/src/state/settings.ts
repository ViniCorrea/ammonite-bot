// Preferências da interface: perfis de conexão, movimento reduzido, idioma e a navegação atual.
// Perfis, movimento, idioma e larguras de painel vão para o armazenamento do navegador; o resto vale por sessão.
import { create } from "zustand";
import { loadProfiles, normalizeUrl, saveProfiles, type Profile } from "@/connection/profiles";
import { DEFAULT_LANGUAGE, LANGUAGES, type Language } from "@/i18n/types";

export type Workspace = "fleet" | "planner" | "activity" | "health" | "economy" | "history" | "settings";
export type DetailTab = "overview" | "decisions";
export type ReducedMotion = "system" | "on" | "off";

export type NotificationPrefs = {
  enabled: boolean;
  characterStopped: boolean;
  restartBurst: boolean;
  achievementEarned: boolean;
  pinnedStuck: boolean;
  connectionLost: boolean;
};

export const DEFAULT_NOTIFICATION_PREFS: NotificationPrefs = {
  enabled: true,
  characterStopped: true,
  restartBurst: true,
  achievementEarned: true,
  pinnedStuck: true,
  connectionLost: true,
};

export const WORKSPACE_LABEL: Record<Workspace, string> = {
  fleet: "Fleet",
  planner: "Planner",
  activity: "Activity",
  health: "Health",
  economy: "Economy",
  history: "History",
  settings: "Settings",
};

export type SettingsStore = {
  profiles: Profile[];
  activeId: string;
  reducedMotion: ReducedMotion;
  language: Language;
  notifications: NotificationPrefs;
  /** Instalar atualizações do app na abertura. Persistida. */
  autoUpdate: boolean;
  workspace: Workspace;
  focusedCharacter: string | null;
  /** Sobe a cada pedido de foco num personagem, mesmo repetido: "Show Ayla" com a Ayla já em foco
   *  ainda precisa levar o foco do teclado ao cartão. */
  focusRequest: number;
  paletteOpen: boolean;
  /** Personagem com a tela de detalhe aberta; `null` = nenhuma. Vale por sessão. */
  detailCharacter: string | null;
  /** Largura (%) de cada painel redimensionável, por id. Persistida. */
  splitSizes: Record<string, number>;
  /** Aba da tela de detalhe; vale por sessão. */
  detailTab: DetailTab;
  openCharacter(name: string | null): void;
  setDetailTab(tab: DetailTab): void;
  setSplitSize(id: string, pct: number): void;
  saveProfile(p: Profile): void;
  removeProfile(id: string): void;
  setActive(id: string): void;
  setReducedMotion(v: ReducedMotion): void;
  setLanguage(v: Language): void;
  setNotificationPref(key: keyof NotificationPrefs, value: boolean): void;
  setAutoUpdate(v: boolean): void;
  go(w: Workspace): void;
  focusCharacter(name: string | null): void;
  setPaletteOpen(v: boolean): void;
};

type KeyValue = Pick<Storage, "getItem" | "setItem">;
type SavedPrefs = {
  reducedMotion: ReducedMotion;
  language: Language;
  splitSizes: Record<string, number>;
  notifications: NotificationPrefs;
  autoUpdate: boolean;
};

const PREFS_KEY = "ammonite.prefs";
const MOTION: readonly ReducedMotion[] = ["system", "on", "off"];

const defaultPrefs = (): SavedPrefs => ({
  reducedMotion: "system",
  language: DEFAULT_LANGUAGE,
  splitSizes: {},
  notifications: { ...DEFAULT_NOTIFICATION_PREFS },
  autoUpdate: true,
});
const isPct = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v >= 0 && v <= 100;

/** Só entradas que são porcentagens de verdade: um valor editado à mão não quebra o layout. */
function validSizes(raw: unknown): Record<string, number> {
  if (typeof raw !== "object" || raw === null) return {};
  return Object.fromEntries(Object.entries(raw).filter((e): e is [string, number] => isPct(e[1])));
}

/** Mantém o padrão `true` para qualquer chave ausente ou corrompida no armazenamento. */
function validNotifications(raw: unknown): NotificationPrefs {
  const out: NotificationPrefs = { ...DEFAULT_NOTIFICATION_PREFS };
  if (typeof raw !== "object" || raw === null) return out;
  const obj = raw as Record<string, unknown>;
  for (const key of Object.keys(out) as (keyof NotificationPrefs)[]) {
    if (typeof obj[key] === "boolean") out[key] = obj[key];
  }
  return out;
}

function loadPrefs(storage: KeyValue): SavedPrefs {
  try {
    const raw = storage.getItem(PREFS_KEY);
    if (raw === null) return defaultPrefs();
    const parsed = JSON.parse(raw) as {
      reducedMotion?: unknown;
      language?: unknown;
      splitSizes?: unknown;
      notifications?: unknown;
      autoUpdate?: unknown;
    };
    const reducedMotion = MOTION.includes(parsed.reducedMotion as ReducedMotion)
      ? (parsed.reducedMotion as ReducedMotion)
      : "system";
    const language = LANGUAGES.includes(parsed.language as Language) ? (parsed.language as Language) : DEFAULT_LANGUAGE;
    return {
      reducedMotion,
      language,
      splitSizes: validSizes(parsed.splitSizes),
      notifications: validNotifications(parsed.notifications),
      autoUpdate: typeof parsed.autoUpdate === "boolean" ? parsed.autoUpdate : true,
    };
  } catch {
    return defaultPrefs();
  }
}

function savePrefs(storage: KeyValue, prefs: SavedPrefs) {
  try {
    storage.setItem(PREFS_KEY, JSON.stringify(prefs));
  } catch {
    // Sem onde guardar; vale só nesta sessão.
  }
}

/** Nome em branco vira o host do endereço, para a lista nunca ter uma linha sem nome. */
const nameOr = (name: string, url: string) => name.trim() || new URL(url).host;

/**
 * Loja nova lendo de `storage`. Separada do `useSettings` para os testes poderem "recarregar".
 * A gravação acontece nas ações, não num `subscribe`: assim um `setState` direto (o modo demo
 * forçando movimento reduzido) não vira preferência salva.
 */
export function createSettings(storage: KeyValue) {
  const { profiles, activeId } = loadProfiles(storage);
  const prefs = loadPrefs(storage);
  return create<SettingsStore>()((set, get) => {
    const persistProfiles = () => {
      const s = get();
      saveProfiles(storage, { profiles: s.profiles, activeId: s.activeId });
    };
    const persistPrefs = () => {
      const s = get();
      savePrefs(storage, {
        reducedMotion: s.reducedMotion,
        language: s.language,
        splitSizes: s.splitSizes,
        notifications: s.notifications,
        autoUpdate: s.autoUpdate,
      });
    };
    return {
      profiles,
      activeId,
      reducedMotion: prefs.reducedMotion,
      language: prefs.language,
      notifications: prefs.notifications,
      autoUpdate: prefs.autoUpdate,
      workspace: "fleet",
      focusedCharacter: null,
      focusRequest: 0,
      paletteOpen: false,
      detailCharacter: null,
    detailTab: "overview",
      splitSizes: prefs.splitSizes,
      // Abrir um detalhe leva junto para a Frota, onde ele aparece.
      setDetailTab: (detailTab) => set({ detailTab }),
      openCharacter: (detailCharacter) => set(detailCharacter === null ? { detailCharacter } : { detailCharacter, workspace: "fleet" }),
      setSplitSize(id, pct) {
        if (!Number.isFinite(pct)) return;
        set((s) => ({ splitSizes: { ...s.splitSizes, [id]: Math.min(100, Math.max(0, pct)) } }));
        // PERF: grava no armazenamento (síncrono) a cada chamada; arrastando um divisor isso é
        // uma escrita por movimento. São poucos bytes; se engasgar, gravar só ao soltar.
        persistPrefs();
      },
      saveProfile(p) {
        // A tela já valida; isto é a última barreira para nunca guardar um endereço inutilizável.
        const url = normalizeUrl(p.url);
        if (url === null || p.id === "") return;
        const clean: Profile = { id: p.id, name: nameOr(p.name, url), url, token: p.token };
        set((s) => {
          const at = s.profiles.findIndex((q) => q.id === p.id);
          // PERF: copia a lista a cada gravação; são poucos perfis e a ação é rara.
          const next = at === -1 ? [...s.profiles, clean] : s.profiles.map((q, i) => (i === at ? clean : q));
          return { profiles: next };
        });
        persistProfiles();
      },
      removeProfile(id) {
        const s = get();
        if (s.profiles.length <= 1 || !s.profiles.some((p) => p.id === id)) return;
        const next = s.profiles.filter((p) => p.id !== id);
        // Apagar o perfil ativo troca de bot: o personagem em foco era do outro.
        set(
          s.activeId === id
            ? { profiles: next, activeId: next[0].id, focusedCharacter: null, detailCharacter: null }
            : { profiles: next },
        );
        persistProfiles();
      },
      setActive(id) {
        if (id === get().activeId || !get().profiles.some((p) => p.id === id)) return;
        // Outro bot, outros personagens: o foco antigo não vale mais.
        set({ activeId: id, focusedCharacter: null, detailCharacter: null });
        persistProfiles();
      },
      setReducedMotion(reducedMotion) {
        set({ reducedMotion });
        persistPrefs();
      },
      setLanguage(language) {
        set({ language });
        persistPrefs();
      },
      setNotificationPref(key, value) {
        set((s) => ({ notifications: { ...s.notifications, [key]: value } }));
        persistPrefs();
      },
      setAutoUpdate(autoUpdate) {
        set({ autoUpdate });
        persistPrefs();
      },
      go: (workspace) => set({ workspace, detailCharacter: null }),
      focusCharacter: (focusedCharacter) => set((s) => ({ focusedCharacter, focusRequest: s.focusRequest + 1 })),
      setPaletteOpen: (paletteOpen) => set({ paletteOpen }),
    };
  });
}

/** Memória no lugar do localStorage quando o navegador o bloqueia (o acesso em si pode lançar). */
function browserStorage(): KeyValue {
  try {
    if (typeof localStorage !== "undefined") return localStorage;
  } catch {
    // Cai na memória abaixo.
  }
  const m = new Map<string, string>();
  return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => void m.set(k, v) };
}

export const useSettings = createSettings(browserStorage());

/** Perfil ativo; o primeiro se o id sumiu (nunca acontece pelas ações, mas o estado é público). */
export const activeProfile = (s: SettingsStore): Profile => s.profiles.find((p) => p.id === s.activeId) ?? s.profiles[0];
