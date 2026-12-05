import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { character, event, snapshot } from "@/demo/fixtures";
import type { Event } from "@/protocol/Event";
import type { StepInfo } from "@/protocol/StepInfo";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { Activity } from "./Activity";

const stepInfo = (over: Partial<StepInfo> = {}): StepInfo => ({
  tick: 1,
  kind: "fight",
  label: "Fight",
  decision: "Fight",
  item: null,
  flow: null,
  ...over,
});

const stepFinished = (
  seq: number,
  name: string,
  over: { step?: Partial<StepInfo>; ok?: boolean; error_code?: number | null; message?: string | null } = {},
): Event =>
  event(seq, {
    kind: "StepFinished",
    character: name,
    step: stepInfo(over.step),
    ok: over.ok ?? true,
    error_code: over.error_code ?? null,
    message: over.message ?? null,
  });

const logLine = (seq: number, name: string | null, line: string): Event =>
  event(seq, { kind: "Log", character: name, line });

const achievement = (seq: number, code: string, points = 1): Event =>
  event(seq, { kind: "AchievementEarned", code, points });

function seed(events: Event[], names = ["Ayla", "Brom"]) {
  const now = Date.now();
  act(() => {
    useBot.getState().onSnapshot(
      snapshot({
        seq: events.length + 1,
        characters: names.map((name) => character({ name })),
        recent_events: events,
      }),
      now,
    );
    useBot.getState().onConn({ phase: "live" }, now);
  });
  useSettings.setState({ reducedMotion: "on", workspace: "activity" });
}

beforeEach(() => {
  resetStores();
});

it("renders_steps_logs_and_achievements_in_feed", () => {
  seed([
    stepFinished(1, "Ayla", { step: { kind: "fight", label: "Fight", decision: "Fight", item: null, flow: null }, ok: true }),
    stepFinished(2, "Brom", {
      step: { kind: "gather", label: "Gather", decision: "Gather", item: null, flow: null },
      ok: false,
      error_code: 497,
      message: "inventory full",
    }),
    logLine(3, "Ayla", "tick 12 concluído"),
    logLine(4, null, "plano atualizado em 14 ms"),
    achievement(5, "first_blood", 5),
  ]);

  const { container } = render(<Activity />);
  const rows = container.querySelectorAll("[data-feed-row]");
  expect(rows).toHaveLength(5);

  expect(rows[0]).toHaveTextContent("Ayla");
  expect(rows[0]).toHaveTextContent("Fight");

  expect(rows[1]).toHaveTextContent("Brom");
  expect(rows[1]).toHaveTextContent("Gather");
  expect(rows[1]).toHaveTextContent("497 · inventory full");

  const charLog = within(rows[2] as HTMLElement).getByText("tick 12 concluído");
  expect(charLog).toHaveAttribute("data-selectable");

  const sysLog = within(rows[3] as HTMLElement).getByText("plano atualizado em 14 ms");
  expect(sysLog).toHaveAttribute("data-selectable");
  expect(rows[3]).toHaveTextContent("System");

  expect(rows[4]).toHaveTextContent("First blood");
  expect(rows[4]).toHaveTextContent("+5 pts");

  expect(container.textContent).not.toMatch(/NaN|undefined|Infinity/);
});

