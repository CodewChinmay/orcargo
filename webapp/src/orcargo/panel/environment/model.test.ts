import { describe, expect, it } from "vitest";
import { environmentPath, routeOf } from "../route";
import { askingJob, failedJob, review, runningJob, terminalJob } from "./fixtures";
import {
  ago,
  deploymentStages,
  freshnessOf,
  reviewDifferences,
  STALE_AFTER,
  span,
  unchecked,
} from "./model";

const NOW = 1_800_000_000;

describe("how fresh a look at a server is", () => {
  const seen = { at: NOW - 30, deployment: "a", absent: false };

  it("tells not checked, fresh, stale, nothing there and unreachable apart", () => {
    expect(freshnessOf(null, null, false, NOW, "a").state).toBe("none");
    expect(freshnessOf(seen, null, false, NOW, "a").state).toBe("fresh");
    expect(freshnessOf(seen, null, false, NOW + STALE_AFTER, "a").state).toBe("stale");
    expect(freshnessOf({ ...seen, absent: true }, null, false, NOW, "a").state).toBe("absent");
    expect(freshnessOf(seen, "no route to host", false, NOW, "a").state).toBe("unreachable");
    expect(freshnessOf(null, "no route to host", false, NOW, "a").state).toBe("unreachable");
  });

  it("calls a look from before the last deployment stale, however new it is", () => {
    const fresh = freshnessOf(seen, null, false, NOW, "b");
    expect(fresh.state).toBe("stale");
    expect(fresh.why).toContain("before the last deployment");
  });

  it("never draws anything but a fresh look as good", () => {
    const all = [
      freshnessOf(null, null, false, NOW, "a"),
      freshnessOf(seen, null, false, NOW + 900, "a"),
      freshnessOf(seen, "refused", false, NOW, "a"),
      freshnessOf({ ...seen, absent: true }, null, false, NOW, "a"),
      freshnessOf(seen, null, true, NOW, "a"),
    ];
    expect(all.map((one) => one.tone)).not.toContain("good");
  });
});

describe("a review", () => {
  it("names what differs from the one that was read", () => {
    const said = reviewDifferences(review(NOW), review(NOW, true));
    expect(said).toHaveLength(2);
    expect(said[0]).toMatch(
      /^The image of app to be pulled is now [0-9a-f]{12}…, not [0-9a-f]{12}…\.$/,
    );
    expect(reviewDifferences(review(NOW), review(NOW + 60))).toEqual([]);
  });

  it("names a moved tag, a changed target and a weaker hold on the images", () => {
    const read = review(NOW);
    const said = reviewDifferences(read, {
      ...read,
      revision: "f".repeat(40),
      folder: "/srv/other",
      bound: "detected_after",
    });
    expect(said.join(" ")).toContain("/srv/other");
    expect(said.join(" ")).toContain("ffffffffffff");
    expect(said.join(" ")).toContain("only afterwards");
  });

  it("lists everything that could not be checked, with its reason", () => {
    const all = unchecked(review(NOW));
    expect(all.map((one) => one.what)).toEqual(["Digest of db", "db: image", "lock"]);
    expect(all[0]?.why).toContain("sign-in");
    const blind = unchecked({
      ...review(NOW),
      changes: null,
      changes_reason: null,
      platform: null,
    });
    expect(blind.map((one) => one.what)).toContain("Changes in the declarations");
    expect(blind.map((one) => one.what)).toContain("Platform of the server");
  });

  it("lists one thing once when a finding gives the same reason", () => {
    const why = "there is no Compose file on the server yet";
    const first = unchecked({
      ...review(NOW),
      changes: null,
      changes_reason: why,
      findings: [{ label: "changes", outcome: "unknown", detail: why }],
    });
    expect(first.filter((one) => one.why === why)).toHaveLength(1);
  });
});

describe("the stages of a deployment", () => {
  const states = (job: Parameters<typeof deploymentStages>[0]) =>
    deploymentStages(job, NOW)?.stages.map((one) => one.state);

  it("come from what the job recorded, with the time each took", () => {
    const found = deploymentStages(runningJob(NOW), NOW);
    expect(found?.stages.map((one) => one.state)).toEqual([
      "done",
      "done",
      "done",
      "done",
      "current",
      "waiting",
    ]);
    expect(found?.stages[0]?.note).toBe("12 s");
    expect(found?.stages[4]?.note).toBe("For 1 min 14 s");
    expect(found?.at).toBe("server");
  });

  it("stop where it failed, and reach nothing after it", () => {
    const found = deploymentStages(failedJob(NOW), NOW);
    expect(found?.failed).toBe("server");
    expect(found?.stages.map((one) => one.state).slice(4)).toEqual(["failed", "waiting"]);
  });

  it("say who is waited for", () => {
    expect(deploymentStages(askingJob(NOW), NOW)?.stages[1]?.word).toBe("Waits for your answer");
    expect(deploymentStages(terminalJob(NOW), NOW)?.stages[1]?.word).toBe(
      "Waits for an answer in the terminal",
    );
  });

  it("are not guessed for a job that recorded none", () => {
    expect(states({ ...runningJob(NOW), stages: undefined })).toBeUndefined();
  });
});

describe("times and addresses", () => {
  it("says an age and a duration in words", () => {
    expect(ago(NOW - 10, NOW)).toBe("just now");
    expect(ago(NOW - 240, NOW)).toBe("4 min ago");
    expect(ago(NOW - 5 * 3600, NOW)).toBe("5 h ago");
    expect(ago(NOW - 6 * 86400, NOW)).toBe("6 days ago");
    expect(span(42)).toBe("42 s");
    expect(span(125)).toBe("2 min 05 s");
    expect(span(4000)).toBe("1 h 06 min");
  });

  it("gives every part of an environment an address of its own", () => {
    expect(routeOf("#/environments/production")).toEqual({
      screen: "environment",
      name: "production",
      part: "overview",
    });
    expect(routeOf("#/environments/production/recovery")).toMatchObject({ part: "recovery" });
    expect(routeOf("#/environments/production/deploy/45")).toEqual({
      screen: "environment",
      name: "production",
      part: "deploy",
      job: 45,
    });
    expect(routeOf("#/environments/production/deploy/x")).toMatchObject({ part: "overview" });
    expect(routeOf(`#/${environmentPath("eu west/1", "releases")}`)).toMatchObject({
      name: "eu west/1",
      part: "releases",
    });
    expect(routeOf("#/environments/%E0%A4%A")).toEqual({ screen: "stacks" });
  });
});
