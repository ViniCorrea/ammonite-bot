// Os comandos da paleta, como dados puros: a tela só desenha e chama `run`.
import type { Profile } from "@/connection/profiles";
import { messages } from "@/i18n/messages";
import { LANGUAGE_NAME, type Language } from "@/i18n/types";
import type { ControlState } from "@/protocol/ControlState";
import type { SettingsStore, Workspace } from "@/state/settings";
import type { SteeringCommand } from "@/state/steering";

export type CommandGroup = "goTo" | "characters" | "control" | "connection" | "view";

export type PaletteCommand = {
  id: string;
  group: CommandGroup;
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
  economy: "5",
  history: "6",
  settings: ",",
};

export function buildCommands(a: {
  characters: string[];
  profiles: Profile[];
  activeId: string;
  /** Aqui já vale o efeito: quem chama resolve "system" para "on" ou "off". */
  reducedMotion: SettingsStore["reducedMotion"];
  language?: Language;
  go(w: Workspace): void;
  focusCharacter(n: string): void;
  setActive(id: string): void;
  reconnect(): void;
  setReducedMotion(v: SettingsStore["reducedMotion"]): void;
  setLanguage?(v: Language): void;
  /** Só ao vivo e com o bot rodando: sem isto não há comandos de direção. */
  steer?: { control: ControlState; run(cmd: SteeringCommand): void };
  /** Iniciar ou parar a frota; ausente quando nenhum dos dois cabe. */
  bot?: { action: "start" | "stop"; run(): void };
}): PaletteCommand[] {
  const lang = a.language ?? "en";
  const t = messages(lang);
  const reduceNext = a.reducedMotion === "on" ? "off" : "on";
  const otherLang: Language = lang === "pt-BR" ? "en" : "pt-BR";
  // PERF: a lista inteira é remontada a cada render da paleta aberta; são poucas dezenas de
  // itens, então memorizar custaria mais código do que o tempo que pouparia.
  const commands: PaletteCommand[] = [
    ...(Object.keys(WORKSPACE_SHORTCUT) as Workspace[]).map(
      (w): PaletteCommand => ({
        id: `go:${w}`,
        group: "goTo",
        label: t.palette.goTo(t.workspaces[w]),
        shortcut: WORKSPACE_SHORTCUT[w],
        run: () => a.go(w),
      }),
    ),
    ...a.characters.map(
      (name): PaletteCommand => ({
        id: `character:${name}`,
        group: "characters",
        label: t.palette.showCharacter(name),
        run: () => {
          a.go("fleet");
          a.focusCharacter(name);
        },
      }),
    ),
    ...(a.bot
      ? [
          {
            id: "bot",
            group: "control" as const,
            label: a.bot.action === "start" ? t.bot.startBot : t.bot.stopBot,
            run: a.bot.run,
          },
        ]
      : []),
    ...steeringCommands(a.characters, a.steer, lang),
    ...a.profiles
      .filter((p) => p.id !== a.activeId)
      .map(
        (p): PaletteCommand => ({
          id: `profile:${p.id}`,
          group: "connection",
          label: t.palette.switchProfile(p.name),
          run: () => a.setActive(p.id),
        }),
      ),
    { id: "reconnect", group: "connection", label: t.palette.reconnectNow, run: () => a.reconnect() },
    {
      id: "motion",
      group: "view",
      label: reduceNext === "on" ? t.palette.turnReducedMotionOn : t.palette.turnReducedMotionOff,
      run: () => a.setReducedMotion(reduceNext),
    },
  ];
  if (a.setLanguage) {
    const setLanguage = a.setLanguage;
    commands.push({
      id: "language",
      group: "view",
      label: t.palette.switchLanguage(LANGUAGE_NAME[otherLang]),
      run: () => setLanguage(otherLang),
    });
  }
  return commands;
}

// PERF: duas buscas lineares por personagem nas listas de pausa e fixação; cinco personagens.
function steeringCommands(
  characters: string[],
  steer: { control: ControlState; run(cmd: SteeringCommand): void } | undefined,
  lang: Language,
): PaletteCommand[] {
  if (!steer) return [];
  const { control, run } = steer;
  const t = messages(lang);
  const command = (label: string, cmd: SteeringCommand): PaletteCommand => ({
    id: "character" in cmd ? `${cmd.type}:${cmd.character}` : cmd.type,
    group: "control",
    label,
    run: () => run(cmd),
  });
  return [
    command(t.steering.replanNow, { type: "replan" }),
    ...characters.flatMap((character) => {
      const paused = control.paused.includes(character);
      return [
        paused
          ? command(t.menu.resumeCharacter(character), { type: "resume", character })
          : command(t.menu.pauseCharacter(character), { type: "pause", character }),
        command(t.menu.autoCharacter(character), { type: "auto", character }),
        ...(control.pins.some((p) => p.character === character)
          ? [command(t.menu.unpinCharacter(character), { type: "unpin", character })]
          : []),
      ];
    }),
  ];
}
