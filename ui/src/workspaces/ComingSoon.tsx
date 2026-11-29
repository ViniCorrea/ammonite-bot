import { Activity, HeartPulse, LayoutGrid, ListOrdered, Settings } from "lucide-react";
import { CenterCard } from "@/components/shell/CenterCard";
import { useI18n } from "@/i18n";
import type { Workspace } from "@/state/settings";

const ICON: Record<Workspace, typeof Activity> = {
  fleet: LayoutGrid,
  planner: ListOrdered,
  activity: Activity,
  health: HeartPulse,
  settings: Settings,
};

export function ComingSoon({ workspace }: { workspace: Workspace }) {
  const { t } = useI18n();
  const Icon = ICON[workspace];
  return (
    <CenterCard
      icon={<Icon className="size-5 text-primary" strokeWidth={1.75} />}
      title={
        <span className="flex items-center gap-2">
          {t.workspaces[workspace]}
          <span className="rounded-full bg-accent-track px-2 py-px text-[11px] font-medium text-primary">
            {t.comingSoon.badge}
          </span>
        </span>
      }
      body={t.comingSoon.about[workspace]}
    />
  );
}
