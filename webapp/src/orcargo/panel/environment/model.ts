import type { DeskTone } from "@/components/desk/ToneChip";
import type { Stage } from "../../flow";
import type {
  Bound,
  ChangedField,
  Database,
  Deployment,
  DeploymentJob,
  Ending,
  RecoveryOption,
  Review,
  StageName,
  TimelineEntry,
} from "./contract";

/** The label of the finding about the rules of an environment; a written reason gets past this one only. */
const RULES = "release rules";

/** What the rules of the environment say against a release; null when they take it. */
export const refusedBy = (review: Review) =>
  review.findings.find((one) => one.label === RULES && one.outcome === "fail")?.detail ?? null;

/** What must be fixed before a release can work. No reason gets past it. */
export const toFixIn = (review: Review) =>
  review.findings.filter((one) => one.outcome === "fail" && one.label !== RULES);

/** After this many seconds what was seen on a server is called stale. */
export const STALE_AFTER = 300;

/** How long ago a moment was, in words that do not pretend to be exact. */
export function ago(at: number, now: number): string {
  const seconds = Math.max(0, Math.round(now - at));
  if (seconds < 45) return "just now";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 36) return `${hours} h ago`;
  const days = Math.round(hours / 24);
  return `${days} days ago`;
}

/** How long something took. */
export function span(seconds: number): string {
  const whole = Math.max(0, Math.round(seconds));
  if (whole < 60) return `${whole} s`;
  const minutes = Math.floor(whole / 60);
  if (minutes < 60) return `${minutes} min ${String(whole % 60).padStart(2, "0")} s`;
  return `${Math.floor(minutes / 60)} h ${String(minutes % 60).padStart(2, "0")} min`;
}

/**
 * How far what the page holds about a server can be believed. `none`: never asked while the panel was open.
 * `absent`: the server answered and holds no deployment. `unreachable`: the last try got no report.
 */
export type Freshness = "none" | "looking" | "fresh" | "stale" | "absent" | "unreachable";

export interface Seen {
  /** Seconds since 1970, by the clock of this browser. */
  at: number;
  /** Which deployment of the workspace was the last one then. */
  deployment: string;
  absent: boolean;
}

export function freshnessOf(
  seen: Seen | null,
  problem: string | null,
  looking: boolean,
  now: number,
  deployment: string,
): { state: Freshness; word: string; tone: DeskTone; why: string } {
  if (looking) {
    return { state: "looking", word: "Looking now", tone: "accent", why: "Asking the server." };
  }
  if (problem !== null) {
    return {
      state: "unreachable",
      word: "Unreachable",
      tone: "crit",
      why: seen
        ? `The last try got no report. What is shown is from ${ago(seen.at, now)}.`
        : "The last try got no report.",
    };
  }
  if (!seen) {
    return {
      state: "none",
      word: "Not checked",
      tone: "neutral",
      why: "This page has not asked the server yet.",
    };
  }
  if (seen.deployment !== deployment) {
    return {
      state: "stale",
      word: "Stale",
      tone: "warn",
      why: `Seen ${ago(seen.at, now)}, before the last deployment changed.`,
    };
  }
  if (now - seen.at > STALE_AFTER) {
    return { state: "stale", word: "Stale", tone: "warn", why: `Seen ${ago(seen.at, now)}.` };
  }
  if (seen.absent) {
    return {
      state: "absent",
      word: "Nothing deployed",
      tone: "neutral",
      why: `No deployment files on the server, seen ${ago(seen.at, now)}.`,
    };
  }
  return { state: "fresh", word: "Fresh", tone: "good", why: `Seen ${ago(seen.at, now)}.` };
}

/** What tells one state of the workspace's last deployment from the next. */
export const deploymentKey = (one: Deployment | null) =>
  JSON.stringify([one?.id ?? null, one?.running ?? null]);

export const ENDINGS: Record<Ending, { word: string; tone: DeskTone }> = {
  succeeded: { word: "Succeeded", tone: "good" },
  restored: { word: "Failed, old version restored", tone: "warn" },
  failed: { word: "Failed", tone: "crit" },
  stopped: { word: "Stopped before it began", tone: "neutral" },
  running: { word: "Running", tone: "accent" },
  interrupted: { word: "Interrupted", tone: "crit" },
  unknown: { word: "Outcome not known", tone: "neutral" },
};

/** How an attempt ended, and whether a version that runs was also seen to work. */
export function endingOf(one: TimelineEntry): { word: string; tone: DeskTone } {
  if (one.ending !== "succeeded" || one.proven === null) return ENDINGS[one.ending];
  return one.proven
    ? { word: "Health verified", tone: "good" }
    : { word: "Health not verified", tone: "warn" };
}

