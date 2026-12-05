import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { character, snapshot } from "@/demo/fixtures";
import { takeSeen } from "@/lib/away";
import type { Snapshot } from "@/protocol/Snapshot";
import { useAway } from "@/state/away";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { Fleet } from "./Fleet";

beforeEach(() => {
  resetStores();
  useAway.setState({ key: null, from: null });
});

function load(s: Snapshot) {
  act(() => {
    useBot.getState().onSnapshot(s, Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
}

const region = (name: string) => screen.queryByRole("region", { name });

it("attention_and_away_panels_are_hidden_when_there_is_nothing_to_say", () => {
  load(snapshot());
  render(<Fleet />);
  expect(region("Needs attention")).toBeNull();
  expect(region("While you were away")).toBeNull();
});

it("attention_lists_the_problem_and_opens_the_character", async () => {
  const user = userEvent.setup();
  load(snapshot({ characters: [character({ name: "Ayla", stuck: "no progress" })] }));
  render(<Fleet />);
  const panel = region("Needs attention")!;
  expect(panel).toHaveTextContent("Stuck: no progress");
  await user.click(within(panel).getByRole("button", { name: /Ayla/ }));
  expect(useSettings.getState().detailCharacter).toBe("Ayla");
});

it("away_panel_shows_what_changed_and_can_be_dismissed", async () => {
  const user = userEvent.setup();
  load(snapshot({ characters: [character({ level: 12 })] }));
  const before = takeSeen(useBot.getState().data!, Date.parse("2026-11-29T08:00:00Z"))!;
  useAway.setState({
    from: { ...before, points: before.points - 3, characters: { Ayla: { ...before.characters.Ayla, level: 10 } } },
  });
  render(<Fleet />);
  const panel = region("While you were away")!;
  expect(panel).toHaveTextContent("+3 achievement points");
  expect(panel).toHaveTextContent("Ayla: level 10 → 12");
  await user.click(within(panel).getByRole("button", { name: "Dismiss" }));
  expect(region("While you were away")).toBeNull();
});

it("away_panel_says_when_nothing_changed", () => {
  load(snapshot());
  useAway.setState({ from: takeSeen(useBot.getState().data!, 0) });
  render(<Fleet />);
  expect(region("While you were away")).toHaveTextContent("Nothing changed");
});
