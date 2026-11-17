// What every screen becomes after a `401` from the API (spec #63, ADR 0004):
// the access token is missing (a fresh browser, a cleared cookie) or stale
// (`encordia token rotate`). Telling the user how to get one, rather than
// showing an empty list, is the whole point.

export function NotAuthorizedPage() {
  return (
    <main className="mx-auto max-w-3xl p-8">
      <img
        src="/encordia-logo-256.png"
        alt=""
        width={128}
        height={128}
        className="mb-4"
      />
      <h1 className="font-display text-2xl font-semibold">Not authorized</h1>
      <p className="mt-2">
        Encordia refused the request: this browser has no valid access token.
        Open the link{" "}
        <code className="rounded bg-surface-2 px-1">encordia serve</code>{" "}
        printed when it started, the one ending in{" "}
        <code className="rounded bg-surface-2 px-1">/?token=…</code>.
      </p>
      <p className="mt-2 text-muted">
        After{" "}
        <code className="rounded bg-surface-2 px-1">encordia token rotate</code>
        , restart <code className="rounded bg-surface-2 px-1">serve</code> and
        open its new link: a running{" "}
        <code className="rounded bg-surface-2 px-1">serve</code> keeps the old
        token.
      </p>
    </main>
  );
}
