import { ChevronsUpDown, Copy, Minus, Search, Settings2, Square, X } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useI18n } from "@/i18n";
import { connLabel } from "@/lib/status";
import { cn } from "@/lib/utils";
import { getPlatform } from "@/platform";
import { activeProfile, useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { ConnDot, Kbd } from "./bits";
import { BotSwitch } from "./BotSwitch";

/** Barra de título. `data-tauri-drag-region` deixa arrastar a janela quando houver Tauri. */
export function TitleBar() {
  const workspace = useSettings((s) => s.workspace);
  const setPaletteOpen = useSettings((s) => s.setPaletteOpen);
  const detail = useSettings((s) => (s.workspace === "fleet" ? s.detailCharacter : null));
  const { t } = useI18n();
  const hasWindowControls = getPlatform().hasWindowControls;

  return (
    <header
      data-tauri-drag-region
      className={cn(
        "flex h-9 shrink-0 items-center gap-3 border-b border-border bg-chrome pl-3.5",
        hasWindowControls ? "pr-0" : "pr-2",
      )}
    >
      <div data-tauri-drag-region className="flex min-w-0 items-center gap-2">
        <span aria-hidden className="text-[11px] text-primary">
          ◆
        </span>
        <span className="font-semibold tracking-[-0.01em] text-foreground">Artifacts Control</span>
        <span aria-hidden className="text-white/15">
          /
        </span>
        {detail === null ? (
          <span className="relative min-w-16 overflow-hidden text-muted-foreground">
            <AnimatePresence initial={false} mode="popLayout">
              <motion.span
                key={workspace}
                className="block truncate"
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -6 }}
                transition={{ duration: 0.16, ease: [0.2, 0, 0, 1] }}
              >
                {t.workspaces[workspace]}
              </motion.span>
            </AnimatePresence>
          </span>
        ) : (
          <Breadcrumb name={detail} />
        )}
      </div>

      <div data-tauri-drag-region className="h-full flex-1" />

      <BotSwitch />

      <ProfileMenu />

      <motion.button
        type="button"
        whileTap={{ scale: 0.97 }}
        onClick={() => setPaletteOpen(true)}
        aria-label={t.titleBar.searchButtonAria}
        className="flex h-6 w-56 items-center gap-2 rounded-md border border-white/[0.07] bg-white/[0.03] pr-1 pl-2 text-[12px] text-muted-foreground transition-colors hover:border-white/[0.12] hover:bg-white/[0.05] hover:text-foreground focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-ring"
      >
        <Search className="size-3.5 opacity-70" />
        <span className="flex-1 text-left">{t.titleBar.searchPlaceholder}</span>
        <Kbd>Ctrl K</Kbd>
      </motion.button>

      {hasWindowControls && <WindowControls />}
    </header>
  );
}

const WIN_BTN =
  "grid h-full w-11 place-items-center text-muted-foreground transition-colors hover:bg-white/[0.06] hover:text-foreground focus-visible:outline-2 focus-visible:outline-solid focus-visible:-outline-offset-2 focus-visible:outline-ring";

/** Controles de janela no estilo Windows: só renderizam no desktop Tauri, fora da área de arraste. */
function WindowControls() {
  const { t } = useI18n();
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const platform = getPlatform();
    let cancelled = false;
    let unlisten: (() => void) | null = null;

    void platform
      .isWindowMaximized()
      .then((v) => {
        if (!cancelled) setMaximized(v);
      })
      .catch(() => {});

    void platform
      .onWindowMaximizedChange((v) => {
        if (!cancelled) setMaximized(v);
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => {});

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  return (
    <div role="group" aria-label={t.windowControls.groupAria} className="ml-1 flex h-full shrink-0 items-stretch">
      <button
        type="button"
        aria-label={t.windowControls.minimize}
        onClick={() => void getPlatform().minimizeWindow().catch(() => {})}
        className={WIN_BTN}
      >
        <Minus className="size-3.5" />
      </button>
      <button
        type="button"
        aria-label={maximized ? t.windowControls.restore : t.windowControls.maximize}
        onClick={() => void getPlatform().toggleMaximizeWindow().catch(() => {})}
        className={WIN_BTN}
      >
        {maximized ? <Copy className="size-3" /> : <Square className="size-3" />}
      </button>
      <button
        type="button"
        aria-label={t.windowControls.close}
        onClick={() => void getPlatform().closeWindow().catch(() => {})}
        className="grid h-full w-11 place-items-center text-muted-foreground transition-colors hover:bg-status-critical/90 hover:text-white focus-visible:outline-2 focus-visible:outline-solid focus-visible:-outline-offset-2 focus-visible:outline-ring"
      >
        <X className="size-3.5" />
      </button>
    </div>
  );
}

/** `Frota › Nome`: o primeiro trecho volta para a visão geral, com o foco no cartão de onde se veio. */
function Breadcrumb({ name }: { name: string }) {
  const openCharacter = useSettings((s) => s.openCharacter);
  const focusCharacter = useSettings((s) => s.focusCharacter);
  const { t } = useI18n();
  return (
    <nav aria-label={t.detail.breadcrumbAria} className="flex min-w-0 items-center gap-1.5 text-muted-foreground">
      <button
        type="button"
        aria-label={t.detail.back}
        onClick={() => {
          focusCharacter(name);
          openCharacter(null);
        }}
        className="rounded px-1 hover:text-foreground focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-1 focus-visible:outline-ring"
      >
        {t.workspaces.fleet}
      </button>
      <span aria-hidden>›</span>
      <span aria-current="page" className="truncate text-foreground">
        {name}
      </span>
    </nav>
  );
}

function ProfileMenu() {
  const profiles = useSettings((s) => s.profiles);
  const profile = useSettings(activeProfile);
  const setActive = useSettings((s) => s.setActive);
  const go = useSettings((s) => s.go);
  const phase = useBot((s) => s.conn.phase);
  const { lang, t } = useI18n();
  const label = useBot((s) => connLabel(s.conn, s.data !== null, lang));

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        aria-label={t.titleBar.connectionAria(profile.name, label)}
        className="flex h-6 max-w-52 items-center gap-2 rounded-md px-2 text-[12px] text-muted-foreground transition-colors hover:bg-white/[0.05] hover:text-foreground focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-ring data-[state=open]:bg-white/[0.06] data-[state=open]:text-foreground"
      >
        <ConnDot phase={phase} />
        <span className="truncate">{profile.name}</span>
        <ChevronsUpDown className="size-3 shrink-0 opacity-60" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" sideOffset={6} className="w-64">
        <DropdownMenuLabel>{t.titleBar.connections}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={profile.id} onValueChange={setActive}>
          {profiles.map((p) => (
            <DropdownMenuRadioItem key={p.id} value={p.id} className="py-1.5">
              <span className="flex min-w-0 flex-col">
                <span className="truncate text-foreground">{p.name}</span>
                <span className="truncate font-mono text-[11px] text-muted-foreground">{p.url}</span>
              </span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={() => go("settings")}>
          <Settings2 />
          {t.titleBar.manageConnections}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
