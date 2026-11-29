import { DEFAULT_PROFILE } from "@/connection/profiles";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";

/** Volta as duas lojas (e o localStorage) ao estado de um app recém-aberto. */
export function resetStores() {
  localStorage.clear();
  useBot.getState().reset();
  useSettings.setState({
    profiles: [{ ...DEFAULT_PROFILE }],
    activeId: DEFAULT_PROFILE.id,
    reducedMotion: "system",
    workspace: "fleet",
    focusedCharacter: null,
    focusRequest: 0,
    paletteOpen: false,
  });
}
