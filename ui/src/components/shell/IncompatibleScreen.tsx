import { RefreshCw, ShieldAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { PROTOCOL_VERSION } from "@/connection/version";
import { useBot } from "@/state/store";
import { CenterCard } from "./CenterCard";

/** Bloqueia o app: com outro protocolo, nenhum dado do bot pode ser lido com segurança. */
export function IncompatibleScreen() {
  const botVersion = useBot((s) => s.conn.botVersion);
  const theirs = botVersion === undefined ? "a different protocol" : `protocol v${botVersion}`;

  return (
    <CenterCard
      icon={<ShieldAlert className="size-5 text-status-serious" />}
      title="Version mismatch"
      body={`The bot speaks ${theirs}, this app speaks v${PROTOCOL_VERSION}. Restart the bot with the current build, or reload this page.`}
    >
      <Button variant="outline" className="mt-5" onClick={() => window.location.reload()}>
        <RefreshCw />
        Reload page
      </Button>
    </CenterCard>
  );
}
