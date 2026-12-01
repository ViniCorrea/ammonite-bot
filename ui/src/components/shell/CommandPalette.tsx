// Paleta de comandos (Ctrl K): o jeito principal de dirigir o app pelo teclado. Funciona sem
// conexão; só os personagens dependem de dados do bot.
import { defaultFilter } from "cmdk";
import { Languages, Link2, Pause, PinOff, Play, RefreshCw, RotateCcw, Sparkles, UserRound, type LucideIcon } from "lucide-react";
import { useRef } from "react";
import { useShallow } from "zustand/react/shallow";
import {
  Command,
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandShortcut,
} from "@/components/ui/command";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { stripAccents, useI18n } from "@/i18n";
import { buildCommands, type PaletteCommand } from "@/lib/commands";
import { useSettings, type Workspace } from "@/state/settings";
import { runSteeringCommand } from "@/state/steering";
import { useBot } from "@/state/store";
import { botAction, canSteer } from "@/lib/botState";
import { useStopConfirm } from "@/state/stopConfirm";
import { Kbd } from "./bits";
import { RAIL_ITEMS, SETTINGS_ITEM } from "./Rail";

const GROUPS: PaletteCommand["group"][] = ["goTo", "characters", "control", "connection", "view"];

const WORKSPACE_ICON = Object.fromEntries(
  [...RAIL_ITEMS, SETTINGS_ITEM].map((i) => [`go:${i.workspace}`, i.icon]),
) as Record<`go:${Workspace}`, LucideIcon>;

function iconFor(c: PaletteCommand): LucideIcon {
  if (c.group === "goTo") return WORKSPACE_ICON[c.id as `go:${Workspace}`];
  if (c.group === "characters") return UserRound;
  if (c.group === "control") return CONTROL_ICON[c.id.split(":")[0]] ?? RotateCcw;
  if (c.group === "view") return c.id === "language" ? Languages : Sparkles;
  return c.id === "reconnect" ? RefreshCw : Link2;
}

const CONTROL_ICON: Record<string, LucideIcon> = { replan: RefreshCw, pause: Pause, resume: Play, unpin: PinOff };

/** Busca pelo texto visível (e o grupo) ignorando acentos, nunca pelo id: ids de perfil são aleatórios. */
const filter = (_id: string, search: string, keywords: string[] = []) =>
  defaultFilter(stripAccents(keywords[0] ?? ""), stripAccents(search), keywords.slice(1).map(stripAccents));

export function CommandPalette({ reconnect }: { reconnect(): void }) {
  const open = useSettings((s) => s.paletteOpen);
  const setOpen = useSettings((s) => s.setPaletteOpen);
  const { t } = useI18n();
  // O radix devolveria o foco a um `DialogTrigger`, que aqui não existe (abre por atalho).
  const returnTo = useRef<Element | null>(null);

  return (
    <CommandDialog
      open={open}
      onOpenChange={setOpen}
      title={t.palette.title}
      description={t.palette.description}
      className="top-[14%] gap-0 sm:max-w-[560px] shadow-[0_0_0_100vmax_rgb(0_0_0/0.4),0_24px_70px_rgb(0_0_0/0.55)] ring-white/10"
      contentProps={{
        onOpenAutoFocus: () => {
          returnTo.current = document.activeElement;
        },
        onCloseAutoFocus: (e) => {
          e.preventDefault();
          const el = returnTo.current;
          // Um comando que já pôs o foco em outro lugar (ex.: o cartão do personagem escolhido)
          // vence: só devolve o foco se ele ficou perdido no body ou dentro da própria paleta.
          const active = document.activeElement;
          const lost = active === null || active === document.body || active.closest('[role="dialog"]') !== null;
          if (lost && !useSettings.getState().paletteOpen && el instanceof HTMLElement && el.isConnected) el.focus();
        },
      }}
    >
      {/* Montado só com a paleta aberta: fechada não assina nada e reabre com a busca vazia. */}
      <PaletteBody reconnect={reconnect} />
    </CommandDialog>
  );
}

