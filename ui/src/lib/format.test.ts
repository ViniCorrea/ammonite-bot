import { duration, humanize, integer, pointsPerHour, readable, unblockHeadline } from "./format";

it("duration_picks_the_two_largest_units", () => {
  expect(duration(45)).toBe("45s");
  expect(duration(765)).toBe("12m");
  expect(duration(71_436)).toBe("19h 50m");
  expect(duration(630_703)).toBe("7d 7h");
  expect(duration(3_600)).toBe("1h 0m");
});

it("duration_never_shows_a_broken_number", () => {
  expect(duration(-5)).toBe("0s");
  expect(duration(Number.NaN)).toBe("—");
  expect(duration(Number.POSITIVE_INFINITY)).toBe("—");
});

it("points_per_hour_keeps_tiny_rates_visible", () => {
  expect(pointsPerHour(0)).toBe("0");
  expect(pointsPerHour(0.004)).toBe("<0.01");
  expect(pointsPerHour(0.19)).toBe("0.19");
  expect(pointsPerHour(1.6)).toBe("1.60");
  expect(pointsPerHour(Number.NaN)).toBe("—");
});

it("integer_groups_thousands", () => {
  expect(integer(12_480)).toBe("12,480");
  expect(integer(2_359.6)).toBe("2,360");
  expect(integer(Number.NaN)).toBe("—");
});

it("humanize_and_readable", () => {
  expect(humanize("art_of_teleportation")).toBe("Art of teleportation");
  expect(humanize("")).toBe("");
  expect(readable("Craft copper_bar")).toBe("Craft copper bar");
});

it("unblock_headline_reads_the_bots_prerequisites", () => {
  expect(unblockHeadline("Vang to level 16", "Vang")).toBe("Reach level 16");
  expect(unblockHeadline("Vang_Miner mining to level 13", "Vang_Miner")).toBe("Train mining to level 13");
  expect(unblockHeadline("Gear for Vang_Blade against skeleton_mage", "Vang_Blade")).toBe("Gear up to beat skeleton mage");
  // Nome com caracteres especiais de regex não pode quebrar a leitura.
  expect(unblockHeadline("A.b to level 3", "A.b")).toBe("Reach level 3");
  expect(unblockHeadline("Axb to level 3", "A.b")).toBe("Axb to level 3");
  // Formato desconhecido passa adiante, só sem sublinhados.
  expect(unblockHeadline("Unlock some_thing", "Vang")).toBe("Unlock some thing");
});

it("formats_numbers_durations_and_prerequisites_in_portuguese", () => {
  expect(integer(15_155, "pt-BR")).toBe("15.155");
  expect(pointsPerHour(0.19, "pt-BR")).toBe("0,19");
  expect(pointsPerHour(0.004, "pt-BR")).toBe("<0,01");
  expect(pointsPerHour(1.6, "pt-BR")).toBe("1,60");
  expect(duration(45, "pt-BR")).toBe("45 s");
  expect(duration(765, "pt-BR")).toBe("12 min");
  expect(duration(71_436, "pt-BR")).toBe("19 h 50 min");
  expect(duration(630_703, "pt-BR")).toBe("7 d 7 h");
  expect(unblockHeadline("Vang to level 16", "Vang", "pt-BR")).toBe("Alcançar o nível 16");
  expect(unblockHeadline("Vang_Miner mining to level 13", "Vang_Miner", "pt-BR")).toBe("Treinar mining até o nível 13");
  expect(unblockHeadline("Gear for Vang_Blade against skeleton_mage", "Vang_Blade", "pt-BR")).toBe(
    "Equipar-se para vencer skeleton mage",
  );
});
