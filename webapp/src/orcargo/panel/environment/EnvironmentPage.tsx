import { IconDeviceLaptop, IconServer } from "@tabler/icons-react";
import { type ReactNode, useEffect, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { api, send } from "../../api";
import s from "../../page.module.css";
import { Button, Mark, moment, PageHead, Sentence, State } from "../../parts";
import { OUTCOMES, type Report, running, standing, summary } from "../../report";
import { EVERY } from "../../StackView";
import { type Look, useLook } from "../../useLook";
import { CopyCommand, shellArgument } from "../Commands";
import { RemoteCheckWindow } from "../ReportWindow";
import { ENVIRONMENT_PARTS, type EnvironmentPart, environmentPath, type Route } from "../route";
import type { Me } from "../types";
import { Attempt } from "./Attempt";
import type { Deployment, Environment, TimelineEntry, Workspace } from "./contract";
import e from "./environment.module.css";
import {
  ago,
  bad,
  deploymentKey,
  ENDINGS,
  endingOf,
  entryTitle,
  type Freshness,
  freshnessOf,
  stageName,
} from "./model";
import { type Observation, type Observations, useNow } from "./observations";
import { Recovery } from "./Recovery";
import { AttemptList, Releases, ServerHistory } from "./Releases";
import { Services, ServiceTable } from "./Services";

type Remote = Environment & { server: NonNullable<Environment["server"]> };
type Back = { href: string; words: string };

const PARTS: Record<Exclude<EnvironmentPart, "deploy">, string> = {
  overview: "Overview",
  services: "Services",
  releases: "Releases",
  recovery: "Recovery",
};

const href = (name: string, part?: EnvironmentPart, job?: number) =>
  `#/${environmentPath(name, part, job)}`;

/** The page of one environment of the workspace. */
export function EnvironmentPage({
  me,
  route,
  workspace,
  observations,
}: {
  me: Me;
  route: Extract<Route, { screen: "environment" }>;
  workspace: Look<Workspace | null>;
  observations: Observations;
}) {
  const project = workspace.seen?.value;
  const environment = project?.environments.find((one) => one.name === route.name);
  useEffect(() => {
    document.title = `${route.name} · Orcargo`;
  }, [route.name]);
  const back = { href: "#/stacks", words: project?.name ?? "Workspace" };

  if (!project) {
    return (
      <>
        <PageHead title={route.name} back={back} />
        {workspace.problem && workspace.status !== 404 ? (
          <Callout tone="bad" title="Workspace configuration is unavailable" role="alert">
            {workspace.problem}
          </Callout>
        ) : workspace.seen || workspace.problem ? (
          <Callout title="This panel has no workspace" role="status">
            Environments belong to the panel that <code>orcargo</code> opens in a project folder.
          </Callout>
        ) : (
          <p className={s.quiet} role="status">
            One moment…
          </p>
        )}
      </>
    );
  }
  if (!environment) {
    return (
      <>
        <PageHead title={route.name} back={back} />
        <Callout tone="warn" title="No environment of this name" role="status">
          <code>orcargo.yaml</code> of this workspace names:{" "}
          {project.environments.map((one, place) => (
            <span key={one.name}>
              {place > 0 ? ", " : ""}
              <a className={e.inline} href={href(one.name)}>
                {one.name}
              </a>
            </span>
          ))}
          .
        </Callout>
      </>
    );
  }
  if (!environment.server) return <LocalEnvironment environment={environment} back={back} />;
  const remote = { ...environment, server: environment.server };
  if (me.role !== "owner") return <NotOwner environment={remote} back={back} role={me.role} />;
  return (
    <RemoteEnvironment
      environment={remote}
      route={route}
      back={back}
      observations={observations}
      onChange={workspace.again}
    />
  );
}

/** An environment on this machine: its services are here, and the rest is the page of its stack. */
function LocalEnvironment({ environment, back }: { environment: Environment; back: Back }) {
  const { name, stack } = environment;
  return (
    <>
      <PageHead
        title={name}
        back={back}
        lead={
          <span className={e.target}>
            <IconDeviceLaptop size={16} aria-hidden />
            <span className={e.kind}>This machine</span>
          </span>
        }
        actions={
          stack !== null ? (
            <a className={s.button} data-tone="main" href={`#/stacks/${stack}`}>
              Open the stack
            </a>
          ) : undefined
        }
      />
      {stack === null ? (
        <Callout title="Not registered on this machine" role="status">
          Run <code>orcargo setup</code> in the project folder to register this environment here.
          Then its services, updates and backups are in the panel.
        </Callout>
      ) : (
        <LocalServices stack={stack} />
      )}
    </>
  );
}

function LocalServices({ stack }: { stack: number }) {
  // The machine itself is asked, not a server: this needs no button.
  const look = useLook(() => api.status(stack), EVERY);
  const report = look.seen?.value;
  return (
    <>
      {look.problem ? (
        <Callout tone="bad" title="Local status could not be read" role="alert">
          {look.problem}
        </Callout>
      ) : null}
      {report ? (
        <Services report={report} old={look.problem !== null} />
      ) : look.problem ? null : (
        <p className={s.quiet} role="status">
          Reading the services…
        </p>
      )}
      <p className={s.quiet}>
        Updates, backups, logs and the history of a local environment are on{" "}
        <a className={e.inline} href={`#/stacks/${stack}`}>
          the page of its stack
        </a>
        .
      </p>
    </>
  );
}

/** What somebody who does not own the workspace gets: the name, that it is on a server, and what to do. */
function NotOwner({
  environment,
  back,
  role,
}: {
  environment: Remote;
  back: Back;
  role: Me["role"];
}) {
  const { name } = environment;
  return (
    <>
      <PageHead
        title={name}
        back={back}
        lead={
          <span className={e.target}>
            <IconServer size={16} aria-hidden />
            <span className={e.kind}>SSH server</span>
            <span>Its address is shown to the owner.</span>
          </span>
        }
      />
      <Callout title="This environment is for the owner of the workspace" role="status">
        You are signed in as {role === "admin" ? "an" : "a"} {role}. Looking at a server, reviewing
        a release and deploying use the owner's own SSH access from this computer, so the panel
        sends you none of it: no address, no report and no deployment.
      </Callout>
      <Card title="What you can do">
        <ul className={s.steps}>
          <li>Ask an owner of this workspace to open this page, or to make you an owner.</li>
          <li>
            If you have your own access to the server, the same report is in a terminal there:
            <CopyCommand command={`orcargo status -e ${shellArgument(name)}`} />
          </li>
          <li>
            Stacks of this machine are open to your role on{" "}
            <a className={e.inline} href="#/stacks">
              the workspace screen
            </a>
            .
          </li>
        </ul>
      </Card>
    </>
  );
}

const ATTEMPTS: TimelineEntry["kind"][] = ["update", "rollback", "install", "deploy"];

interface Facts {
  environment: Remote;
  observation: Observation;
  now: number;
  fresh: ReturnType<typeof freshnessOf>;
  /** The last change of version that anybody recorded. */
  last: TimelineEntry | null;
}

function RemoteEnvironment({
  environment,
  route,
  back,
  observations,
  onChange,
}: {
  environment: Remote;
  route: Extract<Route, { screen: "environment" }>;
  back: Back;
  observations: Observations;
  onChange: () => void;
}) {
  const { name, server, deployment } = environment;
  const observation = observations.of(name);
  const now = useNow();
  const key = deploymentKey(deployment);
  // What was seen of the services decides how fresh the page is; the attempts are read in the same look.
  const seen = observation.status ?? observation.timeline;
  const fresh = freshnessOf(
    seen,
    observation.statusProblem ?? (observation.status ? null : observation.timelineProblem),
    observation.looking,
    now,
    key,
  );
  const last =
    observation.timeline?.value.entries.find((one) => ATTEMPTS.includes(one.kind)) ?? null;
  const facts: Facts = { environment, observation, now, fresh, last };
  const look = () => void observations.look(name, key);
  const [checking, setChecking] = useState(false);

  if (route.part === "deploy" && route.job !== undefined) {
    return (
      <Attempt
        key={route.job}
        environment={name}
        id={route.job}
        read={observation.review}
        target={<Target server={server} />}
        onEnd={onChange}
      />
    );
  }

  const part = route.part === "deploy" ? "overview" : route.part;
  const unsettled = observation.timeline?.value.recovery?.settled === false;
  const stale = fresh.state === "stale" || fresh.state === "unreachable";
  const lookButton = (tone: "main" | "plain") =>
    server.address ? (
      <Button tone={tone} disabled={observation.looking} onClick={look}>
        {observation.looking ? "Looking…" : seen ? "Check again" : "Check the server"}
      </Button>
    ) : null;
  const looks =
    !deployment?.running && !unsettled && fresh.state !== "fresh" && fresh.state !== "absent";
  // The one thing this environment needs next.
  const main: ReactNode = deployment?.running ? (
    <a className={s.button} data-tone="main" href={href(name, "deploy", deployment.id)}>
      {deployment.waiting_in_terminal ? "Follow the deployment" : "Open the running deployment"}
    </a>
  ) : unsettled ? (
    <a className={s.button} data-tone="main" href={href(name, "recovery")}>
      Decide how to recover
    </a>
  ) : looks ? (
    lookButton("main")
  ) : last && bad(last.ending) ? (
    <a
      className={s.button}
      data-tone="main"
      href={last.job !== null ? href(name, "deploy", last.job) : href(name, "recovery")}
    >
      See what failed
    </a>
  ) : (
    <a className={s.button} data-tone="main" href={href(name, "releases")}>
      Review a release
    </a>
  );

  return (
    <>
      <PageHead
        title={name}
        back={back}
        lead={<Target server={server} />}
        actions={
          <>
            {looks ? null : lookButton("plain")}
            {main}
          </>
        }
      />
      {!server.address ? (
        <Callout tone="warn" title="This environment names no server" role="status">
          Set <code>server.address</code> for it in <code>orcargo.yaml</code>.
        </Callout>
      ) : null}
      <HeadFacts {...facts} />
      {deployment?.running ? <RunningNote name={name} deployment={deployment} /> : null}
      <nav className={e.tabs} aria-label={`Parts of ${name}`}>
        {ENVIRONMENT_PARTS.map((one) => (
          <a key={one} href={href(name, one)} aria-current={one === part ? "page" : undefined}>
            {PARTS[one]}
            {one === "recovery" && unsettled ? (
              <>
                <span className={e.dot} aria-hidden />
                <span className={s.hidden}>, a decision is needed</span>
              </>
            ) : null}
          </a>
        ))}
      </nav>
      {part === "overview" ? <Overview {...facts} /> : null}
      {part === "services" ? <ServicesPart {...facts} onCheck={() => setChecking(true)} /> : null}
      {part === "releases" ? (
        <Releases
          environment={environment}
          observation={observation}
          keepReview={(review) => observations.keepReview(name, review)}
          now={now}
          onChange={onChange}
        />
      ) : null}
      {part === "recovery" ? (
        observation.timeline ? (
          <>
            {stale ? (
              <Callout tone="warn" title="This is stale" role="status">
                {fresh.why} Check the server again before you choose a way back.
              </Callout>
            ) : null}
            <ServerHistory timeline={observation.timeline.value} />
            <Recovery timeline={observation.timeline.value} now={now} old={stale} />
          </>
        ) : (
          <NotSeen
            {...facts}
            what="Backups, the restore drill and the ways back"
            problem={observation.timelineProblem}
          />
        )
      ) : null}
      {checking && server.address ? (
        <RemoteCheckWindow
          environment={name}
          address={server.address}
          ask={() => send<Report | null>("workspace/check", "POST", { environment: name })}
          onClose={() => setChecking(false)}
        />
      ) : null}
    </>
  );
}

function Target({ server }: { server: Remote["server"] }) {
  return (
    <span className={e.target}>
      <IconServer size={16} aria-hidden />
      <span className={e.kind}>SSH server</span>
      {server.address ? <span>{server.address}</span> : <span>no address set</span>}
      {server.folder ? <code>{server.folder}</code> : null}
    </span>
  );
}

const FRESH: Record<Freshness, string> = {
  none: "Not checked",
  looking: "Looking now",
  fresh: "Fresh",
  stale: "Stale",
  absent: "Nothing deployed",
  unreachable: "Unreachable",
};

/**
 * The four readings of the head. How the services are and how the last attempt ended are two facts side by
 * side: a healthy service does not hide a failed update, and a failed update does not colour the services.
 */
function HeadFacts({ environment, observation, now, fresh, last }: Facts) {
  const { name, deployment } = environment;
  const report = observation.status?.value;
  const recovery = observation.timeline?.value.recovery;
  const versions = [...new Set((report?.services ?? []).map((one) => one.version).filter(Boolean))];
  const recorded =
    deployment && !deployment.running && !deployment.failed ? deployment.release?.version : null;
  // The history of the server knows which version counts as active, also after an attempt that stopped.
  const active: { value: string | null; from: string } = recovery
    ? {
        value: recovery.active,
        from: recovery.active ? "Seen on the server" : "The server names no active version",
      }
    : versions.length === 1 && versions[0]
      ? { value: versions[0], from: "The version of its services" }
      : recorded
        ? { value: recorded, from: "Recorded by the last deployment here, not seen on the server" }
        : {
            value: null,
            from:
              observation.status?.absent === true
                ? "The server holds no deployment"
                : fresh.state === "none"
                  ? "Check the server to see it"
                  : "The server did not say it",
          };
  const old = fresh.state === "stale" || fresh.state === "unreachable";
  const seenAt = (observation.status ?? observation.timeline)?.at;
  return (
    <div className={e.frame}>
      <dl className={e.facts} aria-label={`How ${name} stands`}>
        <div className={e.fact}>
          <dt>Active version</dt>
          <dd>
            <span className={e.value} data-unknown={active.value === null || undefined}>
              {active.value ?? "Not known"}
            </span>
            <span className={e.sub}>{active.from}</span>
          </dd>
        </div>
        <div className={e.fact}>
          <dt>Services</dt>
          <dd>
            {report ? (
              <>
                <Mark outcome={standing(report)} />
                <span className={e.sub}>
                  {running(report) ?? summary(report)}
                  {old && seenAt ? `, as seen ${ago(seenAt, now)}` : ""}
                </span>
              </>
            ) : (
              <>
                <State tone="neutral">
                  {observation.status?.absent ? "Nothing deployed" : "Not known"}
                </State>
                <span className={e.sub}>
                  {observation.status?.absent
                    ? "No deployment files on the server"
                    : observation.statusProblem
                      ? "The server gave no report"
                      : "Not checked yet"}
                </span>
              </>
            )}
          </dd>
        </div>
        <div className={e.fact}>
          <dt>Server last seen</dt>
          <dd>
            <State tone={fresh.tone}>{FRESH[fresh.state]}</State>
            <span className={e.sub}>
              {seenAt && fresh.state !== "looking" && fresh.state !== "unreachable"
                ? `${ago(seenAt, now)}, at ${moment(seenAt)}`
                : fresh.why}
            </span>
          </dd>
        </div>
        <div className={e.fact}>
          <dt>Last attempt</dt>
          <dd>
            <LastAttempt name={name} last={last} deployment={deployment} now={now} />
          </dd>
        </div>
      </dl>
    </div>
  );
}

function LastAttempt({
  name,
  last,
  deployment,
  now,
}: {
  name: string;
  last: TimelineEntry | null;
  deployment: Deployment | null;
  now: number;
}) {
  if (last) {
    const ending = endingOf(last);
    const words = `${entryTitle(last)}, ${ago(last.started, now)}`;
    return (
      <>
        <State tone={ending.tone}>{ending.word}</State>
        <span className={e.sub}>
          {last.job !== null ? <a href={href(name, "deploy", last.job)}>{words}</a> : words}
        </span>
      </>
    );
  }
  if (deployment) {
    return (
      <>
        {deployment.running ? (
          <State tone="accent">Running</State>
        ) : deployment.failed ? (
          <State tone="crit">Failed</State>
        ) : (
          <State tone="good">Succeeded</State>
        )}
        <span className={e.sub}>
          <a href={href(name, "deploy", deployment.id)}>{deployment.title}</a>, from this workspace
        </span>
      </>
    );
  }
  return (
    <>
      <State tone="neutral">None recorded</State>
      <span className={e.sub}>This workspace started no deployment yet</span>
    </>
  );
}

function RunningNote({ name, deployment }: { name: string; deployment: Deployment }) {
  const at = deployment.stages?.at(-1)?.stage;
  return (
    <Callout
      title={`Running now: ${deployment.title}`}
      role="status"
      action={
        <a className={s.button} href={href(name, "deploy", deployment.id)}>
          {deployment.waiting_in_terminal ? "Follow it" : "Open it"}
        </a>
      }
    >
      {at ? `Stage: ${stageName(at)}. ` : ""}
      {deployment.waiting_in_terminal
        ? "It waits for an answer in the terminal where it was started."
        : deployment.origin === "terminal"
          ? "It was started in a terminal."
          : "It may wait for your answer."}
    </Callout>
  );
}

/** What stands in place of a part that needs a look at the server, before there was one. */
function NotSeen({ environment, what, problem }: Facts & { what: string; problem: string | null }) {
  const { name, server } = environment;
  if (!server.address) return null;
  return (
    <Callout
      tone={problem ? "bad" : "neutral"}
      title={problem ? "The server could not be reached" : "Not checked yet"}
      role={problem ? "alert" : "status"}
    >
      {problem ? (
        <>
          {/[.?!]$/.test(problem) ? problem : `${problem}.`} Can this computer open an SSH
          connection to {server.address}? Until it can, nothing here says how {name} is.
        </>
      ) : (
        <>
          {what} are read from {server.address} over SSH. This page does not connect by itself: it
          asks when you press “Check the server”.
        </>
      )}
    </Callout>
  );
}

function Overview(facts: Facts) {
  const { environment, observation, now, fresh, last } = facts;
  const { name, deployment } = environment;
  const report = observation.status?.value;
  const timeline = observation.timeline?.value;
  const old = fresh.state === "stale" || fresh.state === "unreachable";
  const findings = report?.findings.filter(
    (one) => one.outcome === "fail" || one.outcome === "warn",
  );
  const unsettled = timeline?.recovery?.settled === false;
  const hold = report?.findings.find((one) => one.label === "hold");
  const nothing = !observation.status && !observation.timeline;
  const healthy =
    report?.outcome === "ok" ? " The services that run are healthy all the same." : "";
  return (
    <>
      {nothing ? (
        <NotSeen
          {...facts}
          what="Services, versions and what was done there"
          problem={observation.statusProblem ?? observation.timelineProblem}
        />
      ) : null}
      {!nothing && observation.statusProblem ? (
        <Callout tone="bad" title="The last look got no report of the services" role="alert">
          {observation.statusProblem} What is shown is from before.
        </Callout>
      ) : null}
      {!nothing && fresh.state === "stale" ? (
        <Callout tone="warn" title="This is stale" role="status">
          {fresh.why} Check the server again before deciding on it.
        </Callout>
      ) : null}
      {hold ? (
        <Callout title="No release goes out now" role="status">
          <Sentence>{hold.detail}</Sentence>. <code>orcargo hold --server --end</code> in a terminal
          ends it.
        </Callout>
      ) : null}
      {unsettled || (last && bad(last.ending)) || findings?.length ? (
        <section className={e.attention} aria-label="Needs attention">
          {unsettled ? (
            <Callout
              tone="bad"
              title="The last attempt is not settled"
              action={
                <a className={s.button} href={href(name, "recovery")}>
                  Ways back
                </a>
              }
            >
              It stopped part of the way, and a person must decide how it goes on.{healthy}
            </Callout>
          ) : last && bad(last.ending) ? (
            <Callout
              tone="bad"
              title={`${entryTitle(last)}: ${ENDINGS[last.ending].word.toLowerCase()}`}
              action={
                <a
                  className={s.button}
                  href={last.job !== null ? href(name, "deploy", last.job) : href(name, "recovery")}
                >
                  {last.job !== null ? "Stages and output" : "Recovery"}
                </a>
              }
            >
              <Sentence>{last.message ?? "No message was recorded."}</Sentence>
              {healthy}
            </Callout>
          ) : null}
          {findings?.map((one) => (
            <Callout
              key={`${one.label}-${one.detail}`}
              tone={one.outcome === "fail" ? "bad" : "warn"}
              title={`${one.label}: ${OUTCOMES[one.outcome].word.toLowerCase()}`}
            >
              <Sentence>{one.detail}</Sentence>
            </Callout>
          ))}
        </section>
      ) : null}
      {report ? (
        <Card
          title="Services"
          flush
          actions={
            <a className={e.cardLink} href={href(name, "services")}>
              All services and checks
            </a>
          }
        >
          {report.services?.length ? (
            <ServiceTable report={report} old={old} />
          ) : (
            <p className={s.empty}>The report names no service.</p>
          )}
        </Card>
      ) : null}
      {timeline || deployment ? (
        <Card
          title="Last attempts"
          flush
          actions={
            <a className={e.cardLink} href={href(name, "releases")}>
              All attempts and releases
            </a>
          }
        >
          {timeline ? (
            <>
              {timeline.server !== "read" ? (
                <div className={e.pad}>
                  <div className={e.wide}>
                    <ServerHistory timeline={timeline} />
                  </div>
                </div>
              ) : null}
              <AttemptList environment={name} entries={timeline.entries.slice(0, 3)} now={now} />
            </>
          ) : deployment ? (
            <p className={s.empty}>
              The last deployment from this workspace:{" "}
              <a className={e.inline} href={href(name, "deploy", deployment.id)}>
                {deployment.title}
              </a>
              . What a terminal on the server did is not read yet.
            </p>
          ) : null}
        </Card>
      ) : null}
    </>
  );
}

function ServicesPart(facts: Facts & { onCheck: () => void }) {
  const { environment, observation, fresh, onCheck } = facts;
  const { name, server } = environment;
  const report = observation.status?.value;
  const old = fresh.state === "stale" || fresh.state === "unreachable";
  return (
    <>
      {!observation.status ? (
        <NotSeen
          {...facts}
          what="The services and their checks"
          problem={observation.statusProblem}
        />
      ) : report ? (
        <>
          {old ? (
            <Callout tone="warn" title="This is stale" role="status">
              {fresh.why}
            </Callout>
          ) : null}
          <Services report={report} old={old} />
        </>
      ) : (
        <Callout title="Nothing is deployed there" role="status">
          The server answered and holds no deployment files in <code>{server.folder}</code>. A first
          deployment puts them there.
        </Callout>
      )}
      <Card
        title="Readiness of the server"
        description="Checks the files that are on the server now. A release is checked in its own review."
      >
        <div className={s.said}>
          <Button onClick={onCheck} disabled={!server.address}>
            Run the readiness check
          </Button>
          <p className={s.quiet}>
            The same report of the services, in a terminal on {server.address ?? "the server"}, in{" "}
            {server.folder ?? "the deployment folder"}:
          </p>
          <CopyCommand command={`orcargo status -e ${shellArgument(name)}`} />
        </div>
      </Card>
    </>
  );
}