function PaletteBody({ reconnect }: { reconnect(): void }) {
  // PERF: `useShallow` evita redesenhar a cada evento do bot; o `map` ainda roda a cada um,
  // o que é irrelevante para um punhado de personagens.
  const characters = useBot(useShallow((s) => s.data?.characters.map((c) => c.name) ?? []));
  // Com dados velhos não se oferece comando: o estado de pausa e fixação pode já ser outro.
  const control = useBot((s) => (canSteer(s.data?.bot, s.conn.phase === "live") ? s.data?.control : undefined));
  const botCommand = useBot((s) => {
    const { action, disabled } = botAction(s.data?.bot, s.conn.phase === "live");
    return disabled ? null : action;
  });
  const profiles = useSettings((s) => s.profiles);
  const activeId = useSettings((s) => s.activeId);
  const go = useSettings((s) => s.go);
  const focusCharacter = useSettings((s) => s.focusCharacter);
  const setActive = useSettings((s) => s.setActive);
  const setReducedMotion = useSettings((s) => s.setReducedMotion);
  const setLanguage = useSettings((s) => s.setLanguage);
  const setOpen = useSettings((s) => s.setPaletteOpen);
  const reduced = useReducedMotionPref();
  const { lang, t } = useI18n();

  const commands = buildCommands({
    characters,
    profiles,
    activeId,
    reducedMotion: reduced ? "on" : "off",
    language: lang,
    go,
    focusCharacter,
    setActive,
    reconnect,
    setReducedMotion,
    setLanguage,
    steer: control && { control, run: (cmd) => void runSteeringCommand(cmd) },
    // Parar passa pela mesma pergunta do botão do título.
    bot: botCommand
      ? {
          action: botCommand,
          run: () => (botCommand === "stop" ? useStopConfirm.getState().ask() : void runSteeringCommand({ type: "start" })),
        }
      : undefined,
  });

  const run = (c: PaletteCommand) => {
    setOpen(false);
    c.run();
  };

  return (
    // `vimBindings` desligado: o Ctrl+K dele (subir) brigaria com o de fechar.
    <Command label={t.palette.title} filter={filter} loop vimBindings={false} className="p-0">
      <div className="border-b border-border p-1.5 pb-2.5">
        <CommandInput placeholder={t.palette.placeholder} className="text-[14px]" />
      </div>
      <CommandList className="max-h-[min(420px,60vh)] scroll-py-2 p-1.5">
        <CommandEmpty className="py-10 text-muted-foreground">{t.palette.empty}</CommandEmpty>
        {GROUPS.map((group) => {
          // PERF: um `filter` por grupo (cinco passagens); trivial neste tamanho.
          const items = commands.filter((c) => c.group === group);
          if (items.length === 0) return null;
          const heading = group === "control" ? t.menu.controlGroup : t.palette.groups[group];
          return (
            <CommandGroup key={group} heading={heading}>
              {items.map((c) => {
                const Icon = iconFor(c);
                return (
                  <CommandItem
                    key={c.id}
                    value={c.id}
                    keywords={[c.label, heading]}
                    onSelect={() => run(c)}
                    className="h-9 gap-2.5 px-2.5 text-foreground/80 data-selected:bg-white/[0.06] data-selected:text-foreground"
                  >
                    <Icon className="text-muted-foreground group-data-selected/command-item:text-primary!" strokeWidth={1.75} />
                    <span className="truncate">{c.label}</span>
                    {c.shortcut !== undefined && (
                      <CommandShortcut className="tracking-normal">
                        <Kbd>{c.shortcut}</Kbd>
                      </CommandShortcut>
                    )}
                  </CommandItem>
                );
              })}
            </CommandGroup>
          );
        })}
      </CommandList>
      <div aria-hidden className="flex items-center gap-4 border-t border-border bg-chrome px-3 py-2 text-[11px] text-muted-foreground">
        <Hint keys={["↑", "↓"]}>{t.palette.hintNavigate}</Hint>
        <Hint keys={["↵"]}>{t.palette.hintRun}</Hint>
        <Hint keys={["Esc"]}>{t.palette.hintClose}</Hint>
      </div>
    </Command>
  );
}

function Hint({ keys, children }: { keys: string[]; children: React.ReactNode }) {
  return (
    <span className="flex items-center gap-1">
      {keys.map((k) => (
        <Kbd key={k}>{k}</Kbd>
      ))}
      <span className="ml-0.5">{children}</span>
    </span>
  );
}