it("filters_by_character_kind_errors_and_accent_insensitive_search", async () => {
  const user = userEvent.setup();
  seed([
    stepFinished(1, "Ayla", { step: { label: "Fight" }, ok: true }),
    stepFinished(2, "Brom", { step: { label: "Gather" }, ok: false, error_code: 497, message: "inventory full" }),
    logLine(3, "Ayla", "worker entrou em pânico no tick 9"),
    logLine(4, null, "plano atualizado"),
    achievement(5, "first_blood", 1),
  ]);

  const { container } = render(<Activity />);
  const rows = () => container.querySelectorAll("[data-feed-row]");
  expect(rows()).toHaveLength(5);
  expect(screen.queryByRole("button", { name: "Clear filters" })).toBeNull();

  // Filtro de personagem pelo menu suspenso.
  await user.click(screen.getByRole("button", { name: "Filter by character" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "Brom" }));
  expect(rows()).toHaveLength(1);
  expect(rows()[0]).toHaveTextContent("Brom");

  // Sistema seleciona logs sem personagem e conquistas.
  await user.click(screen.getByRole("button", { name: "Filter by character" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "System" }));
  expect(rows()).toHaveLength(2);

  // Volta para todos os personagens.
  await user.click(screen.getByRole("button", { name: "Filter by character" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "All characters" }));
  expect(rows()).toHaveLength(5);

  // Filtro por tipo de evento (radiogroup).
  await user.click(screen.getByRole("radio", { name: "Steps" }));
  expect(rows()).toHaveLength(2);
  await user.click(screen.getByRole("radio", { name: "Logs" }));
  expect(rows()).toHaveLength(2);
  await user.click(screen.getByRole("radio", { name: "Achievements" }));
  expect(rows()).toHaveLength(1);
  await user.click(screen.getByRole("radio", { name: "All" }));
  expect(rows()).toHaveLength(5);

  // Somente erros (toggle aria-pressed).
  const errorsBtn = screen.getByRole("button", { name: "Errors only" });
  expect(errorsBtn).toHaveAttribute("aria-pressed", "false");
  await user.click(errorsBtn);
  expect(errorsBtn).toHaveAttribute("aria-pressed", "true");
  expect(rows()).toHaveLength(2);

  // Busca sem acento ("panico" encontra "pânico").
  await user.type(screen.getByRole("searchbox"), "panico");
  expect(rows()).toHaveLength(1);
  expect(rows()[0]).toHaveTextContent("worker entrou em pânico no tick 9");

  // Limpar filtros volta tudo ao estado inicial.
  await user.click(screen.getByRole("button", { name: "Clear filters" }));
  expect(rows()).toHaveLength(5);
  expect(errorsBtn).toHaveAttribute("aria-pressed", "false");
  expect(screen.getByRole("searchbox")).toHaveValue("");
  expect(screen.queryByRole("button", { name: "Clear filters" })).toBeNull();

  // Clicar no selo de personagem de uma linha alterna o filtro daquele personagem.
  const aylaPill = within(rows()[0] as HTMLElement).getByRole("button", { name: "Ayla" });
  await user.click(aylaPill);
  expect(rows()).toHaveLength(2);
  const activeAylaPill = within(rows()[0] as HTMLElement).getByRole("button", { name: "Ayla" });
  await user.click(activeAylaPill);
  expect(rows()).toHaveLength(5);
});

it("pauses_autoscroll_when_scrolled_up_and_shows_new_items_pill", async () => {
  const user = userEvent.setup();
  const initial = Array.from({ length: 20 }, (_, i) => logLine(i + 1, "Ayla", `linha inicial ${i + 1}`));
  seed(initial);

  render(<Activity />);
  const scroller = screen.getByTestId("activity-scroll");

  // Simula rolagem para longe do final.
  Object.defineProperty(scroller, "scrollHeight", { value: 2000, configurable: true });
  Object.defineProperty(scroller, "clientHeight", { value: 400, configurable: true });
  scroller.scrollTop = 100;
  fireEvent.scroll(scroller);

  // Chegam 3 eventos ao vivo enquanto a rolagem automática está pausada.
  const now = Date.now();
  act(() => {
    useBot.getState().onEvent(logLine(21, "Ayla", "evento vivo 21"), now);
    useBot.getState().onEvent(logLine(22, "Brom", "evento vivo 22"), now + 100);
    useBot.getState().onEvent(logLine(23, null, "evento vivo 23"), now + 200);
  });

  const pill = screen.getByRole("button", { name: /\+3/ });
  expect(pill).toBeInTheDocument();

  // Clicar na pílula retoma a rolagem automática e esconde o aviso.
  await user.click(pill);
  expect(screen.queryByRole("button", { name: /\+3/ })).toBeNull();
  expect(screen.queryByRole("button", { name: /Jump to latest/ })).toBeNull();
});

it("virtualizes_large_feed_without_rendering_all_rows", () => {
  const events = Array.from({ length: 2_000 }, (_, i) => logLine(i + 1, "Ayla", `log #${i + 1}`));
  seed(events);

  const { container } = render(<Activity />);
  const renderedRows = container.querySelectorAll("[data-feed-row]");
  expect(renderedRows.length).toBeGreaterThan(0);
  expect(renderedRows.length).toBeLessThan(80);
  expect(screen.getByTestId("feed-count")).toHaveTextContent("2,000");
});

