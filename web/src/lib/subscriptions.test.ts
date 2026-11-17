import { describe, expect, it } from "vitest";
import type { SubscriptionUnavailable } from "../bindings/SubscriptionUnavailable";
import { subscriptionLimit, subscriptionRow } from "../test-data";
import {
  accountText,
  limitGauge,
  mostLoadedLimit,
  rowContent,
  unavailableText,
  OPENCODE_TRACKING_CONSENT,
} from "./subscriptions";

/** The RFC 3339 instant of a wall-clock time in the browser's own time zone,
 * so that the expected "HH:MM" does not depend on where the test runs. */
function local(
  month: number,
  day: number,
  hour: number,
  minute: number,
): string {
  return new Date(2026, month - 1, day, hour, minute).toISOString();
}

const NOW = new Date(2026, 9, 30, 10, 0);

describe("unavailableText", () => {
  it.each<[string, SubscriptionUnavailable, string]>([
    [
      "stale",
      { kind: "stale", fetched_at: local(10, 28, 8, 5) },
      "unknown: no recent measurement: Claude Code has not refreshed it since 2026-10-28 08:05",
    ],
    [
      "token_expired",
      { kind: "token_expired", expired_at: local(10, 30, 7, 9) },
      "unknown: OpenCode's token expired at 07:09, run OpenCode to renew it",
    ],
    [
      "refused",
      { kind: "refused", status: 403 },
      "unknown: refused by Anthropic (403)",
    ],
    [
      "rate_limited",
      { kind: "rate_limited", retry_at: local(10, 30, 10, 7) },
      "unknown: rate limited by Anthropic, no check before 10:07",
    ],
    [
      "no_cache",
      { kind: "no_cache" },
      "unknown: Claude Code has not cached a measurement yet",
    ],
    [
      "no_credential",
      { kind: "no_credential" },
      "unknown: OpenCode has no Claude OAuth credential",
    ],
    [
      "unreadable",
      { kind: "unreadable", detail: "opencode.db is unreadable" },
      "unknown: opencode.db is unreadable",
    ],
  ])("writes the %s reason", (_kind, unavailable, expected) => {
    expect(unavailableText(unavailable)).toBe(expected);
  });
});

describe("rowContent", () => {
  it("shows nothing for a Source that is not tracked", () => {
    const row = subscriptionRow({
      tracked: false,
      account: null,
      measured_at: null,
      limits: [],
    });

    expect(rowContent(row)).toEqual({ kind: "untracked" });
  });

  it("says it is measuring a tracked Source with no measurement and no reason yet", () => {
    const row = subscriptionRow({
      account: null,
      measured_at: null,
      limits: [],
    });

    expect(rowContent(row)).toEqual({ kind: "text", text: "measuring…" });
  });

  it("says no limit is reported for a measurement without any recognised limit", () => {
    const row = subscriptionRow({ limits: [] });

    expect(rowContent(row)).toEqual({
      kind: "text",
      text: "no limit reported for this account",
    });
  });

  it('shows "unknown: <reason>" instead of limits when the measurement is unavailable', () => {
    const row = subscriptionRow({
      limits: [],
      unavailable: { kind: "refused", status: 401 },
    });

    expect(rowContent(row)).toEqual({
      kind: "text",
      text: "unknown: refused by Anthropic (401)",
    });
  });

  it("shows the limits, in the order given, of a measured Source", () => {
    const limits = [
      subscriptionLimit(),
      subscriptionLimit({ id: "seven_day", label: "Weekly" }),
    ];

    expect(rowContent(subscriptionRow({ limits }))).toEqual({
      kind: "limits",
      limits,
    });
  });
});

describe("accountText", () => {
  it("joins the email, the organization and the account type", () => {
    expect(
      accountText({
        email: "dev@example.com",
        organization_name: "Example Org",
        organization_type: "claude_max",
      }),
    ).toBe("dev@example.com · Example Org · claude_max");
  });

  it("leaves out what the account does not give, and is null when it gives nothing", () => {
    expect(
      accountText({
        email: null,
        organization_name: "Example Org",
        organization_type: null,
      }),
    ).toBe("Example Org");
    expect(
      accountText({
        email: null,
        organization_name: null,
        organization_type: null,
      }),
    ).toBeNull();
    expect(accountText(null)).toBeNull();
  });
});

