// Por que um controle de direção está desligado; `null` quando está disponível.
import { useI18n } from "@/i18n";
import { useBot } from "@/state/store";

export function useSteeringHint(): string | null {
  const live = useBot((s) => s.conn.phase === "live");
  const running = useBot((s) => s.data?.bot.state === "running");
  const { t } = useI18n();
  if (!live) return t.steering.disconnectedHint;
  return running ? null : t.bot.stoppedHint;
}