it("renders_pt_br_copy_cleanly", () => {
  seed([
    stepFinished(1, "Ayla", { step: { kind: "fight", label: "Level up", decision: "Fight", item: null, flow: null }, ok: false }),
    logLine(2, null, "plano atualizado"),
    achievement(3, "first_blood", 1),
  ]);
  act(() => useSettings.getState().setLanguage("pt-BR"));

  const { container } = render(<Activity />);

  expect(screen.getByPlaceholderText("Buscar na atividade…")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Filtrar por personagem" })).toHaveTextContent("Todos os personagens");
  for (const label of ["Todos", "Passos", "Logs", "Conquistas"]) {
    expect(screen.getByRole("radio", { name: label })).toBeInTheDocument();
  }
  expect(screen.getByRole("button", { name: "Somente erros" })).toBeInTheDocument();
  expect(screen.getByTestId("feed-count")).toHaveTextContent("3 eventos");
  expect(container).toHaveTextContent("Subir de nível");
  expect(container).toHaveTextContent("Sistema");
  expect(container).toHaveTextContent("Conquista obtida: First blood (+1 pt)");

  // Nenhum vazamento dos rótulos em inglês da tela.
  expect(container.textContent).not.toMatch(/All characters|Errors only|Achievements|Steps|Search feed|\bevents\b/);
});

it("omits_empty_message_without_trailing_separator_on_failed_steps", () => {
  seed([
    stepFinished(1, "Brom", {
      step: { kind: "gather", label: "Gather", decision: "Gather", item: null, flow: null },
      ok: false,
      error_code: 497,
      message: "",
    }),
    stepFinished(2, "Ayla", {
      step: { kind: "fight", label: "Fight", decision: "Fight", item: null, flow: null },
      ok: false,
      error_code: null,
      message: "",
    }),
  ]);

  const { container } = render(<Activity />);
  const rows = container.querySelectorAll("[data-feed-row]");
  expect(rows).toHaveLength(2);
  expect(rows[0]).toHaveTextContent("497");
  expect(rows[0].textContent).not.toContain("·");
  expect(rows[1].querySelector("[data-selectable]")).toBeNull();
});

it("hides_resume_pill_and_resets_pause_on_empty_filter_or_bot_restart_seq_reset", async () => {
  const user = userEvent.setup();
  const initial = Array.from({ length: 20 }, (_, i) => logLine(i + 1, "Ayla", `linha ${i + 1}`));
  seed(initial);

  render(<Activity />);
  const scroller = screen.getByTestId("activity-scroll");
  Object.defineProperty(scroller, "scrollHeight", { value: 2000, configurable: true });
  Object.defineProperty(scroller, "clientHeight", { value: 400, configurable: true });
  scroller.scrollTop = 100;
  fireEvent.scroll(scroller);

  expect(screen.getByRole("button", { name: /Jump to latest/ })).toBeInTheDocument();

  // Filtro que zera a lista esconde a pílula e reinicia o estado de pausa.
  await user.type(screen.getByRole("searchbox"), "inexistente");
  expect(screen.queryByRole("button", { name: /Jump to latest/ })).toBeNull();

  // Ao limpar o filtro, a pausa não volta presa.
  await user.click(screen.getByRole("button", { name: "Clear filters" }));
  expect(screen.queryByRole("button", { name: /Jump to latest/ })).toBeNull();

  // Pausa novamente e simula reinício do bot com novo snapshot de seq menor que pausedAtSeq.
  scroller.scrollTop = 100;
  fireEvent.scroll(scroller);
  expect(screen.getByRole("button", { name: /Jump to latest/ })).toBeInTheDocument();

  const now = Date.now();
  act(() => {
    useBot.getState().onSnapshot(
      snapshot({
        seq: 3,
        characters: [character({ name: "Ayla" })],
        recent_events: [logLine(1, "Ayla", "reiniciado 1"), logLine(2, "Ayla", "reiniciado 2")],
      }),
      now,
    );
  });
  expect(screen.queryByRole("button", { name: /Jump to latest/ })).toBeNull();
});
