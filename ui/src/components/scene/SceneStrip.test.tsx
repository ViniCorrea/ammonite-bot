import { act, fireEvent, render } from "@testing-library/react";
import type { Scene } from "@/lib/scene";
import { SceneStrip } from "./SceneStrip";

const base: Scene = {
  pose: "fight",
  character: "https://x/men1.png",
  target: "https://x/chicken.png",
  item: null,
  tool: null,
  ground: "https://x/forest.png",
  groundFrom: null,
};
const walk: Scene = { ...base, pose: "move", target: null };
const q = (role: string) => document.querySelector(`[data-role="${role}"]`);
const root = () => document.querySelector("[data-scene]")!;

it("draws the layers of the scene, hidden from screen readers", () => {
  render(<SceneStrip scene={base} kind="fight" still={false} moveMs={0} />);
  expect(root()).toHaveAttribute("aria-hidden", "true");
  expect(root()).toHaveAttribute("data-scene", "fight");
  expect([q("character"), q("target"), q("ground")].every(Boolean)).toBe(true);
});

it("marks itself still for reduced motion and shows only the destination", () => {
  render(<SceneStrip scene={{ ...walk, groundFrom: "https://x/a.png" }} kind="move" still moveMs={5000} />);
  expect(root()).toHaveAttribute("data-still");
  expect(q("ground-from")).toBeNull();
  expect(q("ground")).toHaveAttribute("src", walk.ground!);
});

it("a broken sprite becomes the activity icon, and a new picture recovers", () => {
  const { rerender } = render(<SceneStrip scene={base} kind="fight" still={false} moveMs={0} />);
  fireEvent.error(q("target")!);
  expect(q("character")).toBeNull();
  expect(root().querySelector("svg")).not.toBeNull();
  rerender(<SceneStrip scene={{ ...base, target: "https://x/cow.png" }} kind="fight" still={false} moveMs={0} />);
  expect(q("target")).not.toBeNull();
});

it("a broken map leaves a plain floor and keeps the sprites", () => {
  render(<SceneStrip scene={base} kind="fight" still={false} moveMs={0} />);
  fireEvent.error(q("ground")!);
  expect(q("ground")).toBeNull();
  expect(q("character")).not.toBeNull();
});

it("a walk with no origin fills the strip with the current tile twice", () => {
  render(<SceneStrip scene={walk} kind="move" still={false} moveMs={5000} />);
  expect(q("ground-from")).toHaveAttribute("src", walk.ground!);
});

it("draws a coin when the step has no item picture", () => {
  render(<SceneStrip scene={{ ...base, pose: "deposit", target: null, item: "coin" }} kind="bank" still={false} moveMs={0} />);
  expect(q("item")).not.toBeNull();
});

it("without a character the strip is empty but keeps its height", () => {
  render(<SceneStrip scene={{ ...base, character: null }} kind={null} still={false} moveMs={0} />);
  expect(root().querySelector("img")).toBeNull();
  expect(root()).toHaveClass("scene");
});

it.each([
  ["the network comes back", () => window.dispatchEvent(new Event("online"))],
  ["a minute passes", () => vi.advanceTimersByTime(60_000)],
])("a failed picture is tried again when %s", (_, retry) => {
  vi.useFakeTimers();
  render(<SceneStrip scene={base} kind="fight" still={false} moveMs={0} />);
  fireEvent.error(q("character")!);
  expect(q("character")).toBeNull();
  act(() => void retry());
  expect(q("character")).not.toBeNull();
  vi.useRealTimers();
});
