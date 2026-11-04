// The Directory command (milestone 6m, ADR 0040, spec #371, ticket #373): the
// `cd` command to a directory that vibetrace shows and copies, so the user
// pastes it in their own terminal. It is the only shell-quoting rule of the
// project.

const BARE_PATH = /^[A-Za-z0-9/._+@%:,=-]+$/

/** `cd <path>`, the path bare when it only holds `A-Za-z0-9/._-+@%:,=`, else
 * in POSIX single quotes with each `'` written `'\''`. No `--` (the path is
 * absolute) and no trailing newline, so pasting it does not run it. Under
 * fish a `\` inside the quotes is the one accepted case that does not paste
 * as is. */
export function cdCommand(path: string): string {
  if (BARE_PATH.test(path)) return `cd ${path}`
  return `cd '${path.replaceAll("'", "'\\''")}'`
}
