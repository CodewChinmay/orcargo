import { describe, expect, it } from "vitest";
import {
  type Finding,
  faultOf,
  type Report,
  type Service,
  standing,
  summary,
  wrong,
} from "./report";

const service = (name: string, health: string, outcome: Service["outcome"]): Service => ({
  service: name,
  container: name,
  version: "1.0",
  state: "running",
  health,
  since: "",
  outcome,
});
const report = (services: Service[], findings: Finding[], outcome: Report["outcome"]): Report => ({
  name: "shop",
  environment: "dev",
  outcome,
  services,
  findings,
});
const good = service("app", "healthy", "ok");
const unasked = service("db", "no check", "unknown");
const noBackup: Finding = { label: "backup", outcome: "unknown", detail: "none", no_check: true };

describe("what is wrong", () => {
  it("is said of one and of many", () => {
    const bad = (label: string): Finding => ({ label, outcome: "fail", detail: "" });
    expect(wrong(report([], [bad("services"), bad("backup")], "fail"))).toBe(
      "services need fixing, backup needs fixing",
    );
  });

  it("is one line when it is not about a settings file", () => {
    expect(faultOf("the folder is not there")).toEqual({
      short: "the folder is not there",
      rest: null,
    });
  });
});

describe("a stack where nothing is wrong", () => {
  it("runs, when all that is not known is what nothing is set for", () => {
    const one = report([good, unasked], [noBackup], "unknown");
    expect(standing(one)).toBe("runs");
    expect(summary(one)).toBe(
      "2 of 2 services are running · 1 without a health check · no check for backup",
    );
    expect(wrong(one)).toBe("1 without a health check · no check for backup");
  });

  it("is not checked, when something could not be asked", () => {
    const unread: Finding = { label: "disk", outcome: "unknown", detail: "no answer" };
    const one = report([good, unasked], [noBackup, unread], "unknown");
    expect(standing(one)).toBe("unknown");
    expect(summary(one)).toBe("1 not checked.");
    // Nothing at all is not a stack that runs.
    expect(standing(report([], [], "unknown"))).toBe("unknown");
  });

  it("is good only when everything said so", () => {
    expect(standing(report([good], [], "ok"))).toBe("ok");
    expect(summary(report([good], [], "ok"))).toBe("Everything is good.");
  });
});
