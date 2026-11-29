import { CloudOff, LoaderCircle, RotateCw } from "lucide-react";
import { motion } from "motion/react";
import { Button } from "@/components/ui/button";
import { useNow } from "@/hooks/useNow";
import { useI18n } from "@/i18n";
import { clockTime, failMessage, secondsUntil } from "@/lib/status";
import type { ConnState } from "@/state/types";

/**
 * Aviso sobre a tela com dados velhos: desde quando, por quê e quando tenta de novo.
 * Recebe o estado por props, não da loja: ao sair (conexão voltou) o `AnimatePresence` mantém
 * as últimas props, e o aviso some mostrando o que mostrava, não "Stale data · Waiting…".
 */
export function ConnectionBanner({
  conn,
  staleSince,
  url,
  reconnectNow,
}: {
  conn: ConnState;
  staleSince: number | null;
  url: string;
  reconnectNow(): void;
}) {
  const now = useNow(1_000);
  const { lang, t } = useI18n();

  const retryIn = conn.phase === "down" ? secondsUntil(conn.retryAt, now) : null;
  const connecting = conn.phase === "connecting";
  const message = conn.reason ? failMessage(conn.reason, url, lang) : t.conn.waitingAnswer;

  return (
    <motion.div
      role="status"
      aria-label={t.conn.bannerAria}
      initial={{ height: 0, opacity: 0 }}
      animate={{ height: "auto", opacity: 1 }}
      exit={{ height: 0, opacity: 0 }}
      transition={{ duration: 0.22, ease: [0.2, 0, 0, 1] }}
      className="shrink-0 overflow-hidden border-b border-status-warning/20 bg-[color-mix(in_oklch,var(--color-status-warning)_7%,var(--background))]"
    >
      <div className="flex min-h-9 items-center gap-2.5 px-4 py-1.5">
        <CloudOff className="size-4 shrink-0 text-status-warning" />
        <p className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-1.5 text-foreground/90">
          <span className="font-medium text-foreground">
            {staleSince === null ? t.conn.staleData : t.conn.staleSince(clockTime(staleSince))}
          </span>
          <Dot />
          <span className="text-muted-foreground">{message}</span>
          {retryIn !== null && (
            <>
              <Dot />
              <span className="text-muted-foreground tabular-nums">
                {retryIn === 0 ? t.conn.retryingNow : t.conn.retryingIn(retryIn)}
              </span>
            </>
          )}
        </p>
        {/* Sempre habilitado: uma tentativa pendurada (socket meio aberto ao acordar) é
            justamente quando o clique importa. O hook já segura cliques seguidos. */}
        <Button size="xs" variant="outline" onClick={reconnectNow} className="shrink-0">
          {connecting ? <LoaderCircle className="animate-spin" /> : <RotateCw />}
          {t.conn.reconnectNow}
        </Button>
      </div>
    </motion.div>
  );
}

const Dot = () => (
  <span aria-hidden className="text-white/20">
    ·
  </span>
);
