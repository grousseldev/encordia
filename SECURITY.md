# Security policy

## Reporting a vulnerability

Please do not open a public issue for a security problem. Use GitHub's private
reporting instead: **Security** tab of
[grousseldev/encordia](https://github.com/grousseldev/encordia/security) →
**Report a vulnerability**.

Include what you found, how to reproduce it, the Encordia version
(`encordia --version`) and your OS. You can expect a first answer within a few
days. This is a side project maintained by one person: fixes are made on a best
effort basis, and you will be credited in the release notes if you wish.

## Supported versions

Only the latest release receives security fixes.

## What matters here

Encordia is a local tool, but it handles sensitive things. These are in scope:

- **Access to `serve`**: it listens on `127.0.0.1` only, and every `/api` route
  checks the `Host`, `Origin` and the access token. A bypass of one of these
  checks (DNS rebinding, cross-origin requests, token leak) is a vulnerability.
- **Files on disk**: the data folder (Archive, token, worktrees) is created
  `0700` and the Archive and its WAL files `0600` (Unix), whatever the umask;
  an older, wider folder or Archive is tightened at the next start.
- **Browser hardening**: every response carries a `Content-Security-Policy`
  (no inline script, no framing, same-origin connections only),
  `X-Content-Type-Options`, `X-Frame-Options` and `Referrer-Policy`; `/api`
  answers are `Cache-Control: no-store`.
- **Terminals and Workflows**: `serve` runs a shell in the browser (PTY over a
  WebSocket) and runs agent commands. Any way to reach them without the token,
  or to run something a Template or Trigger did not declare, is a vulnerability.
- **Triggers**: a Trigger only runs on a machine after the user armed it.
  Running one that was not armed, or after its text changed, is a vulnerability.
- **Transcripts**: Encordia reads agent session files, which may contain code,
  prompts and secrets. They must never leave the machine (the only network call
  is the public LiteLLM price table, plus the optional Subscription tracking).
- **Repository**: Encordia reads git state and never writes to it (outside the
  worktrees it creates on request).

Templates and Triggers are code: `permissions: all` lets a step run any command
unattended. Review them like code. A malicious Template you chose to run is not
a vulnerability by itself.
