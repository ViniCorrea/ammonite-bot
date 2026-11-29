import { clockTime, connLabel, failMessage, rateLeftPct, uptime } from "./status";

it("rate_left_is_the_smallest_hourly_margin", () => {
  expect(
    rateLeftPct([
      { bucket: "action", used: 39, limit: 3950 },
      { bucket: "data", used: 790, limit: 1580 },
    ]),
  ).toBe(50);
});

it("rate_left_is_null_without_usable_buckets", () => {
  expect(rateLeftPct([])).toBeNull();
  expect(rateLeftPct([{ bucket: "action", used: 3, limit: 0 }])).toBeNull();
});

it("rate_left_skips_zero_limits_and_stays_in_range", () => {
  expect(
    rateLeftPct([
      { bucket: "action", used: 3, limit: 0 },
      { bucket: "data", used: 2000, limit: 1580 },
    ]),
  ).toBe(0);
});

it("uptime_reads_like_a_person_would_say_it", () => {
  expect(uptime(30_000)).toBe("<1m");
  expect(uptime(12 * 60_000)).toBe("12m");
  expect(uptime((3 * 60 + 12) * 60_000)).toBe("3h 12m");
  expect(uptime((50 * 60 + 5) * 60_000)).toBe("2d 2h");
  expect(uptime(-5)).toBe("<1m");
});

it("clock_time_is_24h_with_seconds", () => {
  expect(clockTime(new Date(2026, 10, 29, 9, 3, 7).getTime())).toBe("09:03:07");
});

it("fail_messages_are_exact", () => {
  const url = "http://localhost:7878";
  expect(failMessage("unreachable", url)).toBe("Bot not reachable at http://localhost:7878. Is it running with --ui?");
  expect(failMessage("origin_refused", url)).toBe(
    "The bot refused this page's address. Open the app at http://localhost:5173, or add this address to ARTIFACTSMMO_UI_ORIGINS.",
  );
  expect(failMessage("unauthorized", url)).toBe("Wrong or missing token. Check the connection settings.");
  expect(failMessage("ws_refused", url)).toBe("The bot refused the live connection (too many open sessions?).");
  expect(failMessage("lost", url)).toBe("Connection lost.");
  expect(failMessage("timeout", url)).toBe("The bot stopped answering.");
});

it("conn_label_tells_reconnecting_from_first_connect", () => {
  expect(connLabel({ phase: "live" }, true)).toBe("Connected");
  expect(connLabel({ phase: "connecting" }, false)).toBe("Connecting");
  expect(connLabel({ phase: "connecting" }, true)).toBe("Reconnecting");
  expect(connLabel({ phase: "connecting", reason: "lost" }, false)).toBe("Reconnecting");
  expect(connLabel({ phase: "down", reason: "lost" }, true)).toBe("Offline");
  expect(connLabel({ phase: "incompatible", botVersion: 1 }, false)).toBe("Incompatible");
});

it("uptime_fail_messages_and_conn_labels_support_portuguese", () => {
  expect(uptime(30_000, "pt-BR")).toBe("<1 min");
  expect(uptime(12 * 60_000, "pt-BR")).toBe("12 min");
  expect(uptime((3 * 60 + 12) * 60_000, "pt-BR")).toBe("3 h 12 min");
  expect(uptime((50 * 60 + 5) * 60_000, "pt-BR")).toBe("2 d 2 h");
  expect(failMessage("lost", "http://localhost:7878", "pt-BR")).toBe("Conexão perdida.");
  expect(failMessage("unreachable", "http://localhost:7878", "pt-BR")).toBe(
    "Bot inacessível em http://localhost:7878. Ele está rodando com --ui?",
  );
  expect(connLabel({ phase: "live" }, true, "pt-BR")).toBe("Conectado");
  expect(connLabel({ phase: "connecting" }, true, "pt-BR")).toBe("Reconectando");
  expect(connLabel({ phase: "down", reason: "lost" }, true, "pt-BR")).toBe("Desconectado");
});
