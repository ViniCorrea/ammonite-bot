import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { character, event, snapshot } from "@/demo/fixtures";
import type { Event } from "@/protocol/Event";
import type { HealthView } from "@/protocol/HealthView";
import type { Hello } from "@/protocol/Hello";
import type { Snapshot } from "@/protocol/Snapshot";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { Health } from "./Health";

const NOW = Date.parse("2026-11-29T12:00:00.000Z");
const iso = (ms: number) => new Date(ms).toISOString();

function seed(over: { hello?: Partial<Hello>; snap?: Partial<Snapshot> } = {}) {
  vi.setSystemTime(NOW);
  act(() => {
    useBot.getState().onHello(
      {
        protocol_version: 4,
        bot_version: "0.1.0",
        started_at: iso(NOW - 3 * 3_600_000 - 12 * 60_000),
        server_time: iso(NOW),
        ...over.hello,
      },
      NOW,
    );
    useBot.getState().onSnapshot(snapshot(over.snap), NOW);
    useBot.getState().onConn({ phase: "live" }, NOW);
  });
  useSettings.setState({ reducedMotion: "on", workspace: "health" });
}

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  resetStores();
});

afterEach(() => {
  vi.useRealTimers();
});

it("renders_uptime_versions_supervisor_table_and_trips", () => {
  const health: HealthView = {
    errors_by_code: [
      { code: 499, count: 14 },
      { code: 497, count: 3 },
    ],
    rate: [
      { bucket: "action", used: 400, limit: 4_000 },
      { bucket: "data", used: 200, limit: 1_000 },
    ],
    latency_ms: 142,
    samples: [
      {
        at: iso(NOW - 120_000),
        rate: [
          { bucket: "action", used: 300, limit: 4_000 },
          { bucket: "data", used: 150, limit: 1_000 },
        ],
        latency_ms: 110,
      },
      {
        at: iso(NOW - 60_000),
        rate: [
          { bucket: "action", used: 350, limit: 4_000 },
          { bucket: "data", used: 180, limit: 1_000 },
        ],
        latency_ms: 185,
      },
      {
        at: iso(NOW),
        rate: [
          { bucket: "action", used: 400, limit: 4_000 },
          { bucket: "data", used: 200, limit: 1_000 },
        ],
        latency_ms: 142,
      },
    ],
    circuit_breaker_trips: [
      { at: iso(NOW - 15 * 60_000), character: "Brom", reason: "repeated 500 gateway error" },
      { at: iso(NOW - 5 * 60_000), character: "Brom", reason: "inventory loop detected" },
    ],
    circuit_breaker_total: 4,
  };

  const recentEvents: Event[] = [
    event(
      1,
      {
        kind: "StepFinished",
        character: "Brom",
        step: { tick: 10, kind: "fight", label: "Fight", decision: "Fight", item: null, flow: null },
        ok: false,
        error_code: 499,
        message: "cooldown active",
      },
      iso(NOW - 4 * 60_000),
    ),
  ];

  seed({
    snap: {
      bot: { state: "running", since: iso(NOW - 2 * 3_600_000 - 5 * 60_000), ended: null },
      characters: [
        character({ name: "Ayla", role: "fighter" }),
        character({
          name: "Brom",
          role: "crafter",
          supervisor: {
            state: "sleeping",
            restarts_last_hour: 3,
            next_restart_at: iso(NOW + 120_000),
            reason: "failure",
          },
          stuck: "no progress for 20 ticks",
        }),
        character({
          name: "Cleo",
          role: "miner",
          supervisor: { state: "paused", restarts_last_hour: 0, next_restart_at: null, reason: null },
        }),
        character({
          name: "Dara",
          role: "gatherer",
          supervisor: { state: "given_up", restarts_last_hour: 5, next_restart_at: null, reason: "restart_cap" },
        }),
      ],
      health,
      recent_events: recentEvents,
    },
  });

  const { container } = render(<Health />);

  // KPIs: uptime, versões, total de disparos do circuit-breaker e latência/cota.
  expect(container).toHaveTextContent("2h 5m");
  expect(container).toHaveTextContent("0.1.0");
  expect(container).toHaveTextContent("v4");
  expect(screen.getByTestId("health-trips-total")).toHaveTextContent("4");
  expect(screen.getByTestId("health-trips-total")).toHaveClass("tabular-nums");

  // Tabela do supervisor com reinícios / 5, badge de travado e disparos por personagem.
  const supervisorTable = screen.getByRole("table", { name: "Supervisor stability" });
  expect(within(supervisorTable).getByText("Ayla")).toBeInTheDocument();
  expect(within(supervisorTable).getByText("Brom")).toBeInTheDocument();
  expect(within(supervisorTable).getByText("Cleo")).toBeInTheDocument();
  expect(within(supervisorTable).getByText("Dara")).toBeInTheDocument();
  const restartsCell = within(supervisorTable).getByText("3 / 5");
  expect(restartsCell).toHaveClass("tabular-nums");
  expect(within(supervisorTable).getByText("5 / 5")).toHaveClass("tabular-nums");
  expect(within(supervisorTable).getByText("Stuck")).toBeInTheDocument();

  // Códigos de erro acumulados em tabela com tabular-nums.
  const errorsTable = screen.getByRole("table", { name: "Cumulative API errors" });
  expect(within(errorsTable).getByText("499")).toHaveClass("tabular-nums");
  expect(within(errorsTable).getByText("14")).toHaveClass("tabular-nums");
  expect(within(errorsTable).getByText("497")).toHaveClass("tabular-nums");

  // Painel de disparos recentes com motivo selecionável (mais novo primeiro).
  const latestReason = screen.getByText("inventory loop detected");
  expect(latestReason).toHaveAttribute("data-selectable");
  expect(screen.getByText("repeated 500 gateway error")).toHaveAttribute("data-selectable");

  expect(container.textContent).not.toMatch(/NaN|undefined|Infinity/);
});

