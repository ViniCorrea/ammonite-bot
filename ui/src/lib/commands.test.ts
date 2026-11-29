import { buildCommands } from "./commands";

const profiles = [
  { id: "wsl", name: "WSL", url: "http://localhost:7878", token: "" },
  { id: "vm", name: "VM", url: "http://vm:7878", token: "" },
];

const args = (over: Partial<Parameters<typeof buildCommands>[0]> = {}) => ({
  characters: ["Ana", "Bia"],
  profiles,
  activeId: "wsl",
  reducedMotion: "off" as const,
  go: vi.fn(),
  focusCharacter: vi.fn(),
  setActive: vi.fn(),
  reconnect: vi.fn(),
  setReducedMotion: vi.fn(),
  ...over,
});

const byLabel = (a: Parameters<typeof buildCommands>[0], label: string) => {
  const found = buildCommands(a).find((c) => c.label === label);
  if (!found) throw new Error(`sem comando "${label}"`);
  return found;
};

it("lists_every_command_in_group_order_with_unique_ids", () => {
  const commands = buildCommands(args());
  expect(commands.map((c) => [c.group, c.label, c.shortcut])).toEqual([
    ["Go to", "Go to Fleet", "1"],
    ["Go to", "Go to Planner", "2"],
    ["Go to", "Go to Activity", "3"],
    ["Go to", "Go to Health", "4"],
    ["Go to", "Go to Settings", ","],
    ["Characters", "Show Ana", undefined],
    ["Characters", "Show Bia", undefined],
    ["Connection", "Switch to VM", undefined],
    ["Connection", "Reconnect now", undefined],
    ["View", "Turn reduced motion on", undefined],
  ]);
  expect(new Set(commands.map((c) => c.id)).size).toBe(commands.length);
});

it("a_character_command_goes_to_fleet_and_focuses_it", () => {
  const a = args();
  byLabel(a, "Show Bia").run();
  expect(a.go).toHaveBeenCalledWith("fleet");
  expect(a.focusCharacter).toHaveBeenCalledWith("Bia");
});

it("only_inactive_profiles_are_offered", () => {
  const a = args({ activeId: "vm" });
  const switches = buildCommands(a).filter((c) => c.label.startsWith("Switch to"));
  expect(switches.map((c) => c.label)).toEqual(["Switch to WSL"]);
  switches[0].run();
  expect(a.setActive).toHaveBeenCalledWith("wsl");
});

it("reconnect_and_motion_call_through", () => {
  const a = args({ reducedMotion: "on" });
  byLabel(a, "Reconnect now").run();
  expect(a.reconnect).toHaveBeenCalledOnce();
  byLabel(a, "Turn reduced motion off").run();
  expect(a.setReducedMotion).toHaveBeenCalledWith("off");
});
