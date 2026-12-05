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
  language: "en" as const,
  go: vi.fn(),
  focusCharacter: vi.fn(),
  setActive: vi.fn(),
  reconnect: vi.fn(),
  setReducedMotion: vi.fn(),
  setLanguage: vi.fn(),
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
    ["goTo", "Go to Fleet", "1"],
    ["goTo", "Go to Planner", "2"],
    ["goTo", "Go to Activity", "3"],
    ["goTo", "Go to Health", "4"],
    ["goTo", "Go to Economy", "5"],
    ["goTo", "Go to History", "6"],
    ["goTo", "Go to Settings", ","],
    ["characters", "Show Ana", undefined],
    ["characters", "Show Bia", undefined],
    ["connection", "Switch to VM", undefined],
    ["connection", "Reconnect now", undefined],
    ["view", "Turn reduced motion on", undefined],
    ["view", "Language: Português (Brasil)", undefined],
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

it("builds_portuguese_commands_and_switches_language", () => {
  const a = args({ language: "pt-BR" });
  const commands = buildCommands(a);
  expect(commands.find((c) => c.id === "go:health")?.label).toBe("Ir para Saúde");
  const langCmd = commands.find((c) => c.id === "language");
  expect(langCmd?.label).toBe("Idioma: English");
  langCmd?.run();
  expect(a.setLanguage).toHaveBeenCalledWith("en");
});

it("offers_steering_commands_in_the_control_group", () => {
  const run = vi.fn();
  const control = { pins: [{ character: "Bia", achievement: "x", objective: 0 }], skips: [], paused: ["Bia"] };
  const steer = { control, run };
  const cmds = buildCommands(args({ steer })).filter((c) => c.group === "control");
  expect(cmds.map((c) => c.label)).toEqual([
    "Re-plan now",
    "Pause Ana",
    "Automatic mode (Ana)",
    "Resume Bia",
    "Automatic mode (Bia)",
    "Unpin (Bia)",
  ]);
  cmds.forEach((c) => c.run());
  expect(run.mock.calls.map(([c]) => c)).toEqual([
    { type: "replan" },
    { type: "pause", character: "Ana" },
    { type: "auto", character: "Ana" },
    { type: "resume", character: "Bia" },
    { type: "auto", character: "Bia" },
    { type: "unpin", character: "Bia" },
  ]);
  const pt = buildCommands(args({ steer, language: "pt-BR" })).filter((c) => c.group === "control");
  expect(pt.map((c) => c.label)).toContain("Retomar Bia");
  expect(pt[0].label).toBe("Replanejar agora");
});

it("without_steering_there_is_no_control_group", () => {
  expect(buildCommands(args()).some((c) => c.group === "control")).toBe(false);
});

it("offers_start_or_stop_without_any_steering", () => {
  const run = vi.fn();
  const base = {
    characters: ["Ayla"], profiles: [], activeId: "", reducedMotion: "off" as const,
    go: () => {}, focusCharacter: () => {}, setActive: () => {}, reconnect: () => {}, setReducedMotion: () => {},
  };
  const control = (bot: { action: "start" | "stop"; run(): void }) =>
    buildCommands({ ...base, bot }).filter((c) => c.group === "control");
  expect(control({ action: "start", run }).map((c) => [c.id, c.label])).toEqual([["bot", "Start bot"]]);
  expect(control({ action: "stop", run }).map((c) => c.label)).toEqual(["Stop bot"]);
  control({ action: "stop", run })[0].run();
  expect(run).toHaveBeenCalledTimes(1);
});
