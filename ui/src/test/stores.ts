import { DEFAULT_PROFILE } from "@/connection/profiles";
import { useSettings } from "@/state/settings";
import { useSteering } from "@/state/steering";
import { useBot } from "@/state/store";
import { useToasts } from "@/state/toasts";

/** Volta as duas lojas (e o localStorage) ao estado de um app recém-aberto.
 *  Mantém o idioma em inglês para os testes de regressão em inglês; testes de i18n escolhem `"pt-BR"`. */
export function resetStores() {
  localStorage.clear();
  useBot.getState().reset();
  useToasts.getState().clear();
  useSteering.setState({ pending: {} });
  useSettings.setState({
    profiles: [{ ...DEFAULT_PROFILE }],
    activeId: DEFAULT_PROFILE.id,
    reducedMotion: "system",
    language: "en",
    workspace: "fleet",
    focusedCharacter: null,
    focusRequest: 0,
    paletteOpen: false,
    detailCharacter: null,
    splitSizes: {},
  });
}
