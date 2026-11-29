import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createSettings, useSettings } from "@/state/settings";
import { resetStores } from "@/test/stores";
import { SplitPane } from "./SplitPane";

beforeEach(resetStores);

const pane = () => <SplitPane id="detail" label="Resize panels" defaultPct={60} left={<p>L</p>} right={<p>R</p>} />;
const size = () => useSettings.getState().splitSizes.detail;
const separator = () => screen.getByRole("separator", { name: "Resize panels" });

it("arrow_keys_resize_and_persist_within_limits", async () => {
  render(pane());
  expect(separator()).toHaveAttribute("aria-valuenow", "60");
  separator().focus();
  await userEvent.keyboard("{ArrowLeft}");
  expect(size()).toBe(58);
  await userEvent.keyboard("{ArrowRight}{ArrowRight}");
  expect(size()).toBe(62);
  expect(separator()).toHaveAttribute("aria-valuenow", "62");
  expect(createSettings(localStorage).getState().splitSizes.detail).toBe(62);
  await userEvent.keyboard("{End}{ArrowRight}");
  expect(size()).toBe(75);
  await userEvent.keyboard("{Home}{ArrowLeft}");
  expect(size()).toBe(30);
});

it("dragging_the_separator_resizes_and_persists_on_release", () => {
  render(pane());
  const root = separator().parentElement!;
  root.getBoundingClientRect = () => ({ left: 100, width: 1000 }) as DOMRect;
  fireEvent.pointerDown(separator(), { button: 0, pointerId: 1, clientX: 700 });
  fireEvent.pointerMove(separator(), { pointerId: 1, clientX: 500 });
  expect(separator()).toHaveAttribute("aria-valuenow", "40");
  fireEvent.pointerUp(separator(), { pointerId: 1, clientX: 500 });
  expect(size()).toBe(40);
  // Solto, mover o ponteiro não redimensiona mais.
  fireEvent.pointerMove(separator(), { pointerId: 1, clientX: 900 });
  expect(separator()).toHaveAttribute("aria-valuenow", "40");
});

it("an_out_of_range_saved_size_is_clamped", () => {
  useSettings.setState({ splitSizes: { detail: 99 } });
  render(pane());
  expect(separator()).toHaveAttribute("aria-valuenow", "75");
});