describe("limitGauge", () => {
  it("reads a window as a whole percentage with its reset time, coloured by thirds of the fraction used", () => {
    const gauge = limitGauge(
      subscriptionLimit({
        used_fraction: 0.25,
        resets_at: local(10, 30, 14, 30),
      }),
      NOW,
    );

    expect(gauge).toEqual({
      label: "5-hour window",
      figure: "25%",
      fill: 25,
      level: "success",
      note: "resets 14:30",
      faded: false,
    });
  });

  it.each([
    [0.32, "success"],
    [0.34, "warning"],
    [0.66, "warning"],
    [0.67, "error"],
    [1, "error"],
  ] as const)(
    "puts a window used at %s in the %s third",
    (used_fraction, level) => {
      expect(limitGauge(subscriptionLimit({ used_fraction }), NOW).level).toBe(
        level,
      );
    },
  );

  it("names the day of a reset that is not today", () => {
    const gauge = limitGauge(
      subscriptionLimit({ resets_at: local(11, 2, 9, 0) }),
      NOW,
    );

    expect(gauge.note).toBe("resets 2026-11-02 09:00");
  });

  it("reads a spend as an amount over its limit in its currency, with no reset time when the data gives none", () => {
    const gauge = limitGauge(
      subscriptionLimit({
        id: "extra_usage",
        label: "Monthly spend",
        kind: "spend",
        used_fraction: null,
        resets_at: null,
        used_amount: 352.63,
        limit_amount: 400,
        currency: "USD",
      }),
      NOW,
    );

    expect(gauge).toMatchObject({
      label: "Monthly spend",
      figure: "$352.63 / $400.00",
      level: "error",
      note: null,
      faded: false,
    });
    expect(gauge.fill).toBeCloseTo(88.1575, 4);
  });

  it("writes a currency other than the dollar after the amounts", () => {
    const gauge = limitGauge(
      subscriptionLimit({
        kind: "spend",
        used_fraction: null,
        resets_at: null,
        used_amount: 10,
        limit_amount: 40,
        currency: "EUR",
      }),
      NOW,
    );

    expect(gauge.figure).toBe("10.00 / 40.00 EUR");
    expect(gauge.level).toBe("success");
  });

  it("greys out a limit that was reset since the measurement, with no figure and no bar", () => {
    const gauge = limitGauge(
      subscriptionLimit({
        state: "reset_since",
        used_fraction: null,
        resets_at: local(10, 30, 8, 15),
      }),
      NOW,
    );

    expect(gauge).toEqual({
      label: "5-hour window",
      figure: null,
      fill: 0,
      level: null,
      note: "reset since 08:15, no newer measurement",
      faded: true,
    });
  });
});

describe("OPENCODE_TRACKING_CONSENT", () => {
  it("says exactly what encordia does with OpenCode's token", () => {
    expect(OPENCODE_TRACKING_CONSENT).toBe(
      "reads OpenCode's Claude OAuth access token from `opencode.db` on each check and sends it to `api.anthropic.com/api/oauth/usage` and `/api/oauth/profile`; never stores, refreshes or writes it",
    );
  });
});

describe("mostLoadedLimit", () => {
  it("is the limit with the highest percentage among the tracked rows, with its level", () => {
    const rows = [
      subscriptionRow({
        source: "claude-code",
        limits: [
          subscriptionLimit({ id: "five_hour", used_fraction: 0.25 }),
          subscriptionLimit({
            id: "seven_day",
            label: "Weekly",
            used_fraction: 0.5,
          }),
        ],
      }),
      subscriptionRow({
        source: "opencode",
        limits: [
          subscriptionLimit({
            id: "five_hour",
            label: "OpenCode 5-hour",
            used_fraction: 0.8,
          }),
        ],
      }),
    ];

    expect(mostLoadedLimit(rows)).toEqual({
      label: "OpenCode 5-hour",
      percent: 80,
      level: "error",
    });
  });

  it("ignores a Source that is not tracked", () => {
    const rows = [
      subscriptionRow({
        tracked: false,
        limits: [subscriptionLimit({ used_fraction: 0.9 })],
      }),
      subscriptionRow({
        source: "opencode",
        limits: [subscriptionLimit({ used_fraction: 0.1 })],
      }),
    ];

    expect(mostLoadedLimit(rows)?.percent).toBe(10);
  });

  it("is none without a Tracked Source", () => {
    expect(mostLoadedLimit([])).toBeNull();
    expect(mostLoadedLimit([subscriptionRow({ tracked: false })])).toBeNull();
  });

  it("is none when no limit is measured", () => {
    const rows = [
      subscriptionRow({ limits: [] }),
      subscriptionRow({
        limits: [subscriptionLimit({ used_fraction: 0.7 })],
        unavailable: { kind: "no_cache" },
      }),
      subscriptionRow({
        limits: [
          subscriptionLimit({ state: "reset_since" }),
          subscriptionLimit({ used_fraction: null }),
        ],
      }),
    ];

    expect(mostLoadedLimit(rows)).toBeNull();
  });

  it("reads a spend limit as its share of the allowance", () => {
    const rows = [
      subscriptionRow({
        limits: [
          subscriptionLimit({
            kind: "spend",
            label: "Monthly spend",
            used_fraction: null,
            used_amount: 200,
            limit_amount: 400,
            currency: "USD",
          }),
        ],
      }),
    ];

    expect(mostLoadedLimit(rows)).toEqual({
      label: "Monthly spend",
      percent: 50,
      level: "warning",
    });
  });
});
