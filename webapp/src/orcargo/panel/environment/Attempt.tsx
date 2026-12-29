import { IconX } from "@tabler/icons-react";
import { type ReactNode, useState } from "react";
import type { DeskTone } from "@/components/desk/ToneChip";
import { Callout } from "@/components/page/Callout";
import { stagesOf } from "../../flow";
import s from "../../page.module.css";
import { Button, Flow, moment, PageHead, State, When } from "../../parts";
import { useJob } from "../../useJob";
import { environmentPath } from "../route";
import { who } from "../who";
import type { DeploymentJob } from "./contract";
import e from "./environment.module.css";
import { LogPane } from "./LogPane";
import { ago, deploymentStages, shortId, shortRevision, span, stageName } from "./model";
import { type Observation, useNarrow, useNow } from "./observations";

/** How many of the last lines stand beside what went wrong. */
const TAIL = 12;

const clock = (at: Date) => at.toLocaleTimeString([], { hour12: false });

/** What went wrong. The words for a terminal point to the lines above them; here those come below. */
function reasonOf(problem: string | null): string | undefined {
  return problem?.startsWith("the server did not finish it")
    ? "The server did not finish it. Its last lines say why."
    : problem?.split("\n\n")[0];
}

/**
 * One deployment, from a terminal or from the panel: who started it, its stages with the time each took,
 * whether news still arrives, what it asks or where it stopped, and below that everything it printed.
 */