it("renders_clean_empty_states_with_sparse_health_data", () => {
  seed({
    snap: {
      health: {
        errors_by_code: [],
        rate: [],
        latency_ms: null,
        samples: [],
        circuit_breaker_trips: [],
        circuit_breaker_total: 0,
      },
      recent_events: [],
    },
  });

  const { container } = render(<Health />);

  expect(container.textContent).not.toMatch(/NaN|undefined|Infinity/);
  expect(screen.getByText("Waiting for more rate samples…")).toBeInTheDocument();
  expect(screen.getByText("Waiting for more latency samples…")).toBeInTheDocument();
  expect(screen.getByText("No API errors recorded")).toBeInTheDocument();
  expect(screen.getByText("No circuit-breaker trips recorded")).toBeInTheDocument();
});

it("clicking_character_row_opens_character_detail", async () => {
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  seed({
    snap: {
      characters: [character({ name: "Ayla", role: "fighter" }), character({ name: "Brom", role: "crafter" })],
    },
  });

  render(<Health />);
  const supervisorTable = screen.getByRole("table", { name: "Supervisor stability" });
  await user.click(within(supervisorTable).getByRole("button", { name: "Brom" }));

  expect(useSettings.getState().detailCharacter).toBe("Brom");
  expect(useSettings.getState().workspace).toBe("fleet");
});

it("renders_pt_br_copy_cleanly", () => {
  seed({
    snap: {
      characters: [character({ name: "Ayla", role: "fighter" })],
      health: {
        errors_by_code: [],
        rate: [],
        latency_ms: null,
        samples: [],
        circuit_breaker_trips: [],
        circuit_breaker_total: 0,
      },
      recent_events: [],
    },
  });
  act(() => useSettings.getState().setLanguage("pt-BR"));

  const { container } = render(<Health />);

  expect(screen.getByText("Tempo no ar")).toBeInTheDocument();
  expect(screen.getByText("Versões")).toBeInTheDocument();
  expect(screen.getByText("Estabilidade do supervisor")).toBeInTheDocument();
  expect(screen.getByText("Lutador")).toBeInTheDocument();
  expect(screen.getByText("Aguardando mais amostras de cota…")).toBeInTheDocument();
  expect(screen.getByText("Aguardando mais amostras de latência…")).toBeInTheDocument();
  expect(screen.getByText("Nenhum erro de API registrado")).toBeInTheDocument();
  expect(screen.getByText("Nenhum disparo do circuit-breaker registrado")).toBeInTheDocument();

  // Sem vazamento de rótulos em inglês da tela de Saúde.
  expect(container.textContent).not.toMatch(
    /Bot uptime|Supervisor stability|Waiting for more|No API errors|No circuit-breaker trips/,
  );
});

it("includes_fresh_errors_at_exact_minute_boundary_and_sorts_invalid_trip_timestamps_last", () => {
  // NOW está exatamente na virada do minuto (12:00:00.000Z); um erro em 12:00:05.000Z não pode cair fora da janela.
  const freshError = event(
    1,
    {
      kind: "StepFinished",
      character: "Ayla",
      step: { tick: 1, kind: "fight", label: "Fight", decision: "Fight", item: null, flow: null },
      ok: false,
      error_code: 503,
      message: "service unavailable",
    },
    iso(NOW + 5_000),
  );

  seed({
    snap: {
      characters: [character({ name: "Ayla", role: "fighter" })],
      health: {
        errors_by_code: [{ code: 503, count: 1 }],
        rate: [],
        latency_ms: null,
        samples: [],
        circuit_breaker_trips: [
          { at: "not-a-date", character: "Ghost", reason: "corrupt timestamp" },
          { at: iso(NOW - 10 * 60_000), character: "Brom", reason: "older valid trip" },
          { at: "also-bad", character: "Echo", reason: "second corrupt timestamp" },
          { at: iso(NOW - 2 * 60_000), character: "Ayla", reason: "newest valid trip" },
        ],
        circuit_breaker_total: 4,
      },
      recent_events: [freshError],
    },
  });

  render(<Health />);

  // Erro recém-chegado após a virada exata do minuto entra no gráfico (não cai no estado vazio da última hora).
  expect(screen.queryByText("No API errors in the last hour")).toBeNull();

  // Disparos válidos ficam ordenados do mais novo ao mais antigo, com timestamps inválidos ao final.
  const items = screen.getAllByRole("listitem");
  expect(items.map((el) => el.textContent)).toEqual([
    expect.stringContaining("newest valid trip"),
    expect.stringContaining("older valid trip"),
    expect.stringContaining("corrupt timestamp"),
    expect.stringContaining("second corrupt timestamp"),
  ]);
  // O KPI de último disparo mostra o disparo válido mais recente ("Ayla"), não o inválido.
  expect(screen.getByText(/Ayla · /)).toBeInTheDocument();
});

it("claims_no_bot_uptime_while_the_bot_is_stopped", () => {
  seed({ snap: { bot: { state: "stopped", since: iso(NOW - 3_600_000), ended: null } } });
  const { container } = render(<Health />);
  expect(container).toHaveTextContent("Bot uptime");
  expect(container).not.toHaveTextContent("3h 12m");
  expect(container).not.toHaveTextContent("started at");
});
