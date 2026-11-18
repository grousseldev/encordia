// The browser tab title of each routed page: `<parts> · Encordia`.

import type { SessionWorkflow } from "../bindings/SessionWorkflow";
import { formatProject } from "./format";

const PRODUCT = "Encordia";

/** The tab title for `parts`, empty, `null` and `undefined` ones ignored:
 * `Encordia` alone when none is left. */
export function pageTitle(parts: Array<string | null | undefined>): string {
  const kept = parts.filter(
    (part): part is string =>
      part !== null && part !== undefined && part !== "",
  );
  return [...kept, PRODUCT].join(" · ");
}

/** A Session's name, else its Workflow step, else `Session <first 8 chars>`. */
export function sessionTitleParts(
  name: string | null,
  workflow: SessionWorkflow | null,
  sessionId: string,
): string[] {
  if (name !== null && name !== "") return [name];
  if (workflow !== null) return [workflow.name, workflow.step_id];
  return [`Session ${sessionId.slice(0, 8)}`];
}

/** A step Terminal's Workflow step, else `Terminal` and the working
 * directory's last segment. */
export function terminalTitleParts(
  workflow: SessionWorkflow | null,
  cwd: string,
): string[] {
  if (workflow !== null) return [workflow.name, workflow.step_id];
  return ["Terminal", formatProject(cwd)];
}