export function Attempt({
  environment,
  id,
  read,
  target,
  onEnd,
}: {
  environment: string;
  id: number;
  /** Where the environment is, for the head. */
  target: ReactNode;
  /** The review this panel read last, to say whether the question is about the same one. */
  read: Observation["review"];
  onEnd: () => void;
}) {
  const { job, lines, missing, problem, news, question, reply } = useJob<DeploymentJob>({
    remote: environment,
    only: id,
    onEnd,
  });
  const now = useNow(job?.running ? 1_000 : 60_000);
  const [open, setOpen] = useState<boolean | null>(null);
  // Six stages side by side need the room of a desk; beside the menu a tablet has less.
  const upright = useNarrow(1180);

  const head = (
    <PageHead
      title={job ? job.title : `Attempt ${id}`}
      back={{
        href: `#/${environmentPath(environment, "releases")}`,
        words: `${environment}, releases`,
      }}
      lead={target}
    />
  );
  if (!job) {
    return (
      <>
        {head}
        {problem ? (
          <Callout tone="bad" title="This attempt cannot be read" role="alert">
            {problem} It may belong to another environment, or its file is gone from this workspace.
          </Callout>
        ) : (
          <p className={s.quiet} role="status">
            Reading the attempt…
          </p>
        )}
      </>
    );
  }

  const staged = deploymentStages(job, now);
  const old = staged
    ? null
    : stagesOf(
        { title: job.title, running: job.running, problem: job.problem, asks: question !== null },
        lines,
        missing,
      );
  const asks = question !== null && !job.waiting_in_terminal;
  const failed = !job.running && job.problem !== null;
  const through = !job.running && !failed && (staged ? staged.at === "verify" : true);
  const state: { word: string; tone: DeskTone } = job.running
    ? job.waiting_in_terminal
      ? { word: "Waiting in a terminal", tone: "warn" }
      : asks
        ? { word: "Waiting for your answer", tone: "warn" }
        : { word: "Running", tone: "accent" }
    : failed
      ? { word: "Failed", tone: "crit" }
      : through
        ? { word: "Finished", tone: "good" }
        : { word: "Ended early", tone: "neutral" };
  const said = job.running
    ? job.waiting_in_terminal
      ? "The deployment waits for an answer in a terminal."
      : asks
        ? "The deployment waits for your answer."
        : staged?.at
          ? `Now: ${stageName(staged.at)}.`
          : "The deployment runs."
    : failed
      ? `The deployment failed${staged?.failed ? ` at: ${stageName(staged.failed)}` : ""}.`
      : "The deployment ended.";
  // Once the release was sent, its files are in the folder of the server, however the deployment ended.
  const sent = job.stages?.some((one) => one.stage !== "review" && one.stage !== "approval");
  const all = lines.join("\n").replace(/\n+$/, "").split("\n");
  const count = all.length === 1 && all[0] === "" ? 0 : all.length + missing;
  const release = job.release;
  const same = release && read?.value.id === release.review;
  const elapsed = span((job.finished ?? now) - job.started);
  const shown = open ?? !(staged || old);

  return (
    <>
      {head}
      {/* One sentence when the deployment moves on; the lines it prints are not read out. */}
      <p className={s.hidden} role="status">
        {said}
      </p>
      <dl className={e.readings}>
        <div>
          <dt>State</dt>
          <dd>
            <State tone={state.tone}>{state.word}</State>
          </dd>
        </div>
        <div>
          <dt>Started</dt>
          <dd>
            <When at={job.started} />
            {job.by ? `, by ${who(job.by)}` : ""}
          </dd>
        </div>
        {job.answered_by?.length ? (
          <div>
            <dt>{sent ? "Approved by" : "Answered by"}</dt>
            <dd>{job.answered_by.map(who).join(", ")}</dd>
          </div>
        ) : null}
        <div>
          <dt>From</dt>
          <dd>
            {job.origin === "terminal"
              ? "A terminal"
              : job.origin === "panel"
                ? "The panel"
                : "Not recorded"}
          </dd>
        </div>
        <div>
          <dt>{job.running ? "Running for" : "Took"}</dt>
          <dd>{job.running || job.finished !== null ? elapsed : "Not known"}</dd>
        </div>
        <div>
          <dt>News</dt>
          <dd>
            {!job.running ? (
              job.finished !== null ? (
                `Ended ${moment(job.finished)}`
              ) : (
                "Ended, the moment is not recorded"
              )
            ) : problem ? (
              <>
                <State tone="warn">No news</State>
                {news ? `last answer ${clock(news)}` : "no answer yet"}
              </>
            ) : (
              <>
                <State tone="accent">Live</State>
                {news ? `last answer ${clock(news)}` : null}
              </>
            )}
          </dd>
        </div>
      </dl>
      {release ? (
        <dl className={e.readings}>
          <div>
            <dt>Version</dt>
            <dd>{release.version}</dd>
          </div>
          <div>
            <dt>Commit</dt>
            <dd>
              <code title={release.revision}>{shortRevision(release.revision)}</code>
            </dd>
          </div>
          <div>
            <dt>Review</dt>
            <dd>
              <code title={release.review}>{shortId(release.review)}</code>
            </dd>
          </div>
          {release.address || release.folder ? (
            <div>
              <dt>Target</dt>
              <dd>
                {release.address} {release.folder ? <code>{release.folder}</code> : null}
              </dd>
            </div>
          ) : null}
        </dl>
      ) : null}

      {job.running && problem ? (
        <Callout tone="warn" title="No news from the deployment" role="alert">
          {problem} The deployment itself may still run: it is a program of its own. This page keeps
          asking.
        </Callout>
      ) : null}

      {job.running && job.waiting_in_terminal ? (
        <Callout tone="warn" title="It waits for an answer in a terminal" role="status">
          This deployment was started in a terminal{job.by ? ` (${who(job.by)})` : ""}. Its question
          is asked and answered there. This page follows it and cannot answer for it.
        </Callout>
      ) : null}

      {asks && question ? (
        <section className={e.ask} aria-labelledby="ask">
          <h2 id="ask">{question.text}</h2>
          {release ? (
            <p>
              You answer for review <code title={release.review}>{shortId(release.review)}</code>:
              version {release.version}, commit{" "}
              <code title={release.revision}>{shortRevision(release.revision)}</code>
              {release.address ? `, to ${release.address} ` : ""}
              {release.folder ? <code>{release.folder}</code> : null}.{" "}
              {same && read
                ? `It is the review you read ${ago(read.at, now)}.`
                : "This panel has not read a review with this id."}
            </p>
          ) : (
            <p className={s.quiet}>
              This deployment names no review. It may run with an older Orcargo.
            </p>
          )}
          {release && !same ? (
            <p>
              <a className={e.inline} href={`#/${environmentPath(environment, "releases")}`}>
                Read the review of {release.version} first
              </a>
            </p>
          ) : null}
          <div className={s.actions}>
            <Button onClick={() => void reply(false)}>No, stop here</Button>
            <Button tone="danger" onClick={() => void reply(true)}>
              {release ? `Deploy ${release.version} to ${environment}` : `Deploy to ${environment}`}
            </Button>
          </div>
        </section>
      ) : null}

      {failed ? (
        <section className={e.stopped} aria-labelledby="stopped">
          <h2 id="stopped">
            <IconX size={18} stroke={2.4} aria-hidden />
            {staged?.failed ? `Stopped at: ${stageName(staged.failed)}` : "It did not work"}
          </h2>
          <p className={s.why}>{reasonOf(job.problem)}</p>
          <p>
            {sent
              ? "The server had received the release. Whether its files, the services or the database changed is under Recovery, once the server is checked again."
              : staged
                ? "It stopped before the release was sent: no file reached the server."
                : "This deployment recorded no stages, so how far it came is not known."}
          </p>
          {count > 0 ? (
            <>
              <p className={s.quiet}>The last lines before it stopped:</p>
              <pre className={e.tail}>{all.slice(-TAIL).join("\n")}</pre>
            </>
          ) : null}
          {job.problem?.includes("\n\n") ? (
            <details className={s.more}>
              <summary>Technical details</summary>
              <pre className={s.output}>{job.problem}</pre>
            </details>
          ) : null}
          <div className={s.actions}>
            <a className={s.button} href={`#/${environmentPath(environment, "recovery")}`}>
              How to recover
            </a>
          </div>
        </section>
      ) : null}

      {!job.running && !failed ? (
        job.artifact === "differs" ? (
          <Callout tone="bad" title="What runs is not what was reviewed" role="alert">
            The deployment finished, and the images that run now have other digests than the
            reviewed ones. Look at the services before trusting this version.
          </Callout>
        ) : (
          <Callout title={through ? "Finished" : "Ended before the release ran"} role="status">
            {job.artifact === "matches"
              ? "The images that run are the reviewed ones."
              : job.artifact === "unknown"
                ? "Whether the images that run are the reviewed ones could not be checked."
                : through
                  ? "Nothing was reported wrong."
                  : sent
                    ? "The server had received the release. Whether it began to use it is under Recovery."
                    : staged
                      ? "It ended before the release was sent: no file reached the server."
                      : "It recorded no stages, so how far it came is not known."}
          </Callout>
        )
      ) : null}

      {staged ? (
        <section aria-label="Stages" className={s.now}>
          <div className={s.nowTop}>
            <Flow
              label="Stages of the deployment"
              stages={staged.stages}
              live={job.running}
              upright={upright}
            />
          </div>
          {job.running && count > 0 ? (
            // What it printed last, to see that it moves. Not read out: the stages are.
            <div className={s.nowActs} aria-hidden>
              <span className={s.quiet}>Last line of the output</span>
              <code className={e.latest}>{all.at(-1)}</code>
            </div>
          ) : null}
        </section>
      ) : old ? (
        <section aria-label="Stages" className={s.now}>
          <div className={s.nowTop}>
            <Flow
              label="How far it is"
              stages={old}
              live={job.running && !asks}
              upright={upright}
            />
          </div>
        </section>
      ) : (
        <p className={s.quiet}>
          This deployment recorded no stages, as an older Orcargo does. What it printed is below.
        </p>
      )}

      <details
        className={e.fold}
        open={shown}
        onToggle={(event) => setOpen(event.currentTarget.open)}
      >
        <summary>
          Full output
          <span>{count === 0 ? "nothing printed yet" : `${count.toLocaleString("en")} lines`}</span>
        </summary>
        {missing > 0 ? (
          <p className={s.quiet}>
            The first {missing.toLocaleString("en")} {missing === 1 ? "line is" : "lines are"} not
            shown here. The whole output is in this workspace:{" "}
            <code>
              .orcargo/{environment}/jobs/{job.id}.jsonl
            </code>
          </p>
        ) : null}
        <LogPane lines={lines} missing={missing} running={job.running} />
      </details>
    </>
  );
}
