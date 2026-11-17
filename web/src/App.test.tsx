import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import App from "./App";
import type { Activity } from "./bindings/Activity";
import type { SessionDetail } from "./bindings/SessionDetail";
import { periodBounds } from "./lib/activityPeriod";
import { activityKeys, homeKeys, projectKeys, sessionKeys } from "./lib/api";
import { markUnauthorized, resetUnauthorized } from "./lib/auth";
import { inProgressWorkflowRow, projectRow } from "./test-data";

function render(location: string, queryClient = new QueryClient()) {
  return renderToStaticMarkup(
    <QueryClientProvider client={queryClient}>
      <StaticRouter location={location}>
        <App />
      </StaticRouter>
    </QueryClientProvider>,
  );
}

function sessionDetail(
  project: SessionDetail["project"],
  extra: Partial<
    Pick<SessionDetail, "launched" | "name" | "workflow" | "trigger_check">
  > = {},
): SessionDetail {
  return {
    session: {
      id: "s1",
      source: "oh-my-pi",
      cwd: "/Users/demo/code/my-app",
      agents: [],
      issues: [],
    },
    project,
    launched: false,
    name: null,
    workflow: null,
    trigger_check: null,
    deliverable: null,
    ...extra,
    agent_costs: {},
    agent_context_windows: {},
    agent_stats: {},
    total_cost: { kind: "recorded", usd: 0, unknown_calls: 0 },
  };
}

afterEach(resetUnauthorized);

/** The links of the sidebar's navigation, in order, with whether each one is
 * marked as the current page. */
function navLinks(
  markup: string,
): { label: string; href: string; active: boolean }[] {
  const nav = markup.match(/<nav[^>]*>(.*?)<\/nav>/)?.[1] ?? "";
  return [...nav.matchAll(/<a ([^>]*)>/g)].map(([, attributes]) => ({
    label: attributes.match(/title="([^"]*)"/)?.[1] ?? "",
    href: attributes.match(/href="([^"]*)"/)?.[1] ?? "",
    active: attributes.includes('aria-current="page"'),
  }));
}

/** The labels of the navigation links marked as the current page. */
function activeLinks(markup: string): string[] {
  return navLinks(markup)
    .filter((link) => link.active)
    .map((link) => link.label);
}

