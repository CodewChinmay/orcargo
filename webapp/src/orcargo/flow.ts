import type { Attempt } from "./api";
import { moment } from "./parts";

/**
 * Where one stage of a process stands. `waiting` was not reached; `unknown` cannot be told from what the page
 * has, and is never drawn as done.
 */
export type StageState = "done" | "current" | "failed" | "waiting" | "unknown";

export interface Stage {
  name: string;
  state: StageState;
  /** The state in words, when the usual word says too little. */
  word?: string;
  /** One line about it: the step that runs, a time, a limit. */
  note?: string;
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
const BACK = /^The database was not changed\. Starting (\S+) again\.$/;
const RUNS = /^(\S+) runs\.$/;

/**
 * The stages of an update or of going back, read from what the change printed: only what Orcargo itself says
 * (the check passed, a step began, it waits for health, the version runs). Another change, such as a restart,
 * has no stages. `missing` is how many lines before the first one are not here; then what cannot be told is
 * `unknown`.
 */
export function stagesOf(job: Followed, lines: string[], missing: number): Stage[] | null {
  const update = job.title.startsWith("Update to ");
  if (!update && job.title !== "Go back") return null;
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
  // An update that failed before the database could change starts the old version again by itself.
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
  const stepNote = (running: boolean) => {
    const shown = back ? back.step : command;
    if (!shown) return running && !job.asks ? "Starting" : undefined;
    return numbered ? `Step ${count}: ${shown}` : shown;
  };
  const stages = names.map((name, place): Stage => {
    if (lost) return { name, state: "unknown" };
    if (place === failed) {
      return { name, state: "failed", note: place === steps ? stepNote(false) : undefined };
    }
    if (place < at) {
      const note =
        place === steps && numbered
          ? `${count} ${count === 1 ? "step" : "steps"}`
          : place === names.length - 1 && version
            ? `${version} runs`
            : undefined;
      return { name, state: "done", note };
    }
    if (failed >= 0) return { name, state: "waiting" };
    if (!job.running) return { name, state: "unknown" };
    if (place > at) return { name, state: "waiting" };
    if (job.asks) return { name, state: "current", word: "Waits for your answer" };
    const note =
      place === steps ? stepNote(true) : place === steps + 1 ? `At most ${limit}` : undefined;
    return { name, state: "current", note };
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
 * How far a change of version came, from what the history holds: that it started, whether the database could
 * change, and how it ended. Anybody may see these; they hold no text of a program.
 */
export function attemptStages(one: Attempt): Stage[] {
  const end: Stage =
    one.ending === "succeeded"
      ? { name: "Ended", state: "done", word: "Worked" }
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
          state: "done",
          word: "May have changed",
          note: `From ${moment(one.before)} on`,
        },
    end,
  ];
}