const KINDS: Record<TimelineEntry["kind"], string> = {
  update: "Update",
  rollback: "Rollback",
  install: "First install",
  backup: "Backup",
  restore: "Data put back to a backup",
  drill: "Restore drill",
  deploy: "Deployment",
};

/** One attempt in a few words: what it was, and between which versions. */
export function entryTitle(one: TimelineEntry): string {
  const kind = KINDS[one.kind];
  if (one.from && one.to) return `${kind} ${one.from} → ${one.to}`;
  if (one.to) return `${kind} of ${one.to}`;
  return kind;
}

export const DATABASE: Record<Database, { word: string; tone: DeskTone }> = {
  unchanged: { word: "Database not changed", tone: "good" },
  may_have_changed: { word: "Database may have changed", tone: "warn" },
  unknown: { word: "Database state not known", tone: "neutral" },
};

/** An attempt that left something to decide or to repair. */
export const bad = (ending: Ending) =>
  ending === "failed" || ending === "interrupted" || ending === "restored";

/** The start of a digest, enough to tell two apart; the whole one is in the title of where it stands. */
export const shortDigest = (digest: string) =>
  digest.replace(/^sha256:([0-9a-f]{12})[0-9a-f]+$/i, "$1…");
export const shortRevision = (revision: string) => revision.slice(0, 12);
export const shortId = (id: string) => id.slice(0, 12);

const FIELDS: Record<ChangedField, string> = {
  image: "image",
  ports: "ports",
  mounts: "mounts",
  variables: "variables",
};
export const fieldsOf = (fields: ChangedField[]) => fields.map((one) => FIELDS[one]).join(", ");

/** What a review says could not be checked, each with its reason. Nothing of this may be read as good. */
export function unchecked(review: Review): { what: string; why: string }[] {
  const all: { what: string; why: string }[] = [];
  if (review.active === null && !review.first) {
    all.push({
      what: "Active version",
      why: "The server did not say which version runs now.",
    });
  }
  if (review.platform === null) {
    all.push({
      what: "Platform of the server",
      why: "Docker on the server did not say it, so no image could be matched to it.",
    });
  }
  for (const image of review.images) {
    if (image.digest === null) {
      all.push({
        what: `Digest of ${image.service}`,
        why: image.reason ?? "The registry gave no digest, and no reason.",
      });
    } else if (image.platform_ok === null && review.platform !== null) {
      all.push({
        what: `Platform of ${image.service}`,
        why: `Whether this image runs on ${review.platform} could not be told.`,
      });
    }
  }
  if (review.changes === null) {
    all.push({
      what: "Changes in the declarations",
      why:
        review.changes_reason ?? "The declarations could not be compared, and no reason was given.",
    });
  } else {
    for (const one of review.changes.unresolved) {
      all.push({
        what: `${one.service}: ${fieldsOf(one.fields)}`,
        why: "Could not be compared with what runs now.",
      });
    }
  }
  for (const finding of review.findings) {
    // A finding repeats the reason that an image or the comparison gave already.
    if (finding.outcome === "unknown" && !all.some((one) => one.why === finding.detail)) {
      all.push({ what: finding.label, why: finding.detail });
    }
  }
  return all;
}

const list = (names: string[]) => names.join(", ");

/**
 * What differs between the review a person read and the one read after it, as sentences. Empty when the two
 * hold the same; then only the moment differs.
 */
export function reviewDifferences(read: Review, now: Review): string[] {
  const said: string[] = [];
  const differs = (a: unknown, b: unknown) => JSON.stringify(a) !== JSON.stringify(b);
  if (read.address !== now.address || read.folder !== now.folder) {
    said.push(
      `The target is now ${now.address} ${now.folder}, not ${read.address} ${read.folder}.`,
    );
  }
  if (read.revision !== now.revision) {
    said.push(
      `The tag ${now.tag} now names commit ${shortRevision(now.revision)}, not ${shortRevision(read.revision)}.`,
    );
  }
  if (read.active !== now.active) {
    said.push(
      `The active version on the server is now ${now.active ?? "not known"}, not ${read.active ?? "not known"}.`,
    );
  }
  if (read.platform !== now.platform) {
    said.push(`The platform of the server is now ${now.platform ?? "not known"}.`);
  }
  const before = new Map(read.images.map((one) => [one.service, one]));
  for (const image of now.images) {
    const was = before.get(image.service);
    before.delete(image.service);
    if (!was) {
      said.push(`${image.service} is a new image in this review: ${image.reference}.`);
      continue;
    }
    if (was.reference !== image.reference) {
      said.push(`${image.service} now names ${image.reference}, not ${was.reference}.`);
    }
    if (was.digest !== image.digest) {
      said.push(
        `The image of ${image.service} to be pulled is now ${
          image.digest ? shortDigest(image.digest) : "not known"
        }, not ${was.digest ? shortDigest(was.digest) : "not known"}.`,
      );
    }
    if (was.running !== image.running) {
      said.push(`What ${image.service} runs now has changed on the server.`);
    }
    if (was.platform_ok !== image.platform_ok) {
      said.push(`Whether the image of ${image.service} fits the server has changed.`);
    }
  }
  if (before.size > 0) said.push(`No longer in the review: ${list([...before.keys()])}.`);
  if (differs(read.changes, now.changes)) {
    said.push("What changes in the declarations is different: read that part again.");
  }
  if (differs(read.steps, now.steps)) said.push("The steps of the update are different.");
  if (read.backup !== now.backup) {
    said.push(
      now.backup
        ? "A backup command is configured now."
        : "No backup command is configured any more.",
    );
  }
  if (read.bound !== now.bound) {
    said.push(
      `How the images are held to this review changed: ${BOUND[now.bound].word.toLowerCase()}.`,
    );
  }
  const marks = (review: Review) => review.findings.map(({ label, outcome }) => [label, outcome]);
  if (differs(marks(read), marks(now))) said.push("The checks give a different result.");
  return said;
}