describe("App routes", () => {
  it("/ shows the Home page, not the project list", () => {
    const markup = render("/");

    expect(markup).toMatch(/<h1[^>]*>Home<\/h1>/);
    expect(markup).not.toContain("Loading projects");
  });

  it("/ has the Activity with the 7-day Period, and ?period=30d is honoured", () => {
    const week = render("/");
    const month = render("/?period=30d");

    expect(week).toMatch(/<h2[^>]*>Activity<\/h2>/);
    expect(week).toMatch(/aria-pressed="true"[^>]*>7 days</);
    expect(week).toMatch(/aria-pressed="false"[^>]*>30 days</);
    expect(month).toMatch(/aria-pressed="false"[^>]*>7 days</);
    expect(month).toMatch(/aria-pressed="true"[^>]*>30 days</);
  });

  it("/ lists the Workflows in progress once they are read, and says so while they load", () => {
    expect(render("/")).toContain("Loading workflows");

    const queryClient = new QueryClient();
    queryClient.setQueryData(homeKeys.workflows(), [
      inProgressWorkflowRow({ id: 7, name: "ship it" }),
    ]);
    const markup = render("/", queryClient);

    expect(markup).toContain("Workflows in progress (1)");
    expect(markup).toContain("ship it");
  });

  it('/ lists the top projects by cost of the Period with their Stats links, "No project" included', () => {
    const { from, to } = periodBounds("7d");
    const queryClient = new QueryClient();
    queryClient.setQueryData(activityKeys.period(from, to), {
      cost: {
        total: { kind: "recorded", usd: 10, unknown_calls: 0 },
        in_workflow: { kind: "recorded", usd: 0, unknown_calls: 0 },
        outside: { kind: "recorded", usd: 10, unknown_calls: 0 },
      },
      sessions: {
        total: 3,
        by_source: [],
        in_workflow: 0,
        launched: 0,
        observed: 3,
      },
      workflows: {
        launched: 0,
        done: 0,
        failed: 0,
        cancelled: 0,
        in_progress: 0,
        active_ms: 0,
        waiting: {
          gate_ms: 0,
          user_ms: 0,
          queue_ms: 0,
          stopped_ms: 0,
          other_ms: 0,
          not_recorded_ms: 0,
        },
      },
      rework: {
        cost: { kind: "recorded", usd: 0, unknown_calls: 0 },
        step_cost: { kind: "recorded", usd: 0, unknown_calls: 0 },
        share: null,
      },
      top_projects: [
        {
          project: { id: 12, name: "my-app" },
          cost: { kind: "recorded", usd: 6, unknown_calls: 0 },
          share: 0.6,
          sessions: 2,
          last_activity: "2026-10-30T09:15:00Z",
        },
        {
          project: null,
          cost: { kind: "recorded", usd: 3, unknown_calls: 0 },
          share: 0.3,
          sessions: 1,
          last_activity: "2026-10-29T09:15:00Z",
        },
      ],
    } satisfies Activity);

    const markup = render("/", queryClient);

    expect(markup).toMatch(/<h2[^>]*>Top projects by cost<\/h2>/);
    expect(markup).toMatch(/href="\/projects\/12\?tab=stats"[^>]*>my-app</);
    expect(markup).toMatch(/href="\/projects\/none"[^>]*>No project</);
  });

  it("/ does not show the top projects before the Activity is read", () => {
    expect(render("/")).not.toContain("Top projects by cost");
  });

  it.each([
    ["/projects", "Loading projects"],
    ["/projects?hidden=1", "Loading projects"],
    ["/projects/12", "Loading project"],
    ["/projects/none", "Loading project"],
    ["/sessions", "Loading sessions"],
    ["/sessions/omp/s1", "Loading session"],
    ["/nowhere", "Page not found"],
  ])("%s shows its own page", (location, marker) => {
    expect(render(location)).toContain(marker);
  });

  it.each([
    "/",
    "/projects",
    "/projects/12",
    "/sessions",
    "/sessions/omp/s1",
    "/nowhere",
  ])(
    "%s has the Home, Projects and Sessions links, in that order",
    (location) => {
      expect(
        navLinks(render(location)).map(({ label, href }) => [label, href]),
      ).toEqual([
        ["Home", "/"],
        ["Projects", "/projects"],
        ["Sessions", "/sessions"],
      ]);
    },
  );

  it.each([
    "/",
    "/projects",
    "/projects/12",
    "/sessions",
    "/sessions/omp/s1",
    "/nowhere",
  ])(
    "%s has the Subscriptions button, below the links, and no modal yet",
    (location) => {
      const markup = render(location);

      expect(markup).toMatch(
        /<button[^>]*aria-haspopup="dialog"[^>]*>.*Subscriptions/,
      );
      expect(markup.indexOf('title="Sessions"')).toBeLessThan(
        markup.indexOf('aria-haspopup="dialog"'),
      );
      expect(markup).not.toContain('role="dialog"');
    },
  );

  it("keeps the Subscriptions button after a 401", () => {
    markUnauthorized();

    expect(render("/projects")).toMatch(
      /<button[^>]*aria-haspopup="dialog"[^>]*>.*Subscriptions/,
    );
  });

  it.each([
    ["/", ["Home"]],
    ["/projects", ["Projects"]],
    ["/projects?hidden=1", ["Projects"]],
    ["/projects/12", ["Projects"]],
    ["/projects/none", ["Projects"]],
    ["/projects/12/templates/release", ["Projects"]],
    ["/projects/12/triggers/nightly", ["Projects"]],
    ["/sessions", ["Sessions"]],
    ["/sessions/omp/s1", ["Sessions"]],
  ])("%s marks %j as the current page", (location, expected) => {
    expect(activeLinks(render(location))).toEqual(expected);
  });

  it("lists the projects on /projects, the hidden ones only with ?hidden=1", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(projectKeys.list(), [
      projectRow({ id: 1, root: "/Users/demo/code/visible-app" }),
      projectRow({ id: 2, root: "/Users/demo/code/hidden-app", hidden: true }),
    ]);

    const shown = render("/projects", queryClient);
    expect(shown).toContain("visible-app");
    expect(shown).not.toContain("hidden-app");

    const withHidden = render("/projects?hidden=1", queryClient);
    expect(withHidden).toContain("visible-app");
    expect(withHidden).toContain("hidden-app");
  });

  it('leads every "back to the project list" link to /projects', () => {
    const markup = render("/nowhere");

    expect(markup).toContain("Back to the project list");
    expect(markup).toContain('href="/projects"');
    expect(markup).not.toMatch(/class="underline" href="\/"/);
  });
});

