import { render, screen } from "@testing-library/react";
import { PROTOCOL_VERSION } from "@/connection/version";
import { snapshot } from "@/demo/fixtures";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { StatusBar } from "./StatusBar";

const NOW = Date.now();
const hello = {
  protocol_version: PROTOCOL_VERSION,
  bot_version: "0.1.0",
  started_at: new Date(NOW - (3 * 60 + 12) * 60_000 - 5_000).toISOString(),
  server_time: new Date(NOW).toISOString(),
};

function live(latency: number | null, state: "running" | "stopped" = "running") {
  const bot = useBot.getState();
  bot.onHello(hello, NOW);
  bot.onSnapshot(
    snapshot({
      bot: { state, since: new Date(NOW - (2 * 60 + 5) * 60_000 - 5_000).toISOString(), ended: null },
      account: { ...snapshot().account, tick: 1240 },
      health: {
        errors_by_code: [],
        rate: [
          { bucket: "action", used: 39, limit: 3950 },
          { bucket: "data", used: 790, limit: 1580 },
        ],
        latency_ms: latency,
        samples: [],
        circuit_breaker_trips: [],
        circuit_breaker_total: 0,
      },
    }),
    NOW,
  );
  bot.onConn({ phase: "live" }, NOW);
}

beforeEach(resetStores);

it("shows_connection_tick_budget_latency_and_uptime", () => {
  live(142);
  render(<StatusBar />);
  expect(screen.getByText("Connected")).toBeInTheDocument();
  expect(screen.getByText("WSL")).toBeInTheDocument();
  expect(screen.getByText("tick 1,240")).toBeInTheDocument();
  expect(screen.getByText("hourly budget 50% left")).toBeInTheDocument();
  expect(screen.getByText("142 ms")).toBeInTheDocument();
  expect(screen.getByText("bot up 2h 5m")).toBeInTheDocument();
});

it("omits_latency_when_unknown", () => {
  live(null);
  render(<StatusBar />);
  expect(screen.queryByText(/ ms$/)).not.toBeInTheDocument();
});

it("omits_everything_it_does_not_know_yet", () => {
  render(<StatusBar />);
  expect(screen.getByText("Connecting")).toBeInTheDocument();
  expect(screen.queryByText(/tick|budget|bot up| ms$/)).not.toBeInTheDocument();
  expect(document.body.textContent).not.toMatch(/NaN|undefined|Infinity/);
});

it("says_reconnecting_while_data_is_stale", () => {
  live(142);
  useBot.getState().onConn({ phase: "connecting", reason: "lost" }, NOW + 1);
  render(<StatusBar />);
  expect(screen.getByText("Reconnecting")).toBeInTheDocument();
  // Sem notícias do bot, o tempo no ar não pode continuar contando.
  expect(screen.queryByText(/bot up/)).not.toBeInTheDocument();
});

it("tags_demo_data", () => {
  live(142);
  render(<StatusBar demo />);
  expect(screen.getByText("Demo data")).toBeInTheDocument();
});

it("claims_no_bot_uptime_while_the_bot_is_stopped", () => {
  live(142, "stopped");
  render(<StatusBar />);
  expect(screen.queryByText(/^bot up/)).not.toBeInTheDocument();
});
