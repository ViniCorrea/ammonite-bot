// Pilha de avisos no canto, acima da barra de status.
import { CircleAlert, CircleCheck, X } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { useBot } from "@/state/store";
import { useToasts, type Toast } from "@/state/toasts";

export function ToastStack() {
  const toasts = useToasts((s) => s.toasts);
  const { t } = useI18n();
  return (
    // A região fica sempre montada: leitor de tela só anuncia mudanças em região que já existia.
    <div
      role="region"
      aria-label={t.steering.notifications}
      aria-live="polite"
      className="pointer-events-none fixed right-3 bottom-9 z-40 flex w-[min(360px,calc(100vw-24px))] flex-col gap-2"
    >
      <AnimatePresence initial={false}>
        {toasts.map((toast) => (
          <Item key={toast.id} toast={toast} />
        ))}
      </AnimatePresence>
    </div>
  );
}

function Item({ toast }: { toast: Toast }) {
  const { t } = useI18n();
  const { dismiss, hold, release, runUndo } = useToasts.getState();
  // Fora do ar o desfazer não seria enviado: fica desligado em vez de gastar o aviso.
  const live = useBot((s) => s.conn.phase === "live");
  const Icon = toast.kind === "error" ? CircleAlert : CircleCheck;
  return (
    <motion.div
      layout
      role={toast.kind === "error" ? "alert" : undefined}
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, x: 24 }}
      transition={{ duration: 0.16 }}
      onMouseEnter={() => hold(toast.id)}
      onMouseLeave={() => release(toast.id)}
      onFocus={() => hold(toast.id)}
      onBlur={() => release(toast.id)}
      className="pointer-events-auto flex items-start gap-2 rounded-lg bg-popover py-2 pr-2 pl-3 text-popover-foreground shadow-lg ring-1 ring-foreground/10"
    >
      <Icon
        aria-hidden
        className={`mt-1 size-4 shrink-0 ${toast.kind === "error" ? "text-status-critical" : "text-status-good"}`}
      />
      <p className="min-w-0 flex-1 py-0.5 break-words">{toast.message}</p>
      {toast.undo && (
        <Button
          size="xs"
          variant="outline"
          disabled={!live}
          title={live ? undefined : t.steering.disconnectedHint}
          onClick={() => void runUndo(toast.id)}
        >
          {t.steering.undo}
        </Button>
      )}
      <Button size="icon-xs" variant="ghost" aria-label={t.steering.dismiss} onClick={() => dismiss(toast.id)}>
        <X />
      </Button>
    </motion.div>
  );
}
