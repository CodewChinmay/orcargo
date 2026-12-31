import type { Attempt } from "./api";
import { local, moment } from "./parts";

/**
 * Where one stage of a process stands. `waiting` was not reached; `unknown` cannot be told from what the page
 * has, and is never drawn as done. `caution` was passed, and left something that needs care.
 */
export type StageState = "done" | "caution" | "current" | "failed" | "waiting" | "unknown";

export interface Stage {
  name: string;
  state: StageState;
  /** The state in words, when the usual word says too little. */
  word?: string;
  /** One line about it in plain words: which step runs, a time, a limit. */
  note?: string;
  /** The exact technical thing the note is about, such as the command of a step. */
  detail?: string;
}

/** What a change that the page follows is known by. */
export interface Followed {
  title: string;
  running: boolean;
  problem: string | null;
  /** It waits for an answer of the person. */
  asks: boolean;
}

const STARTS = /: (?:from \S+ to|back from \S+ to) (\S+)\.$/;
const STEP = /^> (.+)$/;
const HEALTH = /^Waiting until (\S+) is healthy, at most (.+)\.$/;
const BACK = /^(?:The database was not changed|It goes back by itself)\. Starting (\S+) again\.$/;
const RUNS = /^(\S+) runs\.$/;

/**
 * The stages of an update or of going back, read from what the change printed: only what Orcargo itself says
 * (the check passed, a step began, it waits for health, the version runs). Another change, such as a restart,
 * has no stages. `missing` is how many lines before the first one are not here; then what cannot be told is
 * `unknown`.
 */
export function stagesOf(job: Followed, lines: string[], missing: number): Stage[] | null {
  if (job.title === "Back up") return backupStages(job, lines, missing);
  const update = job.title.startsWith("Update to ");
  if (!update && !job.title.startsWith("Go back")) return null;
  const names = [
    ...(update ? ["Check"] : []),
    "Steps",
    "Wait until healthy",
    update ? "New version runs" : "Old version runs",
  ];
  const steps = update ? 1 : 0;
  // The stage that is under way; past the last one when all are done.
  let at = 0;
  let seen = false;
  let count = 0;
  let command = "";
  let limit = "";
  let version = "";
  // An update can start the old version again by itself: always before the database could change, and later when
  // the settings of the stack ask for it.
  let back: { from: number; version: string; step: string } | null = null;
  const reach = (stage: number) => {
    seen = true;
    at = Math.max(at, stage);
  };
  for (const line of lines.join("\n").split("\n")) {
    const text = line.trimEnd();
    const step = STEP.exec(text);
    const again = BACK.exec(text);
    if (again) {
      back = { from: at, version: again[1] ?? "", step: command };
    } else if (back) {
      // What follows belongs to the old version: it is one stage of its own.
    } else if (STARTS.test(text)) {
      reach(steps);
    } else if (step) {
      reach(steps);
      count += 1;
      command = step[1] ?? "";
    } else if (HEALTH.test(text)) {
      limit = HEALTH.exec(text)?.[2] ?? "";
      reach(steps + 1);
    } else if (RUNS.test(text) && at === steps + 1) {
      version = RUNS.exec(text)?.[1] ?? "";
      reach(names.length);
    }
  }
  const failed = back ? back.from : !job.running && job.problem !== null ? at : -1;
  // With lines left out, a change that is nowhere to be found may be anywhere.
  const lost = missing > 0 && !seen && (job.running || job.problem !== null);
  const numbered = missing === 0 && count > 0;
  // What the stack's own steps do is said in plain words; the command itself is the detail.
  const whose = update ? "the update steps of this stack" : "the steps of this stack that go back";
  const stepOf = (running: boolean): Pick<Stage, "note" | "detail"> => {
    const shown = back ? back.step : command;
    if (!shown) return running && !job.asks ? { note: "Starting" } : {};
    const where = numbered ? `step ${count}` : "a step";
    return {
      note: running ? `Runs ${whose}, now ${where}` : `Stopped in ${whose}, at ${where}`,
      detail: shown,
    };
  };
  const stages = names.map((name, place): Stage => {
    if (lost) return { name, state: "unknown" };
    if (place === failed) {
      return { name, state: "failed", ...(place === steps ? stepOf(false) : {}) };
    }
    if (place < at) {
      const note =
        place === steps && numbered
          ? `${count} ${count === 1 ? "step" : "steps"} ran`
          : place === names.length - 1 && version
            ? `${version} runs`
            : undefined;
      return { name, state: "done", note };
    }
    if (failed >= 0) return { name, state: "waiting" };
    if (!job.running) return { name, state: "unknown" };
    if (place > at) return { name, state: "waiting" };
    if (job.asks) return { name, state: "current", word: "Waits for your answer" };
    if (place === steps) return { name, state: "current", ...stepOf(true) };
    return { name, state: "current", note: place === steps + 1 ? `At most ${limit}` : undefined };
  });
  if (back) {
    const runs = job.problem?.trimEnd().endsWith(`Version ${back.version} runs again.`) ?? false;
    stages.push({
      name: `${back.version} starts again`,
      state: job.running ? "current" : runs ? "done" : "failed",
      word: job.running ? undefined : runs ? "Runs again" : "Did not start",
    });
  }
  return stages;
}

