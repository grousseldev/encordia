// A trigger's page (milestone 10, spec #387, ticket #398): its header, its
// Firings (date, key, Subject, outcome, reason, link to the Workflow), its
// pending Occurrences, its Trigger check failures and the Workflow ends it
// missed, so that the user can tell why a Workflow was or was not launched.
// The detail comes from `GET /api/projects/{id}/triggers/{name}`; the page
// around it (`TriggerPage`) reads it and refreshes it live.

import type { ReactNode } from "react";
import { Link } from "react-router";
import type { Firing } from "../bindings/Firing";
import type { MissedCause } from "../bindings/MissedCause";
import type { TriggerDetail } from "../bindings/TriggerDetail";
import type { TriggerKind } from "../bindings/TriggerKind";
import type { TriggerPlace } from "../bindings/TriggerPlace";
import {
  formatTimestamp,
  projectPath,
  sessionPath,
  templatePath,
  workflowPath,
} from "../lib/format";
import { firingEndedWorkflow } from "../lib/triggerFirings";
import { byHandMark, triggerBadge } from "../lib/triggerState";
import { CheckNowButton } from "./CheckNowButton";
import { CostText } from "./CostText";
import { TriggerCheckLines } from "./TriggerCheckLines";

export interface TriggerViewProps {
  detail: TriggerDetail;
  projectId: number;
  /** The project's name for the link back. */
  projectLabel: string;
}

const KINDS: Record<TriggerKind, string> = {
  cron: "cron",
  workflow_end: "workflow end",
  command: "command",
  agent: "agent",
};

const MISSED_CAUSES: Record<MissedCause, string> = {
  paused: "paused",
  needs_review: "needing review",
};

