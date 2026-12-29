import { describe, expect, it } from "vitest";
import { nearby } from "./nearby";

const shown = (text: string, around: number) =>
  nearby([...text], (one) => one === "x", around)
    .map(({ line, apart }) => (apart ? "|" : "") + line)
    .join("");

describe("the lines around those that were found", () => {
  it("keeps only what was found when no neighbours are wanted", () => {
    expect(shown("abxcdxe", 0)).toBe("xx");
  });
  it("shows a shared neighbour once, and says where something was left out", () => {
    expect(shown("abxcxdefgxh", 1)).toBe("bxcxd|gxh");
    expect(shown("xabx", 1)).toBe("xabx");
  });
  it("shows nothing when nothing was found", () => {
    expect(shown("abc", 3)).toBe("");
  });
});