/**
 * How things stand after a failed change that went back by itself: the end of its message, such as "The database
 * was not changed. Version 1.4.0 runs again." Null when no version runs again.
 */
export function wentBack(problem: string): string | null {
  const last = problem.trimEnd().split("\n\n").slice(1).pop();
  return last && /Version \S+ runs again\.$/.test(last) ? last : null;
}

const MADE = /^Backup made at (.+)\.$/;

/**
 * The two things a backup says of itself: that the command of the stack runs, and that a backup was made. What
 * the command prints is not kept, so there is nothing between the two to show.
 */
function backupStages(job: Followed, lines: string[], missing: number): Stage[] {
  const all = lines.join("\n").split("\n");
  const began = missing > 0 || all.some((line) => line.trimEnd() === "Making a backup.");
  const made = all.map((line) => MADE.exec(line.trimEnd())?.[1]).find((at) => at !== undefined);
  const command = "Backup command of the stack";
  if (made !== undefined) {
    return [
      { name: command, state: "done", word: "Ran" },
      { name: "Backup made", state: "done", word: "Made", note: local(made) },
    ];
  }
  if (job.running) {
    return [
      began
        ? { name: command, state: "current", note: "What it prints is not shown or kept" }
        : { name: command, state: "current", word: "Starting" },
      { name: "Backup made", state: "waiting" },
    ];
  }
  // It ended and names no backup. With a problem, the command failed or what it made could not be confirmed:
  // the message below says which, so neither is claimed here.
  return job.problem !== null
    ? [
        { name: command, state: "unknown", word: "Ended, see below" },
        { name: "Backup made", state: "failed", word: "Not confirmed" },
      ]
    : [
        { name: command, state: "unknown" },
        { name: "Backup made", state: "unknown" },
      ];
}

/**
 * How far a change of version came, from what the history holds: that it started, whether the database could
 * change, and how it ended. Anybody may see these; they hold no text of a program.
 */
export function attemptStages(one: Attempt): Stage[] {
  const end: Stage =
    one.ending === "succeeded"
      ? one.proven === false
        ? { name: "Ended", state: "caution", word: "Health not verified" }
        : { name: "Ended", state: "done", word: one.proven ? "Health verified" : "Worked" }
      : one.ending === "restored"
        ? { name: "Ended", state: "done", word: `${one.from} runs again` }
        : one.ending === "failed"
          ? { name: "Ended", state: "failed", word: "Failed" }
          : { name: "Ended", state: "failed", word: "Interrupted" };
  if (one.finished !== null) end.note = moment(one.finished);
  return [
    { name: "Started", state: "done", word: moment(one.started) },
    one.before === null
      ? { name: "Database", state: "waiting", word: "Not reached, so not changed" }
      : {
          name: "Database",
          state: "caution",
          word: "May have changed",
          note: `From ${moment(one.before)} on`,
        },
    end,
  ];
}

const ENDINGS = {
  succeeded: { word: "Worked", tone: "good" },
  restored: { word: "Taken back", tone: "warn" },
  failed: { word: "Failed", tone: "crit" },
  open: { word: "Not finished", tone: "crit" },
} as const;

/** How a change of the version ended. One that only runs, and was not seen to work, does not count as good. */
export function attemptEnding(one: Pick<Attempt, "ending" | "proven">) {
  if (one.ending !== "succeeded" || typeof one.proven !== "boolean") {
    return ENDINGS[one.ending ?? "open"];
  }
  return one.proven
    ? ({ word: "Verified", tone: "good" } as const)
    : ({ word: "Not verified", tone: "warn" } as const);
}

/** Said beside a version that runs without anything that shows it works. */
export const NOT_VERIFIED =
  "It runs. Nothing showed that it works: the stack has no health check for it.";
