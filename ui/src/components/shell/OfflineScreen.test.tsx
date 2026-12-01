import { render, screen } from "@testing-library/react";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { OfflineScreen } from "./OfflineScreen";

beforeEach(() => {
  resetStores();
  useBot.getState().onConn({ phase: "connecting", reason: "unreachable" }, Date.now());
});

it("retrying_pulses_and_retry_stays_enabled", () => {
  render(<OfflineScreen reconnectNow={() => {}} />);
  expect(screen.getByText("trying again…")).toHaveAttribute("data-pulse");
  expect(screen.getByRole("button", { name: "Retry now" })).toBeEnabled();
});

it("reduced_motion_stops_the_pulse", () => {
  useSettings.getState().setReducedMotion("on");
  render(<OfflineScreen reconnectNow={() => {}} />);
  expect(screen.getByText("trying again…")).not.toHaveAttribute("data-pulse");
});

it("points_at_wsl_and_offers_no_start_button", () => {
  render(<OfflineScreen reconnectNow={() => {}} />);
  expect(screen.getByText(/Check that WSL is open/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /start/i })).not.toBeInTheDocument();
});