export function TriggerView({
  detail,
  projectId,
  projectLabel,
}: TriggerViewProps) {
  return (
    <div className="mx-auto max-w-7xl px-4 py-4">
      <TriggerHeader
        detail={detail}
        projectId={projectId}
        projectLabel={projectLabel}
      />
      <Section title="Firings">
        <Firings firings={detail.firings} />
      </Section>
      <Section title="Pending Occurrences">
        <Pending detail={detail} />
      </Section>
      <Section title="Check failures">
        <Failures detail={detail} />
      </Section>
      <Section title="Missed Workflow ends">
        <Missed detail={detail} />
      </Section>
      {detail.check_cost !== null && (
        <Section title="Agent checks">
          <AgentChecks detail={detail} />
        </Section>
      )}
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  const id = `trigger-section-${title.toLowerCase().replaceAll(" ", "-")}`;
  return (
    <section aria-labelledby={id} className="mt-6">
      <h2 id={id} className="text-lg font-semibold">
        {title}
      </h2>
      {children}
    </section>
  );
}

function Empty({ children }: { children: ReactNode }) {
  return <p className="mt-2 text-sm text-muted">{children}</p>;
}

function placeText(place: TriggerPlace): string {
  if (place === "start_ref")
    return "Workflows run in a Workflow worktree from the template's Start ref";
  return "cwd" in place
    ? `Workflows run in ${place.cwd}`
    : `Workflows run in a Workflow worktree from ${place.new_worktree.from}`;
}

function TriggerHeader({ detail, projectId, projectLabel }: TriggerViewProps) {
  const badge = triggerBadge(detail.state);
  return (
    <header>
      <div className="flex flex-wrap items-baseline gap-x-4 gap-y-1">
        <Link to={projectPath(projectId)} className="text-sm underline">
          {`← ${projectLabel}`}
        </Link>
        <h1 className="text-2xl font-semibold">{detail.name}</h1>
        <span
          className={`rounded px-1.5 py-0.5 text-xs font-medium ${badge.style}`}
        >
          {badge.label}
        </span>
        {detail.kind !== null && (
          <span className="text-sm text-muted">{KINDS[detail.kind]}</span>
        )}
        {detail.template !== null && (
          <Link
            to={templatePath(projectId, detail.template)}
            className="text-sm underline"
          >
            {detail.template}
          </Link>
        )}
        <span className="ml-auto flex flex-wrap gap-2 text-sm">
          <CheckNowButton projectId={projectId} trigger={detail} />
        </span>
      </div>
      {detail.description !== null && (
        <p className="mt-1 text-muted">{detail.description}</p>
      )}
      <p className="mt-1 flex flex-wrap gap-x-6 text-sm text-muted">
        {detail.armed_at !== null && (
          <span>{`Armed ${formatTimestamp(detail.armed_at)}`}</span>
        )}
        {detail.place !== null && <span>{placeText(detail.place)}</span>}
      </p>
      <TriggerCheckLines
        trigger={detail}
        className="mt-1 flex flex-wrap gap-x-6 text-sm text-muted"
      />
      {detail.errors.length > 0 && (
        <ul className="mt-2 flex flex-col gap-1 text-sm">
          {detail.errors.map((problem, index) => (
            <li
              key={index}
              className="flex gap-3 rounded border border-error/40 bg-error/10 px-3 py-1"
            >
              <span className="w-16 shrink-0 font-mono text-xs text-error">
                {problem.line === null ? "" : `line ${problem.line}`}
              </span>
              <span className="whitespace-pre-wrap">{problem.message}</span>
            </li>
          ))}
        </ul>
      )}
    </header>
  );
}

function outcomeNote(firing: Firing): string {
  const lapsed = !firing.lapsed
    ? ""
    : firing.outcome === "refused"
      ? " (lost: it does not come back)"
      : " (due time lapsed)";
  return lapsed + byHandMark(firing.manual);
}

function Firings({ firings }: { firings: Firing[] }) {
  if (firings.length === 0) return <Empty>No Firing yet.</Empty>;
  return (
    <table className="mt-2 w-full text-left text-sm">
      <thead>
        <tr className="border-b border-border text-muted">
          <th className="py-1 pr-3 font-normal">Date</th>
          <th className="py-1 pr-3 font-normal">Key</th>
          <th className="py-1 pr-3 font-normal">Subject</th>
          <th className="py-1 pr-3 font-normal">Outcome</th>
          <th className="py-1 pr-3 font-normal">Reason</th>
          <th className="py-1 font-normal">Workflow</th>
        </tr>
      </thead>
      <tbody>
        {firings.map((firing) => {
          const ended = firingEndedWorkflow(firing);
          return (
            <tr key={firing.id} className="border-b border-border align-top">
              <td className="py-1 pr-3">{formatTimestamp(firing.at)}</td>
              <td className="py-1 pr-3 font-mono text-xs break-all">
                {firing.key}
              </td>
              <td className="py-1 pr-3">
                {firing.subject !== null && ended !== null ? (
                  <Link to={workflowPath(ended)} className="underline">
                    {firing.subject}
                  </Link>
                ) : (
                  firing.subject
                )}
              </td>
              <td className="py-1 pr-3">
                <span>{firing.outcome}</span>
                {outcomeNote(firing)}
              </td>
              <td className="py-1 pr-3 whitespace-pre-wrap">{firing.reason}</td>
              <td className="py-1">
                {firing.workflow_id !== null && (
                  <Link
                    to={workflowPath(firing.workflow_id)}
                    className="underline"
                  >
                    {`Workflow ${firing.workflow_id}`}
                  </Link>
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

function Pending({ detail }: { detail: TriggerDetail }) {
  if (detail.pending.length === 0) return <Empty>No pending Occurrence.</Empty>;
  return (
    <table className="mt-2 w-full text-left text-sm">
      <thead>
        <tr className="border-b border-border text-muted">
          <th className="py-1 pr-3 font-normal">Key</th>
          <th className="py-1 pr-3 font-normal">Subject</th>
          <th className="py-1 font-normal">Found</th>
        </tr>
      </thead>
      <tbody>
        {detail.pending.map((pending) => (
          <tr key={pending.key} className="border-b border-border align-top">
            <td className="py-1 pr-3 font-mono text-xs break-all">
              {pending.key}
            </td>
            <td className="py-1 pr-3">{pending.subject}</td>
            <td className="py-1">{formatTimestamp(pending.found_at)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Failures({ detail }: { detail: TriggerDetail }) {
  if (detail.failures.length === 0) return <Empty>No check failure.</Empty>;
  return (
    <ul className="mt-2 flex flex-col gap-1 text-sm">
      {detail.failures.map((failure, index) => (
        <li key={index} className="text-error">
          {`${formatTimestamp(failure.at)}: ${failure.reason}`}
        </li>
      ))}
    </ul>
  );
}

function Missed({ detail }: { detail: TriggerDetail }) {
  if (detail.missed.length === 0) return <Empty>No missed Workflow end.</Empty>;
  return (
    <ul className="mt-2 flex flex-col gap-1 text-sm">
      {detail.missed.map((missed) => (
        <li key={missed.workflow_id}>
          {"missed: "}
          <Link to={workflowPath(missed.workflow_id)} className="underline">
            {`Workflow ${missed.workflow_id}`}
          </Link>
          {` ended while ${MISSED_CAUSES[missed.cause]}`}
          <span className="text-muted">{` (${formatTimestamp(missed.at)})`}</span>
        </li>
      ))}
    </ul>
  );
}

function AgentChecks({ detail }: { detail: TriggerDetail }) {
  return (
    <>
      <p className="mt-2 text-sm">
        {"Total cost of its checks: "}
        <span className="font-medium">
          <CostText cost={detail.check_cost ?? undefined} />
        </span>
      </p>
      {detail.check_sessions.length === 0 ? (
        <Empty>No check session yet.</Empty>
      ) : (
        <table className="mt-2 w-full text-left text-sm">
          <thead>
            <tr className="border-b border-border text-muted">
              <th className="py-1 pr-3 font-normal">Date</th>
              <th className="py-1 pr-3 font-normal">Session</th>
              <th className="py-1 font-normal">Cost</th>
            </tr>
          </thead>
          <tbody>
            {detail.check_sessions.map((session) => (
              <tr
                key={`${session.source}/${session.session_id}`}
                className="border-b border-border"
              >
                <td className="py-1 pr-3">{formatTimestamp(session.at)}</td>
                <td className="py-1 pr-3">
                  <Link
                    to={sessionPath(session.source, session.session_id)}
                    className="font-mono text-xs underline"
                  >
                    {session.session_id}
                  </Link>
                </td>
                <td className="py-1">
                  <CostText cost={session.cost} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </>
  );
}
