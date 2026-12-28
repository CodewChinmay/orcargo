import { IconDeviceLaptop, IconServer } from "@tabler/icons-react";
import { useEffect, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { api, send } from "../api";
import { JobWindow } from "../JobWindow";
import s from "../page.module.css";
import { Button, State } from "../parts";
import { OUTCOMES, type Outcome, type Report, running } from "../report";
import { EVERY } from "../StackView";
import { useLook } from "../useLook";
import { ActWindow } from "./ActWindow";
import { Problem, useSending } from "./fields";
import { RemoteCheckWindow, ReportWindow } from "./ReportWindow";

interface Environment {
  name: string;
  stack: number | null;
  server: {
    address: string | null;
    folder: string | null;
    can_install: boolean;
    can_update: boolean;
  } | null;
  deployment: { id: number; title: string; running: boolean; failed: boolean } | null;
}

export interface Workspace {
  name: string;
  environments: Environment[];
}

export function WorkspaceEnvironments({
  workspace,
  owner,
  onChange,
  onStatus,
}: {
  workspace: Workspace;
  owner: boolean;
  onChange: () => void;
  onStatus: (number: number, outcome: Outcome) => void;
}) {
  return (
    <section className={s.environments} aria-label="Workspace environments">
      {workspace.environments.map((environment) =>
        environment.server ? (
          <RemoteEnvironment
            key={JSON.stringify([
              environment.name,
              environment.server.address,
              environment.server.folder,
              owner,
            ])}
            name={environment.name}
            server={environment.server}
            deployment={environment.deployment}
            owner={owner}
            onChange={onChange}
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

function RemoteEnvironment({
  name,
  server,
  deployment,
  owner,
  onChange,
}: {
  name: string;
  server: NonNullable<Environment["server"]>;
  deployment: Environment["deployment"];
  owner: boolean;
  onChange: () => void;
}) {
  const [preparing, setPreparing] = useState(false);
  const [job, setJob] = useState<number>();
  const [openReport, setOpenReport] = useState<"check" | "status">();
  const [checked, setObserved] = useState<{
    report: Report | null;
    at: Date;
    targetState: string;
  }>();
  const checking = useSending();
  const deploymentRunning = deployment?.running;
  const targetState = JSON.stringify([deployment?.id, deploymentRunning]);
  const observed = checked?.targetState === targetState ? checked : undefined;
  const report = observed?.report;
  const findings = report?.findings.filter(
    ({ outcome }) => outcome === "warn" || outcome === "fail",
  );
  const mayDeploy = server.can_install || server.can_update;
  useEffect(() => {
    // A report belongs to the deployment state which was present when it was read.
    void targetState;
    setObserved(undefined);
    setOpenReport(undefined);
  }, [targetState]);

  return (
    <Card title={name}>
      <p className={s.target}>
        <IconServer size={16} aria-hidden /> SSH server{" "}
        {server.address ? <code>{server.address}</code> : null}
      </p>
      {server.folder ? <code className={s.targetFolder}>{server.folder}</code> : null}
      <p className={s.environmentStatus}>
        {checking.problem ? (
          <State tone="warn">Server check failed</State>
        ) : report ? (
          <>
            <State tone={OUTCOMES[report.outcome].tone}>{OUTCOMES[report.outcome].word}</State>
            {running(report)}
          </>
        ) : observed ? (
          <State tone="neutral">Deployment files not found</State>
        ) : (
          <State tone="neutral">Server status not checked</State>
        )}
        {observed && !checking.problem ? (
          <span className={s.quiet}>Checked at {observed.at.toLocaleTimeString()}</span>
        ) : null}
      </p>
      <Problem state={checking} />
      {report && !checking.problem && report.services?.length ? (
        <ul className={s.environmentServices} aria-label={`${name} services`}>
          {report.services.map((service) => (
            <li key={service.container || service.service}>
              <strong>{service.service}</strong>
              <span>
                {[service.version, service.state, service.health].filter(Boolean).join(" · ")}
              </span>
            </li>
          ))}
        </ul>
      ) : null}
      {!checking.problem && findings?.length ? (
        <ul className={s.environmentFindings} aria-label={`${name} findings`}>
          {findings.map((finding) => (
            <li key={finding.label}>
              <strong>{finding.label}</strong>
              <span>{finding.detail}</span>
            </li>
          ))}
        </ul>
      ) : null}
      {owner && !server.address ? (
        <p className={s.quiet}>
          Set <code>server.address</code> for this environment in <code>orcargo.yaml</code>.
        </p>
      ) : null}
      {owner && server.address && !mayDeploy ? (
        <p className={s.quiet}>This environment has no install or update steps configured.</p>
      ) : null}
      {deployment ? (
        <p className={s.quiet}>
          {deployment.running
            ? "Deployment in progress"
            : deployment.failed
              ? "Last deployment did not complete"
              : "Last deployment completed"}{" "}
          · {deployment.title}
        </p>
      ) : null}
      {owner ? (
        <div className={s.actions}>
          {server.address ? (
            <Button
              disabled={checking.held || deploymentRunning}
              onClick={checking.submit(async () => {
                const value = await send<Report | null>("workspace/status", "POST", {
                  environment: name,
                });
                setObserved({ report: value, at: new Date(), targetState });
              })}
            >
              {checking.sending ? "Checking VPS…" : "Check VPS"}
            </Button>
          ) : null}
          {server.address ? (
            <Button disabled={deploymentRunning} onClick={() => setOpenReport("check")}>
              Deployment readiness
            </Button>
          ) : null}
          {observed?.report && !checking.problem ? (
            <Button onClick={() => setOpenReport("status")}>Full status report</Button>
          ) : null}
          {server.address && server.folder && mayDeploy && !deployment?.running ? (
            <Button tone="main" disabled={checking.held} onClick={() => setPreparing(true)}>
              Deploy release…
            </Button>
          ) : null}
          {deployment ? (
            <Button onClick={() => setJob(deployment.id)}>
              {deployment.running ? "Follow deployment" : "Last deployment log"}
            </Button>
          ) : null}
        </div>
      ) : null}
      {server.address && openReport === "check" ? (
        <RemoteCheckWindow
          environment={name}
          address={server.address}
          ask={() => send<Report | null>("workspace/check", "POST", { environment: name })}
          onClose={() => setOpenReport(undefined)}
        />
      ) : null}
      {server.address && openReport === "status" && observed ? (
        <ReportWindow
          kind="status"
          environment={name}
          address={server.address}
          seen={{ value: observed.report, at: observed.at }}
          onClose={() => setOpenReport(undefined)}
        />
      ) : null}
      {preparing && server.address && server.folder ? (
        <ReleaseWindow
          environment={name}
          address={server.address}
          folder={server.folder}
          server={server}
          onClose={() => setPreparing(false)}
          onPrepared={(id) => {
            setPreparing(false);
            setObserved(undefined);
            setJob(id);
            onChange();
          }}
        />
      ) : null}
      {job !== undefined ? (
        <JobWindow
          key={job}
          only={job}
          remote={name}
          environment={name}
          onClose={() => setJob(undefined)}
          onEnd={onChange}
        />
      ) : null}
    </Card>
  );
}

function ReleaseWindow({
  environment,
  address,
  folder,
  server,
  onClose,
  onPrepared,
}: {
  environment: string;
  address: string;
  folder: string;
  server: NonNullable<Environment["server"]>;
  onClose: () => void;
  onPrepared: (id: number) => void;
}) {
  const tags = useLook(() => send<string[]>("workspace/versions", "POST", { environment }), null);
  const [version, setVersion] = useState("");
  const [mode, setMode] = useState(
    server.can_install === server.can_update ? "" : server.can_install ? "install" : "update",
  );
  return (
    <ActWindow
      title={`Deploy to ${environment}`}
      yes="Prepare deployment"
      onClose={onClose}
      work={async () => {
        if (!version || !mode) return;
        const { id } = await send<{ id: number }>("workspace/deploy", "POST", {
          environment,
          version,
          first: mode === "install",
          address,
          folder,
        });
        onPrepared(id);
      }}
    >
      <p>
        <strong>{address}</strong> <code>{folder}</code>
      </p>
      {tags.problem ? (
        <Callout
          tone="bad"
          title="Could not read Git tags"
          action={<Button onClick={tags.again}>Retry</Button>}
        >
          {tags.problem}
        </Callout>
      ) : null}
      {tags.seen && tags.seen.value.length === 0 ? (
        <p className={s.quiet}>
          No release tags in this checkout. Fetch or create the release tag, then{" "}
          <Button onClick={tags.again}>refresh tags</Button>.
        </p>
      ) : null}
      <label className={s.field}>
        <span>Release</span>
        <select
          value={version}
          onChange={(event) => setVersion(event.target.value)}
          required
          data-first
        >
          <option value="">{tags.looking ? "Reading Git tags…" : "Choose a Git tag"}</option>
          {tags.seen?.value.map((one) => (
            <option key={one} value={one}>
              {one}
            </option>
          ))}
        </select>
      </label>
      <label className={s.field}>
        <span>Deployment type</span>
        <select value={mode} onChange={(event) => setMode(event.target.value)} required>
          <option value="">Choose deployment type</option>
          {server.can_install ? <option value="install">First deployment</option> : null}
          {server.can_update ? <option value="update">Update existing stack</option> : null}
        </select>
      </label>
      <p className={s.quiet}>
        Orcargo checks the server first. You can review the target and release before any files are
        sent.
      </p>
    </ActWindow>
  );
}
