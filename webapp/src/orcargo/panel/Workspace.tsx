import { IconDeviceLaptop, IconServer } from "@tabler/icons-react";
import { useEffect } from "react";
import { Card } from "@/components/page/Card";
import { api } from "../api";
import s from "../page.module.css";
import { Mark, State } from "../parts";
import { OUTCOMES, type Outcome, running } from "../report";
import { EVERY } from "../StackView";
import { useLook } from "../useLook";
import type { Environment, Workspace } from "./environment/contract";
import { ago, deploymentKey, freshnessOf } from "./environment/model";
import { type Observations, useNow } from "./environment/observations";
import { environmentPath } from "./route";

export type { Workspace };

export function WorkspaceEnvironments({
  workspace,
  owner,
  observations,
  onStatus,
}: {
  workspace: Workspace;
  owner: boolean;
  /** What was seen on the servers while the panel is open. */
  observations: Observations;
  onStatus: (number: number, outcome: Outcome) => void;
}) {
  return (
    <section className={s.environments} aria-label="Workspace environments">
      {workspace.environments.map((environment) =>
        environment.server ? (
          <RemoteEnvironment
            key={environment.name}
            name={environment.name}
            server={environment.server}
            deployment={environment.deployment}
            owner={owner}
            observations={observations}
          />
        ) : environment.stack === null ? (
          <Card key={environment.name} title={environment.name}>
            <p className={s.target}>
              <IconDeviceLaptop size={16} aria-hidden /> Local
            </p>
            <p className={s.quiet}>
              Run <code>orcargo setup</code> to register this environment on this machine.
            </p>
          </Card>
        ) : (
          <LocalEnvironment
            key={environment.name}
            name={environment.name}
            stack={environment.stack}
            onStatus={onStatus}
          />
        ),
      )}
    </section>
  );
}

function LocalEnvironment({
  name,
  stack,
  onStatus,
}: {
  name: string;
  stack: number;
  onStatus: (number: number, outcome: Outcome) => void;
}) {
  const look = useLook(() => api.status(stack), EVERY);
  const report = look.seen?.value;
  const outcome = look.problem ? "unknown" : (report?.outcome ?? "unknown");
  useEffect(() => onStatus(stack, outcome), [onStatus, outcome, stack]);
  return (
    <Card title={name}>
      <p className={s.target}>
        <IconDeviceLaptop size={16} aria-hidden /> Local
      </p>
      <p className={s.environmentStatus}>
        <State tone={OUTCOMES[outcome].tone}>{OUTCOMES[outcome].word}</State>
        {report && !look.problem ? running(report) : null}
      </p>
      {look.problem ? <p className={s.quiet}>Local status could not be read.</p> : null}
      <div className={s.actions}>
        <a className={s.button} href={`#/stacks/${stack}`}>
          Open services
        </a>
      </div>
    </Card>
  );
}

/**
 * An environment on a server, in short: where it is, what was last seen of it and how old that is, and its
 * last deployment. Everything else is on its page. This card does not ask the server.
 */
function RemoteEnvironment({
  name,
  server,
  deployment,
  owner,
  observations,
}: {
  name: string;
  server: NonNullable<Environment["server"]>;
  deployment: Environment["deployment"];
  owner: boolean;
  observations: Observations;
}) {
  const now = useNow();
  const observation = observations.of(name);
  const seen = observation.status ?? observation.timeline;
  const fresh = freshnessOf(
    seen,
    observation.statusProblem ?? (observation.status ? null : observation.timelineProblem),
    observation.looking,
    now,
    deploymentKey(deployment),
  );
  const report = observation.status?.value;
  const said = {
    none: "Server status not checked",
    looking: "Looking now",
    fresh: "Fresh",
    stale: "Stale",
    absent: "Nothing deployed",
    unreachable: "Unreachable",
  }[fresh.state];
  const page = `#/${environmentPath(name)}`;
  return (
    <Card title={name}>
      <p className={s.target}>
        <IconServer size={16} aria-hidden /> SSH server{" "}
        {server.address ? <code>{server.address}</code> : null}
      </p>
      {server.folder ? <code className={s.targetFolder}>{server.folder}</code> : null}
      {owner ? (
        <>
          <p className={s.environmentStatus}>
            {report && fresh.state !== "unreachable" ? <Mark outcome={report.outcome} /> : null}
            {report && fresh.state === "fresh" ? null : <State tone={fresh.tone}>{said}</State>}
            <span className={s.quiet}>
              {report ? `${running(report) ?? "No service runs"}, ` : ""}
              {seen ? `seen ${ago(seen.at, now)}` : "open it to look"}
            </span>
          </p>
          {deployment ? (
            <p className={s.quiet}>
              {deployment.running
                ? deployment.waiting_in_terminal
                  ? "Deployment waits in a terminal"
                  : "Deployment in progress"
                : deployment.failed
                  ? "Last deployment did not complete"
                  : "Last deployment completed"}{" "}
              · {deployment.title}
            </p>
          ) : null}
        </>
      ) : (
        <p className={s.quiet}>
          Its state and deployments are shown to the owner of the workspace.
        </p>
      )}
      <div className={s.actions}>
        <a className={s.button} href={page} aria-label={`Open ${name}`}>
          {owner && deployment?.running ? "Open the running deployment" : "Open environment"}
        </a>
      </div>
    </Card>
  );
}
