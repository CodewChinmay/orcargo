import { expect, it } from "vitest";
import { who } from "./who";

it("names the deploy key and not the user of the system it came in as", () => {
  expect(who({ kind: "schedule" })).toBe("The schedule");
  expect(who({ kind: "terminal", user: "deploy" })).toBe("deploy, in a terminal");
  expect(who({ kind: "terminal", user: "deploy", key: "ci" })).toBe("The deploy key “ci”");
});
