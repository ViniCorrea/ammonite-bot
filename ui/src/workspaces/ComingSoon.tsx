import { Activity, HeartPulse, LayoutGrid, ListOrdered, Settings } from "lucide-react";
import { CenterCard } from "@/components/shell/CenterCard";
import { WORKSPACE_LABEL, type Workspace } from "@/state/settings";

const ABOUT: Record<Workspace, { icon: typeof Activity; text: string }> = {
  fleet: { icon: LayoutGrid, text: "Every character at a glance: goals, cooldowns and the last hour." },
  planner: { icon: ListOrdered, text: "Ranked objectives, who works on what, and re-planning on demand." },
  activity: { icon: Activity, text: "The full feed of steps, logs and achievements, with filters and search." },
  health: { icon: HeartPulse, text: "Restarts, API errors, rate budget and latency over time." },
  settings: { icon: Settings, text: "" },
};

export function ComingSoon({ workspace }: { workspace: Workspace }) {
  const { icon: Icon, text } = ABOUT[workspace];
  return (
    <CenterCard
      icon={<Icon className="size-5 text-primary" strokeWidth={1.75} />}
      title={
        <span className="flex items-center gap-2">
          {WORKSPACE_LABEL[workspace]}
          <span className="rounded-full bg-accent-track px-2 py-px text-[11px] font-medium text-primary">Coming later</span>
        </span>
      }
      body={text}
    />
  );
}
