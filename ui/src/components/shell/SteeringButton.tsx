// Botão que manda um comando de direção: desligado fora do ar ou com o bot parado, giro enquanto
// envia, chacoalhão na recusa.
import { LoaderCircle } from "lucide-react";
import { motion } from "motion/react";
import { Button } from "@/components/ui/button";
import { useRefusalShake } from "@/hooks/useRefusalShake";
import { useSteeringHint } from "@/hooks/useSteeringHint";
import { useCanSteer } from "@/lib/botState";
import { commandKey, useSteering, type SteeringCommand } from "@/state/steering";

export function SteeringButton({
  label,
  icon,
  title,
  command,
  disabled = false,
}: {
  label: string;
  icon: React.ReactNode;
  title?: string;
  command: SteeringCommand | null;
  disabled?: boolean;
}) {
  const canSteer = useCanSteer();
  const hint = useSteeringHint();
  const pending = useSteering((s) => (command ? s.pending[commandKey(command)] === true : false));
  const { scope, refused, run, tap } = useRefusalShake();

  return (
    <motion.span ref={scope} whileTap={tap} className="inline-flex">
      <Button
        size="sm"
        variant="outline"
        disabled={!canSteer || disabled}
        aria-busy={pending || undefined}
        data-refused={refused ? "" : undefined}
        title={hint ?? title}
        onClick={() => command && void run(command)}
      >
        {pending ? <LoaderCircle aria-hidden className="animate-spin" /> : icon}
        {label}
      </Button>
    </motion.span>
  );
}
