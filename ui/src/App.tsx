import { AnimatePresence, MotionConfig, motion } from "motion/react";
import { useEffect } from "react";
import { CommandPalette } from "@/components/shell/CommandPalette";
import { ConnectionBanner } from "@/components/shell/ConnectionBanner";
import { IncompatibleScreen } from "@/components/shell/IncompatibleScreen";
import { OfflineScreen } from "@/components/shell/OfflineScreen";
import { Rail } from "@/components/shell/Rail";
import { StatusBar } from "@/components/shell/StatusBar";
import { TitleBar } from "@/components/shell/TitleBar";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useBotConnection } from "@/hooks/useBotConnection";
import { motionConfigValue, useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { useShortcuts } from "@/hooks/useShortcuts";
import { activeProfile, useSettings, type Workspace } from "@/state/settings";
import { useBot } from "@/state/store";
import { ComingSoon } from "@/workspaces/ComingSoon";
import { Settings } from "@/workspaces/Settings";

const noop = () => {};

/** `demo`: a loja já foi preenchida com dados inventados (só em desenvolvimento); não conecta. */
export function App({ demo = false }: { demo?: boolean }) {
  return demo ? <Shell demo reconnectNow={noop} /> : <LiveApp />;
}

// O único lugar que chama `useBotConnection`: cada chamada abriria um socket próprio.
function LiveApp() {
  const profile = useSettings(activeProfile);
  const { reconnectNow } = useBotConnection(profile);
  return <Shell reconnectNow={reconnectNow} />;
}

function Shell({ demo = false, reconnectNow }: { demo?: boolean; reconnectNow(): void }) {
  const pref = useSettings((s) => s.reducedMotion);
  const reduced = useReducedMotionPref();
  useShortcuts();

  // As animações em CSS (pulso, spinner, transições) seguem o mesmo ajuste que o Motion.
  useEffect(() => {
    document.documentElement.dataset.motion = reduced ? "reduce" : "full";
  }, [reduced]);

  return (
    <MotionConfig reducedMotion={motionConfigValue(pref)}>
      <TooltipProvider delayDuration={500} skipDelayDuration={300}>
        <div className="flex h-dvh flex-col overflow-hidden bg-background text-foreground">
          <TitleBar />
          <div className="flex min-h-0 flex-1">
            <Rail />
            <main className="relative flex min-w-0 flex-1 flex-col">
              <Content reconnectNow={reconnectNow} />
            </main>
          </div>
          <StatusBar demo={demo} />
        </div>
        <CommandPalette reconnect={reconnectNow} />
      </TooltipProvider>
    </MotionConfig>
  );
}

type Screen = "workspace" | "incompatible" | "offline" | "connecting";

function Content({ reconnectNow }: { reconnectNow(): void }) {
  const workspace = useSettings((s) => s.workspace);
  const conn = useBot((s) => s.conn);
  const staleSince = useBot((s) => s.staleSince);
  const hasData = useBot((s) => s.data !== null);
  const url = useSettings((s) => activeProfile(s).url);
  const phase = conn.phase;
  const failed = conn.reason !== undefined;

  // Ajustes ficam sempre ao alcance: é lá que se conserta um endereço ou token errado.
  const screen: Screen =
    workspace === "settings"
      ? "workspace"
      : phase === "incompatible"
        ? "incompatible"
        : hasData
          ? "workspace"
          : phase === "down" || failed
            ? "offline"
            : "connecting";
  // Qualquer fase fora de `live` com dados na tela é "velho", não só `down`: um resync de
  // silêncio sem resposta deixa a fase em `connecting` com os dados de antes.
  const stale = screen === "workspace" && workspace !== "settings" && phase !== "live";

  return (
    <>
      <AnimatePresence initial={false}>
        {stale && (
          <ConnectionBanner key="banner" conn={conn} staleSince={staleSince} url={url} reconnectNow={reconnectNow} />
        )}
      </AnimatePresence>
      <motion.div
        // Troca de tela é um fade curto, sem deslizar: não deve parecer navegação de site.
        key={screen === "workspace" ? workspace : screen}
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        transition={{ duration: 0.14 }}
        className="min-h-0 flex-1"
      >
        {/* Num div comum: o `opacity` em linha do fade acima apagaria o 55 % do CSS. */}
        <div data-stale={stale ? "" : undefined} className="stale-able h-full">
          {screen === "incompatible" && <IncompatibleScreen />}
          {screen === "offline" && <OfflineScreen reconnectNow={reconnectNow} />}
          {screen === "connecting" && <Connecting />}
          {screen === "workspace" && <WorkspaceView workspace={workspace} />}
        </div>
      </motion.div>
    </>
  );
}

function WorkspaceView({ workspace }: { workspace: Workspace }) {
  switch (workspace) {
    case "settings":
      return <Settings />;
    case "fleet":
      return <FleetInterim />;
    default:
      return <ComingSoon workspace={workspace} />;
  }
}

/** Conectando pela primeira vez: um pulso discreto, não um erro. Aparece só se demorar. */
function Connecting() {
  const name = useSettings((s) => activeProfile(s).name);
  return (
    <div className="grid h-full place-items-center">
      <motion.div
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        transition={{ delay: 0.3, duration: 0.4 }}
        className="flex flex-col items-center gap-4"
      >
        <span className="relative grid size-8 place-items-center">
          <span className="absolute inset-0 animate-ping rounded-full bg-primary/25 [animation-duration:1.6s]" />
          <span className="size-2.5 rounded-full bg-primary" />
        </span>
        <span className="text-muted-foreground">Connecting to {name}…</span>
      </motion.div>
    </div>
  );
}

// Provisório até a tela Fleet de verdade (próxima etapa): mostra que os dados chegam.
function FleetInterim() {
  const characters = useBot((s) => s.data?.characters ?? []);
  return (
    <div className="h-full overflow-y-auto p-6">
      <div className="grid grid-cols-[repeat(auto-fill,minmax(180px,1fr))] gap-3">
        {characters.map((c) => (
          <div key={c.name} className="rounded-xl border border-border bg-card px-4 py-3">
            <div className="truncate font-medium text-foreground">{c.name}</div>
            <div className="mt-0.5 text-muted-foreground">
              {c.role} · Lv {c.level}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
