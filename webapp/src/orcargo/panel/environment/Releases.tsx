import { useEffect, useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { send } from "../../api";
import s from "../../page.module.css";
import { Button, Mark, moment, Sentence, State, When } from "../../parts";
import {} from "../../report";
import { useLook } from "../../useLook";
import { Field, Problem, useSending } from "../fields";
import { environmentPath, go } from "../route";
import { who } from "../who";
import type { Environment, Review, Timeline, TimelineEntry } from "./contract";
import e from "./environment.module.css";
import {
  ago,
  BOUND,
  bad,
  DATABASE,
  endingOf,
  entryTitle,
  fieldsOf,
  refusedBy,
  reviewDifferences,
  shortDigest,
  shortId,
  shortRevision,
  span,
  toFixIn,
  unchecked,
} from "./model";
import type { Observation } from "./observations";
import { Cell } from "./Services";

const ORIGINS = { panel: "from the panel", terminal: "from a terminal", server: "on the server" };

/** Why the history of the server is not in the list, when it is not. */
export function ServerHistory({ timeline }: { timeline: Timeline }) {
  if (timeline.server === "read") return null;
  const said = {
    absent: [
      "The server holds no history yet",
      "Nothing was installed or updated there by Orcargo. The list holds what this workspace recorded.",
    ],
    unreachable: [
      "The history on the server could not be read",
      "The list holds only what this workspace recorded. What a terminal on the server did is missing.",
    ],
    too_old: [
      "The Orcargo on the server is too old to tell its history",
      "Update Orcargo on the server to see what was done there. The list holds what this workspace recorded.",
    ],
  }[timeline.server];
  return (
    <Callout tone={timeline.server === "absent" ? "neutral" : "warn"} title={said[0]} role="status">
      {timeline.reason ? `${timeline.reason} ` : ""}
      {said[1]}
    </Callout>
  );
}

/** What was done to an environment, newest first: from a terminal, the panel and the server, in one list. */
export function AttemptList({
  environment,
  entries,
  now,
}: {
  environment: string;
  entries: TimelineEntry[];
  now: number;
}) {
  if (entries.length === 0) {
    return <p className={s.empty}>Nothing is recorded for this environment yet.</p>;
  }
  return (
    <ul className={`${s.rows} ${s.timeline}`} aria-label="Attempts">
      {entries.map((one) => {
        const ending = endingOf(one);
        const database = DATABASE[one.database];
        return (
          <li
            key={`${one.kind}-${one.started}-${one.job}`}
            className={s.row}
            data-tone={ending.tone}
          >
            <div className={s.what}>
              <span className={e.entryTitle}>
                {entryTitle(one)}
                <State tone={ending.tone}>{ending.word}</State>
              </span>
              <span className={s.quiet}>
                <When at={one.started} /> ({ago(one.started, now)}) ·{" "}
                {one.by ? who(one.by) : "nobody recorded"} · {ORIGINS[one.origin]}
                {one.finished !== null ? ` · took ${span(one.finished - one.started)}` : ""}
              </span>
              {one.database !== "unchanged" && (bad(one.ending) || one.ending === "unknown") ? (
                <span>
                  <State tone={database.tone}>{database.word}</State>
                </span>
              ) : null}
              {one.let_through ? (
                <>
                  <span className={e.message}>
                    <State tone="warn">Let through</State> {one.let_through.reason}
                  </span>
                  <span className={s.quiet}>
                    Against it: <Sentence>{one.let_through.refusals.join("; ")}</Sentence>
                  </span>
                </>
              ) : null}
              {one.message ? (
                <span className={e.message}>
                  <Sentence>{one.message}</Sentence>
                </span>
              ) : null}
            </div>
            {one.job !== null ? (
              <div className={s.actions}>
                <a
                  className={s.button}
                  href={`#/${environmentPath(environment, "deploy", one.job)}`}
                  aria-label={`Open ${entryTitle(one)}, ${moment(one.started)}`}
                >
                  {one.ending === "running" ? "Follow" : "Stages and output"}
                </a>
              </div>
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}

/** Choosing a release, reading its review, and starting its deployment. Then every attempt. */
export function Releases({
  environment,
  observation,
  keepReview,
  now,
  onChange,
}: {
  environment: Environment & { server: NonNullable<Environment["server"]> };
  observation: Observation;
  keepReview: (review: Review | null) => void;
  now: number;
  onChange: () => void;
}) {
  const { name, server, deployment } = environment;
  const tags = useLook(
    () => send<string[]>("workspace/versions", "POST", { environment: name }),
    null,
  );
  const read = observation.review;
  const [version, setVersion] = useState(read?.value.version ?? "");
  // A server that is known to hold nothing gets its first install; one that runs a version gets an update.
  const guess = () => {
    if (read) return read.value.first ? "install" : "update";
    if (server.can_install !== server.can_update) return server.can_install ? "install" : "update";
    if (observation.status?.absent) return "install";
    return observation.timeline?.value.recovery?.active ? "update" : "";
  };
  const [mode, setMode] = useState(guess);
  const [changed, setChanged] = useState<string[] | null>(null);
  const reading = useSending();
  const starting = useSending();
  const mayDeploy = server.can_install || server.can_update;
  const running = deployment?.running ?? false;
  const review = read && read.value.version === version ? read : null;

  const ask = () =>
    send<Review>("workspace/review", "POST", {
      environment: name,
      version,
      first: mode === "install",
    });

  return (
    <>
      {running && deployment ? (
        <Callout
          title="A deployment is running"
          role="status"
          action={
            <a className={s.button} href={`#/${environmentPath(name, "deploy", deployment.id)}`}>
              Follow it
            </a>
          }
        >
          {deployment.title}. Another one can start when it has ended.
        </Callout>
      ) : null}
      {!server.address || !server.folder ? (
        <Callout tone="warn" title="This environment names no server" role="status">
          Set <code>server.address</code> for it in <code>orcargo.yaml</code>, then open this page
          again.
        </Callout>
      ) : !mayDeploy ? (
        <Callout tone="warn" title="Nothing to deploy with" role="status">
          This environment has no install or update steps in <code>orcargo.yaml</code>.
        </Callout>
      ) : (
        <Card
          title="Review a release"
          description="Reading a review changes nothing on the server."
        >
          <form
            className={`${s.form} ${e.frame}`}
            onSubmit={reading.submit(async () => {
              setChanged(null);
              keepReview(await ask());
            })}
          >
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
            <div className={e.pick}>
              <label className={s.field}>
                <span>Release</span>
                <select
                  value={version}
                  onChange={(event) => {
                    setVersion(event.target.value);
                    setChanged(null);
                  }}
                  required
                >
                  <option value="">
                    {tags.looking ? "Reading Git tags…" : "Choose a Git tag"}
                  </option>
                  {tags.seen?.value.map((one) => (
                    <option key={one} value={one}>
                      {one}
                    </option>
                  ))}
                  {version && !tags.seen?.value.includes(version) ? (
                    <option value={version}>{version}</option>
                  ) : null}
                </select>
              </label>
              <label className={s.field}>
                <span>Deployment type</span>
                <select
                  value={mode}
                  onChange={(event) => {
                    setMode(event.target.value);
                    keepReview(null);
                  }}
                  required
                >
                  <option value="">Choose deployment type</option>
                  {server.can_install ? <option value="install">First deployment</option> : null}
                  {server.can_update ? <option value="update">Update existing stack</option> : null}
                </select>
              </label>
              <button
                type="submit"
                className={s.button}
                data-tone={review ? "plain" : "main"}
                disabled={reading.held}
              >
                {reading.sending ? "Reading…" : review ? "Read it again" : "Read the review"}
              </button>
            </div>
            <Problem state={reading} />
          </form>
        </Card>
      )}
      {review ? (
        <ReviewSurface
          key={review.value.id}
          review={review.value}
          readAt={review.at}
          now={now}
          changed={changed}
          blocked={
            running ? "A deployment is running. This one can start when it has ended." : null
          }
          starting={starting}
          onStart={(reason) =>
            starting.submit(async () => {
              const again = await ask();
              if (again.id !== review.value.id) {
                const differences = reviewDifferences(review.value, again);
                setChanged(
                  differences.length > 0
                    ? differences
                    : ["Something that was reviewed changed. This page cannot name it."],
                );
                keepReview(again);
                return;
              }
              setChanged(null);
              const { id } = await send<{ id: number }>("workspace/deploy", "POST", {
                environment: name,
                version: again.version,
                first: again.first,
                address: again.address,
                folder: again.folder,
                review: again.id,
                ...(reason === null ? {} : { override: reason }),
              });
              onChange();
              go(environmentPath(name, "deploy", id));
            })()
          }
        />
      ) : null}
      <Card
        title="Attempts"
        description="Updates, installs, rollbacks, backups, restores and drills, from a terminal and from the panel."
        flush
      >
        {observation.timeline ? (
          <>
            {observation.timeline.value.server !== "read" ? (
              <div className={e.pad}>
                <div className={e.wide}>
                  <ServerHistory timeline={observation.timeline.value} />
                </div>
              </div>
            ) : null}
            <AttemptList
              environment={name}
              entries={observation.timeline.value.entries}
              now={now}
            />
            {observation.timeline.value.entries.length > 0 ? (
              <p className={`${s.quiet} ${e.foot}`}>
                What the server wrote down and what this workspace started are one entry only when
                both carry the same deployment id. A deployment to an older Orcargo can stand here
                twice.
              </p>
            ) : null}
          </>
        ) : (
          <p className={s.empty}>
            {observation.timelineProblem
              ? `The attempts could not be read: ${observation.timelineProblem}`
              : "Not read yet. Check the server to see what was done there and from this workspace."}
            {deployment ? (
              <>
                {" "}
                <a
                  className={e.inline}
                  href={`#/${environmentPath(name, "deploy", deployment.id)}`}
                >
                  The last deployment from this workspace: {deployment.title}
                </a>
              </>
            ) : null}
          </p>
        )}
      </Card>
    </>
  );
}

const yesNo = (fits: boolean | null) =>
  fits === null ? (
    <State tone="neutral">Not checked</State>
  ) : fits ? (
    <State tone="good">Fits</State>
  ) : (
    <State tone="crit">Does not fit</State>
  );

/**
 * What a release would do, read in the order of the decision: where, which version, which images, what
 * changes in the declarations, what could not be checked, what happens to service and data. The button is last.
 */
function ReviewSurface({
  review,
  readAt,
  now,
  changed,
  blocked,
  starting,
  onStart,
}: {
  review: Review;
  readAt: number;
  now: number;
  /** What differs from the review that was read before this one; null when nothing was compared. */
  changed: string[] | null;
  blocked: string | null;
  starting: ReturnType<typeof useSending>;
  /** Starts it; with a reason when the rules of the environment refuse it. */
  onStart: (reason: string | null) => void;
}) {
  const doubts = unchecked(review);
  const refused = refusedBy(review);
  const toFix = toFixIn(review);
  const toSee = review.findings.filter((one) => one.outcome === "warn");
  const unfit = review.images.filter((one) => one.platform_ok === false);
  const changes = review.changes;
  const quiet =
    changes !== null &&
    changes.added.length +
      changes.removed.length +
      changed_(changes.changed) +
      changes.variables_added.length +
      changes.variables_removed.length ===
      0;
  const steps = review.steps;
  // What changed is told where the keyboard is, as it changes what the button below means.
  const notice = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (changed) notice.current?.focus();
  }, [changed]);
  const bound = BOUND[review.bound];
  const [accepted, setAccepted] = useState(false);
  const [reason, setReason] = useState("");
  const stop =
    blocked ??
    (toFix.length > 0
      ? "The review found something to fix. Fix it, then read the review again."
      : unfit.length > 0
        ? "An image does not fit the platform of the server."
        : review.bound === "not_bound" && !accepted
          ? "Tick the box above to go on without it."
          : refused !== null && reason.trim() === ""
            ? "Write why this release goes on, or wait until the environment takes it."
            : null);
  return (
    <section className={e.review} aria-labelledby="review">
      <header className={e.reviewHead}>
        <h2 id="review">
          Review of {review.version} for {review.environment}
        </h2>
        <span className={s.quiet}>
          Read {ago(readAt, now)} · id <code title={review.id}>{shortId(review.id)}</code>
        </span>
      </header>
      {changed ? (
        <div className={e.pad} style={{ paddingTop: 16 }}>
          <div className={e.wide} ref={notice} tabIndex={-1}>
            <Callout tone="warn" title="The review changed since you read it" role="alert">
              <ul className={s.points} style={{ color: "inherit" }}>
                {changed.map((one) => (
                  <li key={one}>{one}</li>
                ))}
              </ul>
              Nothing was started. What is below is the new review: read it, then decide again.
            </Callout>
          </div>
        </div>
      ) : null}
      <ol className={e.sections}>
        <li className={e.section}>
          <h3>Where it goes</h3>
          <dl className={e.pairs}>
            <dt>Environment</dt>
            <dd>
              <strong>{review.environment}</strong>
            </dd>
            <dt>Server</dt>
            <dd>{review.address}</dd>
            <dt>Folder</dt>
            <dd>
              <code>{review.folder}</code>
            </dd>
            <dt>Platform</dt>
            <dd>{review.platform ?? <State tone="neutral">Not known</State>}</dd>
          </dl>
        </li>
        <li className={e.section}>
          <h3>{review.first ? "First install" : "Update"}</h3>
          <p className={e.move}>
            <span data-from>
              {review.first ? "nothing yet" : (review.active ?? "version not known")}
            </span>
            <span aria-hidden>→</span>
            <span className={s.hidden}>to</span>
            <span>{review.version}</span>
          </p>
          <dl className={e.pairs}>
            <dt>Git tag</dt>
            <dd>
              <code>{review.tag}</code>
            </dd>
            <dt>Commit</dt>
            <dd>
              <code>{review.revision}</code>
            </dd>
          </dl>
        </li>
        <li className={e.section} data-care={unfit.length > 0 || undefined}>
          <h3>Images</h3>
          {review.images.length === 0 ? (
            <p className={s.quiet}>The review names no image.</p>
          ) : (
            <div className={e.grid} data-kind="images">
              <div className={e.gridHead} aria-hidden>
                <span>Service</span>
                <span>Image</span>
                <span>Runs now</span>
                <span>To be pulled</span>
                <span>Platform</span>
              </div>
              <ul aria-label="Images">
                {review.images.map((one) => (
                  <li key={one.service} className={e.gridRow}>
                    <Cell label="Service">
                      <strong>{one.service}</strong>
                    </Cell>
                    <Cell label="Image" wide>
                      <code>{one.reference}</code>
                    </Cell>
                    <Cell label="Runs now">
                      {one.running ? (
                        <code className={e.digest} title={one.running}>
                          {shortDigest(one.running)}
                        </code>
                      ) : (
                        <span className={e.sub}>{review.first ? "nothing yet" : "not known"}</span>
                      )}
                    </Cell>
                    <Cell label="To be pulled">
                      {one.digest ? (
                        <>
                          <code className={e.digest} title={one.digest}>
                            {shortDigest(one.digest)}
                          </code>
                          <span className={e.sub}>
                            {one.running === one.digest ? "the same image" : "a new image"}
                          </span>
                        </>
                      ) : (
                        <State tone="neutral">Not known</State>
                      )}
                    </Cell>
                    <Cell label="Platform">{yesNo(one.platform_ok)}</Cell>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </li>
        <li className={e.section}>
          <h3>Changes in the declarations</h3>
          {changes === null ? (
            <p>
              <State tone="neutral">Not compared</State>{" "}
              <span className={s.quiet}>The reason is under “Could not be checked”.</span>
            </p>
          ) : quiet ? (
            <p className={s.quiet}>
              Services, ports, mounts and the names of variables stay as they are.
            </p>
          ) : (
            <ul className={e.plain}>
              {changes.added.map((one) => (
                <li key={`+${one}`}>
                  <State tone="accent">New service</State> <strong>{one}</strong>
                </li>
              ))}
              {changes.removed.map((one) => (
                <li key={`-${one}`}>
                  <State tone="warn">Service removed</State> <strong>{one}</strong>
                </li>
              ))}
              {changes.changed.map((one) => (
                <li key={`~${one.service}`}>
                  <State tone="neutral">Changed</State> <strong>{one.service}</strong>
                  <span className={s.quiet}>{fieldsOf(one.fields)}</span>
                </li>
              ))}
              {changes.variables_added.length > 0 ? (
                <li>
                  <State tone="accent">New variables</State>
                  {changes.variables_added.map((one) => (
                    <code key={one}>{one}</code>
                  ))}
                </li>
              ) : null}
              {changes.variables_removed.length > 0 ? (
                <li>
                  <State tone="warn">Variables removed</State>
                  {changes.variables_removed.map((one) => (
                    <code key={one}>{one}</code>
                  ))}
                </li>
              ) : null}
            </ul>
          )}
          {changes ? (
            <p className={s.quiet}>Names only: no value of a variable is read here.</p>
          ) : null}
        </li>
        <li className={e.section} data-care={doubts.length > 0 || undefined}>
          <h3>Could not be checked</h3>
          {doubts.length === 0 ? (
            <p className={s.quiet}>Everything this review asks about got an answer.</p>
          ) : (
            <>
              <p className={s.quiet}>
                None of this is known to be good. Deploying means accepting it as it is.
              </p>
              <ul className={e.why}>
                {doubts.map((one) => (
                  <li key={`${one.what}-${one.why}`}>
                    <strong>{one.what}</strong>
                    <span>{one.why}</span>
                  </li>
                ))}
              </ul>
            </>
          )}
        </li>
        <li className={e.section} data-care={toFix.length + toSee.length > 0 || undefined}>
          <h3>Service and data</h3>
          <ul className={e.plain}>
            <li>
              {review.first
                ? "The services start for the first time: nothing that runs is stopped."
                : "The services that change are stopped and started again. Expect a short interruption; how long is not measured before it happens."}
            </li>
            {steps ? (
              <li>
                {steps.before_migrate + steps.migrate + steps.after_migrate === 0
                  ? "No steps are configured for an update."
                  : `Steps: ${steps.before_migrate} before the migration, ${steps.migrate} that ${
                      steps.migrate === 1 ? "migrates" : "migrate"
                    } the database, ${steps.after_migrate} after it.`}
              </li>
            ) : null}
            <li>
              {review.backup ? (
                <State tone="good">Backup command set</State>
              ) : (
                <State tone="warn">No backup command</State>
              )}
              <span>
                {review.backup
                  ? "A backup can be made before the database changes."
                  : "The database cannot be put back by Orcargo if a migration goes wrong."}
              </span>
            </li>
          </ul>
          {review.findings.length > 0 ? (
            <ul className={e.plain} aria-label="Checks of the review">
              {review.findings
                .filter((one) => one.outcome !== "unknown")
                .map((one) => (
                  <li key={`${one.label}-${one.detail}`}>
                    <Mark outcome={one.outcome} />
                    <strong>{one.label}</strong>
                    <span className={s.quiet}>{one.detail}</span>
                  </li>
                ))}
            </ul>
          ) : null}
        </li>
      </ol>
      <div className={e.approve}>
        <p>
          <strong>
            {review.first ? "Install" : "Deploy"} {review.version} on {review.address}
          </strong>
          {doubts.length > 0
            ? `, with ${doubts.length} ${doubts.length === 1 ? "thing" : "things"} not checked`
            : ""}
          {toSee.length > 0
            ? `, ${toSee.length} ${toSee.length === 1 ? "warning" : "warnings"} to look at`
            : ""}
          .
        </p>
        <div className={e.bound} data-tone={bound.tone}>
          <State tone={bound.tone}>{bound.word}</State>
          <p>
            {bound.said}
            {review.bound_reason ? ` ${review.bound_reason}` : ""}
          </p>
          {review.bound === "not_bound" ? (
            <label className={`${s.check} ${s.pledge}`}>
              <input
                type="checkbox"
                checked={accepted}
                onChange={(event) => setAccepted(event.target.checked)}
              />
              <span>I accept that the server may run images this review did not see.</span>
            </label>
          ) : null}
        </div>
        {refused !== null ? (
          <div className={e.bound} data-tone="crit">
            <State tone="crit">Not taken now</State>
            <p>
              <Sentence>{refused}</Sentence>
            </p>
            <Field
              label="Why it goes on all the same"
              value={reason}
              onChange={(event) => setReason(event.target.value)}
              maxLength={300}
              hint="Only for an emergency. Your name and this reason stay in the history."
            />
          </div>
        ) : null}
        <p className={s.quiet}>
          Orcargo reads the review once more. When it is still this one, the deployment starts and
          asks you to approve review <code title={review.id}>{shortId(review.id)}</code> before a
          file is sent.
        </p>
        <div className={s.actions}>
          <Button
            tone="main"
            disabled={starting.held || stop !== null}
            onClick={() => onStart(refused === null ? null : reason.trim())}
          >
            {starting.sending
              ? "Reading the review again…"
              : changed
                ? "Start with the new review"
                : "Start deployment"}
          </Button>
          {stop ? <span className={s.hint}>{stop}</span> : null}
        </div>
        <Problem state={starting} />
      </div>
    </section>
  );
}

const changed_ = (all: { fields: unknown[] }[]) => all.length;
