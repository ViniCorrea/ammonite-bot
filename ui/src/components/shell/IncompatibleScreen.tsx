import { RefreshCw, ShieldAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { PROTOCOL_VERSION } from "@/connection/version";
import { useI18n } from "@/i18n";
import { useBot } from "@/state/store";
import { CenterCard } from "./CenterCard";

/** Bloqueia o app: com outro protocolo, nenhum dado do bot pode ser lido com segurança. */
export function IncompatibleScreen() {
  const botVersion = useBot((s) => s.conn.botVersion);
  const { t } = useI18n();
  const theirs = botVersion === undefined ? t.conn.differentProtocol : t.conn.protocolVersion(botVersion);

  return (
    <CenterCard
      icon={<ShieldAlert className="size-5 text-status-serious" />}
      title={t.conn.versionMismatch}
      body={t.conn.versionMismatchBody(theirs, PROTOCOL_VERSION)}
    >
      <Button variant="outline" className="mt-5" onClick={() => window.location.reload()}>
        <RefreshCw />
        {t.conn.reloadPage}
      </Button>
    </CenterCard>
  );
}
