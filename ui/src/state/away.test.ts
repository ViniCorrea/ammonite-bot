import { character, snapshot } from "@/demo/fixtures";
import { fromSnapshot } from "@/state/reducer";
import { AWAY_MS, useAway } from "./away";

const T0 = Date.parse("2026-11-29T08:00:00Z");
const data = (level: number) =>
  fromSnapshot(snapshot({ characters: [character({ level })] }), { local: T0, bot: T0 });

beforeEach(() => {
  localStorage.clear();
  useAway.setState({ key: null, from: null });
});

it("a_long_absence_keeps_the_old_baseline_until_dismissed", () => {
  const { check } = useAway.getState();
  check("k", data(10), T0);
  expect(useAway.getState().from).toBeNull();
  check("k", data(11), T0 + AWAY_MS);
  expect(useAway.getState().from?.at).toBe(T0);
  // Uma segunda ausência sem dispensar o resumo não perde o começo.
  check("k", data(12), T0 + AWAY_MS * 3);
  expect(useAway.getState().from?.at).toBe(T0);
  useAway.getState().dismiss();
  expect(useAway.getState().from).toBeNull();
  check("k", data(12), T0 + AWAY_MS * 3 + 30_000);
  expect(useAway.getState().from).toBeNull();
});

it("short_gaps_only_move_the_baseline", () => {
  const { check } = useAway.getState();
  check("k", data(10), T0);
  check("k", data(10), T0 + AWAY_MS - 1);
  check("k", data(10), T0 + AWAY_MS + 1);
  expect(useAway.getState().from).toBeNull();
});

it("the_baseline_and_the_pending_summary_survive_a_reload", () => {
  useAway.getState().check("k", data(10), T0);
  useAway.setState({ key: null, from: null });
  useAway.getState().check("k", data(11), T0 + AWAY_MS);
  expect(useAway.getState().from?.at).toBe(T0);
  useAway.setState({ key: null, from: null });
  useAway.getState().check("k", data(11), T0 + AWAY_MS + 1_000);
  expect(useAway.getState().from?.at).toBe(T0);
});

it("each_bot_has_its_own_memory_and_corrupted_storage_is_ignored", () => {
  useAway.getState().check("a", data(10), T0);
  useAway.getState().check("b", data(10), T0 + AWAY_MS);
  expect(useAway.getState().from).toBeNull();
  localStorage.setItem("artifacts-control.away.c", "{nope");
  useAway.getState().check("c", data(10), T0);
  expect(useAway.getState().from).toBeNull();
});
