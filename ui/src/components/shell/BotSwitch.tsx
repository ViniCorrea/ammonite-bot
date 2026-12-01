// Estado da frota e o botão Iniciar/Parar, no título (à mão em qualquer tela). Parar pergunta
// antes: um clique errado interrompe o progresso. Iniciar vai direto.
import { LoaderCircle, Play, Square } from "lucide-react";
import { useEffect } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "@/components/ui/dialog";
import { useI18n } from "@/i18n";
import { botAction } from "@/lib/botState";
import { cn } from "@/lib/utils";
import type { BotRunState } from "@/protocol/BotRunState";
import { runSteeringCommand, useSteering } from "@/state/steering";
import { useStopConfirm } from "@/state/stopConfirm";
import { useBot } from "@/state/store";

const DOT: Record<BotRunState, string> = {
  stopped: "bg-muted-foreground/70",
  starting: "bg-status-warning animate-pulse",
  running: "bg-status-good",
  stopping: "bg-status-warning animate-pulse",
};

export function BotSwitch() {
  const bot = useBot((s) => s.data?.bot);
  const live = useBot((s) => s.conn.phase === "live");
  const pending = useSteering((s) => s.pending.bot === true);
  const asking = useStopConfirm((s) => s.open);
  const { ask, close } = useStopConfirm.getState();
  const { t } = useI18n();
  const { action, disabled } = botAction(bot, live);
  const canStop = action === "stop" && !disabled;

  // A pergunta some se parar deixou de fazer sentido, e não volta sozinha depois.
  useEffect(() => {
    if (asking && !canStop) close();
  }, [asking, canStop, close]);

  if (!bot) return null;
  const label = t.bot[bot.state];
  const starts = action === "start";

  return (
    <div className="flex shrink-0 items-center gap-2 text-[12px]">
      {/* Fora do ar o estado é o último conhecido: apagado, como a barra de status. */}
      <span
        role="status"
        aria-label={t.bot.statusAria(label)}
        className={cn("flex items-center gap-1.5 text-muted-foreground transition-opacity", !live && "opacity-50")}
      >
        <span aria-hidden className={cn("size-1.5 rounded-full", DOT[bot.state])} />
        {label}
      </span>
      <Button
        size="xs"
        variant={starts ? "default" : "outline"}
        disabled={disabled || pending}
        aria-busy={pending || undefined}
        title={live ? undefined : t.steering.disconnectedHint}
        onClick={() => (starts ? void runSteeringCommand({ type: "start" }) : ask())}
      >
        {pending ? <LoaderCircle aria-hidden className="animate-spin" /> : starts ? <Play aria-hidden /> : <Square aria-hidden />}
        {starts ? t.bot.start : t.bot.stop}
      </Button>
      <Dialog open={asking && canStop} onOpenChange={(open) => !open && close()}>
        <DialogContent showCloseButton={false} className="max-w-sm">
          <DialogTitle>{t.bot.confirmTitle}</DialogTitle>
          <DialogDescription>{t.bot.confirmBody}</DialogDescription>
          <DialogFooter>
            <Button variant="outline" onClick={close}>
              {t.bot.cancel}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                close();
                void runSteeringCommand({ type: "stop" });
              }}
            >
              {t.bot.confirm}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
