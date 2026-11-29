// Os comandos da paleta, como dados puros: a tela só desenha e chama `run`.
import type { Profile } from "@/connection/profiles";
import { WORKSPACE_LABEL, type SettingsStore, type Workspace } from "@/state/settings";

export type PaletteCommand = {
  id: string;
  group: "Go to" | "Characters" | "Connection" | "View";
  label: string;
  shortcut?: string;
  run(): void;
};

/** A tecla de cada tela, na ordem de exibição. Vale para a paleta, os atalhos e a barra lateral. */
export const WORKSPACE_SHORTCUT: Record<Workspace, string> = {
  fleet: "1",
  planner: "2",
  activity: "3",
  health: "4",
  settings: ",",
};

export function buildCommands(a: {
  characters: string[];
  profiles: Profile[];
  activeId: string;
  /** Aqui já vale o efeito: quem chama resolve "system" para "on" ou "off". */
  reducedMotion: SettingsStore["reducedMotion"];
  go(w: Workspace): void;
  focusCharacter(n: string): void;
  setActive(id: string): void;
  reconnect(): void;
  setReducedMotion(v: SettingsStore["reducedMotion"]): void;
}): PaletteCommand[] {
  const reduceNext = a.reducedMotion === "on" ? "off" : "on";
  // PERF: a lista inteira é remontada a cada render da paleta aberta; são poucas dezenas de
  // itens, então memorizar custaria mais código do que o tempo que pouparia.
  return [
    ...(Object.keys(WORKSPACE_SHORTCUT) as Workspace[]).map(
      (w): PaletteCommand => ({
        id: `go:${w}`,
        group: "Go to",
        label: `Go to ${WORKSPACE_LABEL[w]}`,
        shortcut: WORKSPACE_SHORTCUT[w],
        run: () => a.go(w),
      }),
    ),
    ...a.characters.map(
      (name): PaletteCommand => ({
        id: `character:${name}`,
        group: "Characters",
        label: `Show ${name}`,
        run: () => {
          a.go("fleet");
          a.focusCharacter(name);
        },
      }),
    ),
    ...a.profiles
      .filter((p) => p.id !== a.activeId)
      .map(
        (p): PaletteCommand => ({
          id: `profile:${p.id}`,
          group: "Connection",
          label: `Switch to ${p.name}`,
          run: () => a.setActive(p.id),
        }),
      ),
    { id: "reconnect", group: "Connection", label: "Reconnect now", run: () => a.reconnect() },
    {
      id: "motion",
      group: "View",
      label: `Turn reduced motion ${reduceNext}`,
      run: () => a.setReducedMotion(reduceNext),
    },
  ];
}
