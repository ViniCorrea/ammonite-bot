import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { IncompatibleScreen } from "@/components/shell/IncompatibleScreen";
import { TooltipProvider } from "@/components/ui/tooltip";
import { setPlatformForTest, type AvailableUpdate } from "@/platform";
import { browserAdapter } from "@/platform/browser";
import type { Hello } from "@/protocol/Hello";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { useUpdate } from "@/state/update";
import { resetStores } from "@/test/stores";
import { Settings } from "./Settings";

beforeEach(resetStores);
afterEach(() => setPlatformForTest(null));

const install = vi.fn(async () => {});
const release = (protocol: number | null): AvailableUpdate => ({ version: "0.2.1", protocol, install });

async function renderDesktop(update: AvailableUpdate | null = null) {
  install.mockClear();
  setPlatformForTest({
    ...browserAdapter,
    supportsUpdates: true,
    appVersion: async () => "0.2.0",
    checkUpdate: async () => update,
  });
  useBot.setState({ conn: { phase: "live" }, hello: { protocol_version: 9, bot_version: "0.1.0" } as Hello });
  render(
    <TooltipProvider>
      <Settings />
    </TooltipProvider>,
  );
  await act(async () => {});
  return userEvent.setup();
}

const installButton = () => screen.getByRole("button", { name: "Install and restart" });

it("section_is_hidden_in_the_browser", async () => {
  render(
    <TooltipProvider>
      <Settings />
    </TooltipProvider>,
  );
  await act(async () => {});
  expect(screen.queryByRole("heading", { name: "Updates" })).not.toBeInTheDocument();
});

it("check_now_shows_up_to_date", async () => {
  const user = await renderDesktop(null);
  expect(screen.getByText("0.2.0")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Check now" }));
  expect(screen.getByText("You have the latest version")).toBeInTheDocument();
});

it("matching_update_installs_on_one_click", async () => {
  const user = await renderDesktop(release(9));
  await user.click(screen.getByRole("button", { name: "Check now" }));
  await user.click(installButton());
  expect(install).toHaveBeenCalledTimes(1);
});

it("differing_protocol_asks_before_installing", async () => {
  const user = await renderDesktop(release(10));
  await user.click(screen.getByRole("button", { name: "Check now" }));
  await user.click(installButton());
  expect(screen.getByText("This version speaks protocol 10; your bot speaks 9. Update the bot first.")).toBeInTheDocument();
  expect(install).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Install anyway" }));
  expect(install).toHaveBeenCalledTimes(1);
});

it("unknown_protocol_also_asks", async () => {
  const user = await renderDesktop(release(null));
  await user.click(screen.getByRole("button", { name: "Check now" }));
  await user.click(installButton());
  expect(screen.getByText("Could not confirm the bot's protocol.")).toBeInTheDocument();
  expect(install).not.toHaveBeenCalled();
});

it("install_button_is_disabled_while_installing", async () => {
  await renderDesktop();
  act(() => useUpdate.setState({ status: "installing", available: release(9), progress: 0.4 }));
  expect(installButton()).toBeDisabled();
  expect(screen.getByRole("button", { name: "Check now" })).toBeDisabled();
  expect(screen.getByText("40%")).toBeInTheDocument();
});

it("errors_are_shown_in_the_section", async () => {
  await renderDesktop();
  act(() => useUpdate.setState({ status: "error", error: { stage: "check", message: "offline" } }));
  expect(screen.getByText("Could not check for updates: offline")).toBeInTheDocument();
});

it("switch_writes_the_setting", async () => {
  const user = await renderDesktop();
  await user.click(screen.getByRole("switch", { name: "Install updates automatically" }));
  expect(useSettings.getState().autoUpdate).toBe(false);
});

it("section_is_translated", async () => {
  useSettings.setState({ language: "pt-BR" });
  await renderDesktop();
  expect(screen.getByRole("heading", { name: "Atualizações" })).toBeInTheDocument();
});

it("incompatible_screen_offers_only_the_matching_update", async () => {
  install.mockClear();
  useBot.setState({ conn: { phase: "incompatible", botVersion: 10 } });
  useUpdate.setState({ status: "available", available: release(9) });
  render(<IncompatibleScreen />);
  expect(screen.queryByRole("button", { name: "Install and restart" })).not.toBeInTheDocument();

  act(() => useUpdate.setState({ available: release(10) }));
  await userEvent.setup().click(installButton());
  expect(install).toHaveBeenCalledTimes(1);
});

it("incompatible_screen_checks_again_when_it_appears", async () => {
  const checkUpdate = vi.fn(async () => release(10));
  setPlatformForTest({ ...browserAdapter, supportsUpdates: true, checkUpdate });
  useBot.setState({ conn: { phase: "incompatible", botVersion: 10 } });
  // O app estava na bandeja desde antes da release: o que ele sabe é que está em dia.
  useUpdate.setState({ status: "current", available: null });
  render(<IncompatibleScreen />);
  await act(async () => {});
  expect(checkUpdate).toHaveBeenCalledTimes(1);
  expect(installButton()).toBeInTheDocument();
});