describe("App after a 401", () => {
  it("replaces the page with the Not authorized screen naming the link serve prints", () => {
    markUnauthorized();

    const markup = render("/");

    expect(markup).toContain("Not authorized");
    expect(markup).toContain("encordia serve");
    expect(markup).toContain("token rotate");
    expect(markup).not.toContain("Loading projects");
  });

  it("does so on every route, the navigation staying", () => {
    markUnauthorized();

    for (const location of ["/projects/12", "/sessions", "/sessions/omp/s1"]) {
      const markup = render(location);

      expect(markup).toContain("Not authorized");
      expect(markup).toContain('href="/sessions"');
    }
  });
});

describe("the session page", () => {
  function renderSession(
    project: SessionDetail["project"],
    launch?: Partial<
      Pick<SessionDetail, "launched" | "name" | "workflow" | "trigger_check">
    >,
  ) {
    const queryClient = new QueryClient();
    queryClient.setQueryData(sessionKeys.detail("omp", "s1"), {
      found: true,
      detail: sessionDetail(project, launch),
    });
    return render("/sessions/omp/s1", queryClient);
  }

  it("links back to the session's project page, named after the project", () => {
    const markup = renderSession({
      id: 12,
      root: "/Users/demo/code/my-app",
      worktree: null,
    });

    expect(markup).toContain('href="/projects/12"');
    expect(markup).toContain("← my-app");
  });

  it('links back to "No project" for a session without one', () => {
    const markup = renderSession(null);

    expect(markup).toContain('href="/projects/none"');
    expect(markup).toContain("← No project");
  });

  it("shows the launched badge and the Session name in the header of a launched session", () => {
    const markup = renderSession(null, {
      launched: true,
      name: "refactor auth",
    });

    expect(markup).toContain("launched");
    expect(markup).toContain("refactor auth");
  });

  it("shows the launched badge with no name for a session launched unnamed", () => {
    const markup = renderSession(null, { launched: true, name: null });

    expect(markup).toContain("launched");
  });

  it("shows neither the badge nor a name for a session only found on disk", () => {
    const markup = renderSession(null);

    expect(markup).not.toContain("launched");
  });

  it("links a step's session to its Workflow in the header", () => {
    const markup = renderSession(null, {
      workflow: {
        id: 7,
        name: "Release run",
        step_id: "implement",
        item_id: null,
      },
    });

    expect(markup).toContain("Workflow Release run · step implement");
    expect(markup).toContain('href="/workflows/7"');
  });

  it("shows no Workflow link for a session no step ran", () => {
    expect(renderSession(null)).not.toContain("Workflow");
  });

  it("links an agent check's session to its trigger in the header", () => {
    const markup = renderSession(null, {
      trigger_check: { project_id: 12, name: "rebase-my-prs" },
    });

    expect(markup).toContain("trigger check");
    expect(markup).toContain('href="/projects/12/triggers/rebase-my-prs"');
  });

  it("shows no trigger check badge for a session no trigger ran", () => {
    expect(renderSession(null)).not.toContain("trigger check");
  });
});