/** Whether what runs after the deployment is held to the reviewed images, in words. */
export const BOUND: Record<Bound, { word: string; tone: DeskTone; said: string }> = {
  enforced: {
    word: "Images are held to this review",
    tone: "good",
    said: "The server compares its images with the reviewed digests before the migration. A different image stops the deployment before the database can change.",
  },
  detected_after: {
    word: "A different image is found only afterwards",
    tone: "warn",
    said: "The Orcargo on the server is too old to compare images before the migration. The digests are compared once the new version runs, when the database may already have changed.",
  },
  not_bound: {
    word: "Images are not held to this review",
    tone: "crit",
    said: "A digest is not known, so nothing ties what the server pulls to what you read here. Another image under the same tag would run unnoticed.",
  },
};

const STAGES: Record<StageName, string> = {
  review: "Review",
  approval: "Approval",
  send: "Send the release",
  start: "Start on the server",
  server: "Steps on the server",
  verify: "Verify what runs",
};
const ORDER: StageName[] = ["review", "approval", "send", "start", "server", "verify"];
export const stageName = (stage: StageName) => STAGES[stage];

/**
 * The stages of a deployment from what the job recorded, each with how long it took. Null for a job of an
 * Orcargo that recorded none: its stages cannot be told, and are not guessed here.
 */
export function deploymentStages(
  job: Pick<
    DeploymentJob,
    "stages" | "running" | "problem" | "finished" | "question" | "waiting_in_terminal"
  >,
  now: number,
): { stages: Stage[]; at: StageName | null; failed: StageName | null } | null {
  const reached = job.stages;
  if (!reached || reached.length === 0) return null;
  const last = reached.length - 1;
  const failed = !job.running && job.problem !== null;
  const stages = ORDER.map((name): Stage => {
    const place = reached.findIndex((one) => one.stage === name);
    const mine = reached[place];
    if (!mine) return { name: STAGES[name], state: "waiting" };
    const until = reached[place + 1]?.time ?? (job.running ? now : job.finished);
    const took = until === null || until === undefined ? undefined : span(until - mine.time);
    if (place < last) return { name: STAGES[name], state: "done", note: took };
    if (failed) return { name: STAGES[name], state: "failed", note: took && `After ${took}` };
    if (!job.running) return { name: STAGES[name], state: "done", note: took };
    if (job.waiting_in_terminal) {
      return {
        name: STAGES[name],
        state: "current",
        word: "Waits for an answer in the terminal",
        note: took && `For ${took}`,
      };
    }
    if (job.question) {
      return {
        name: STAGES[name],
        state: "current",
        word: "Waits for your answer",
        note: took && `For ${took}`,
      };
    }
    return { name: STAGES[name], state: "current", note: took && `For ${took}` };
  });
  const at = reached[last]?.stage ?? null;
  return { stages, at, failed: failed ? at : null };
}

/** On which machine a command of recovery is typed, and where on it, as the server says it. */
export function machineOf(option: Pick<RecoveryOption, "runs_on" | "address" | "folder">): string {
  const folder = option.folder ? `, in ${option.folder}` : "";
  if (option.runs_on === "laptop") {
    return `On this computer${folder || ", in the folder of the workspace"}`;
  }
  return `On the server${option.address ? ` ${option.address}` : ""}${folder || ", in the deployment folder"}`;
}

export const OPTIONS: Record<RecoveryOption["kind"], string> = {
  retry_install: "Repair, then install again",
  retry_update: "Repair, then update again",
  rollback_code: "Go back to the old version, keep the database",
  rollback_restore: "Go back to the old version and restore the database",
  restore: "Put the data back to a backup again",
};
