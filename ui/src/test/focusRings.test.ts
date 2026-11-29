// No Tailwind 4, `outline-none` zera `--tw-outline-style`, e `focus-visible:outline-2` lê essa
// variável: o anel de foco some. O jsdom não aplica CSS, então a guarda é no código-fonte.
const sources = import.meta.glob(["/src/**/*.tsx", "!/src/components/ui/**", "!/src/**/*.test.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

it("no_class_list_hides_its_own_focus_ring", () => {
  expect(Object.keys(sources).length).toBeGreaterThan(5);
  const offenders = Object.entries(sources).flatMap(([file, text]) =>
    (text.match(/"[^"]*"/g) ?? [])
      .filter((cls) => /(^|\s|")outline-none\b/.test(cls) && cls.includes("focus-visible:outline"))
      .map((cls) => `${file}: ${cls}`),
  );
  expect(offenders).toEqual([]);
});

it("custom_focus_rings_name_a_style", () => {
  // `outline-2` sozinho depende de nada ter mexido no estilo; `outline-solid` o fixa.
  const missing = Object.entries(sources).flatMap(([file, text]) =>
    (text.match(/"[^"]*focus-visible:outline-2[^"]*"/g) ?? [])
      .filter((cls) => !cls.includes("focus-visible:outline-solid"))
      .map((cls) => `${file}: ${cls}`),
  );
  expect(missing).toEqual([]);
});
