import { DEFAULT_PROFILE } from "@/connection/profiles";
import { setPlatformForTest } from "@/platform";
import { DEFAULT_NOTIFICATION_PREFS, useSettings } from "@/state/settings";
import { useSteering } from "@/state/steering";
import { useStopConfirm } from "@/state/stopConfirm";
import { useBot } from "@/state/store";
import { useToasts } from "@/state/toasts";
import { useUpdate } from "@/state/update";

/** Volta as duas lojas (e o localStorage) ao estado de um app recém-aberto.
 *  Mantém o idioma em inglês para os testes de regressão em inglês; testes de i18n escolhem `"pt-BR"`. */
export function resetStores() {
  localStorage.clear();
  setPlatformForTest(null);
  useBot.getState().reset();
  useToasts.getState().clear();
  useSteering.setState({ pending: {} });
  useStopConfirm.setState({ open: false });
  useUpdate.setState({ status: "idle", available: null, lastCheck: null, progress: null, error: null });
  useSettings.setState({
    profiles: [{ ...DEFAULT_PROFILE }],
    activeId: DEFAULT_PROFILE.id,
    reducedMotion: "system",
    language: "en",
    notifications: { ...DEFAULT_NOTIFICATION_PREFS },
    workspace: "fleet",
    focusedCharacter: null,
    focusRequest: 0,
    paletteOpen: false,
    detailCharacter: null,
    detailTab: "overview",
    splitSizes: {},
    autoUpdate: true,
  });
}
