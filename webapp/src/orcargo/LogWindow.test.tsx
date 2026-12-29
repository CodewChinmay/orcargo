import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, type LogLine } from "./api";
import { LogWindow } from "./LogWindow";

let lines: LogLine[];
let asked: number[];
let copied: string[];

/** A line `n` seconds after the start of today, in the time of this computer. */
const line = (n: number, text: string): LogLine => ({
  time: new Date(new Date().setHours(10, 0, 0, 0) + n * 1000).toISOString(),
  text,
});
const many = (count: number) => Array.from({ length: count }, (_, n) => line(n, `line ${n}`));

beforeEach(() => {
  // jsdom knows the element, not how it opens.
  HTMLDialogElement.prototype.showModal ??= function show(this: HTMLDialogElement) {
    this.open = true;
  };
  vi.useFakeTimers({ shouldAdvanceTime: true });
  lines = [line(1, "all good"), line(2, "Error: no")];
  asked = [];
  copied = [];
  vi.spyOn(api, "logs").mockImplementation(async (_stack, _name, wanted) => {
    asked.push(wanted);
    return lines.slice(-wanted);
  });
  vi.stubGlobal("navigator", {
    clipboard: { writeText: async (text: string) => void copied.push(text) },
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const later = () => act(() => vi.advanceTimersByTimeAsync(4_500));
const open = () => render(<LogWindow stack={0} name="app" onClose={() => {}} />);

describe("the log window", () => {
  it("stands still while paused, asks nothing, and goes on", async () => {
    open();
    await screen.findByText("all good");
    click("Pause");
    expect(screen.getByText("Paused")).toBeTruthy();
    const before = asked.length;
    lines = [...lines, line(3, "written meanwhile")];
    await later();
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(asked).toHaveLength(before);
    expect(screen.queryByText("written meanwhile")).toBeNull();
    click("Go on");
    await screen.findByText("written meanwhile");
    expect(screen.queryByText("Paused")).toBeNull();
  });

  it("does not take an answer that was on its way when it was paused", async () => {
    open();
    await screen.findByText("all good");
    let answer: (given: LogLine[]) => void = () => {};
    vi.mocked(api.logs).mockImplementationOnce(
      () =>
        new Promise<LogLine[]>((give) => {
          answer = give;
        }),
    );
    await later();
    click("Pause");
    await act(async () => answer([line(9, "too late")]));
    expect(screen.queryByText("too late")).toBeNull();
    expect(screen.getByText("all good")).toBeTruthy();
  });

  it("gives the day with the time of a line of another day, and keeps the seconds", async () => {
    lines = [{ time: "2020-03-05T10:00:07.000000000Z", text: "old" }, line(8, "new")];
    open();
    await screen.findByText("old");
    const [old, today] = [...document.querySelectorAll("time")].map((time) => time.textContent);
    expect(old).toContain("2020");
    expect(old).toMatch(/\d\d:\d\d:07/);
    expect(today).toBe("10:00:08");
  });

  it("shows the lines around a match when asked, and copies them the same way", async () => {
    lines = many(20).map((one, n) => (n === 5 || n === 15 ? { ...one, text: `Error ${n}` } : one));
    open();
    await screen.findByText("Error 5");
    expect(screen.queryByLabelText("With 3 lines around each")).toBeNull();
    fireEvent.change(screen.getByLabelText("Only lines with"), { target: { value: "error" } });
    expect(screen.queryByText("line 4")).toBeNull();
    fireEvent.click(screen.getByLabelText("With 3 lines around each"));
    expect(screen.getByText("line 2")).toBeTruthy();
    expect(screen.queryByText("line 1")).toBeNull();
    expect(screen.queryByText("line 10")).toBeNull();
    click("Copy what is shown");
    await screen.findByText("Copied 14 lines.");
    const texts = copied[0]?.split("\n").map((one) => one.replace(/^\S+ /, ""));
    expect(texts?.slice(5, 9)).toEqual(["line 7", "line 8", "--", "line 12"]);
  });

  it("wraps long lines until it is told not to", async () => {
    open();
    const text = await screen.findByText("all good");
    expect(text.parentElement?.hasAttribute("data-long")).toBe(false);
    fireEvent.click(screen.getByLabelText("Wrap long lines"));
    expect(text.parentElement?.hasAttribute("data-long")).toBe(true);
  });

  it("copies what the words leave, with the time as it was written", async () => {
    open();
    await screen.findByText("all good");
    fireEvent.change(screen.getByLabelText("Only lines with"), { target: { value: "error" } });
    click("Copy what is shown");
    await screen.findByText("Copied 1 line.");
    expect(copied).toEqual([`${lines[1]?.time} Error: no`]);
  });

  it("says so when the browser does not let it copy", async () => {
    vi.stubGlobal("navigator", {});
    open();
    await screen.findByText("all good");
    click("Copy what is shown");
    await screen.findByText(/The browser did not allow it/);
  });

  it("asks for 500 more at a time, up to 2000, and then says why it stops", async () => {
    lines = many(2400);
    open();
    await screen.findByText("line 2399");
    for (const first of [1400, 900, 400]) {
      click("500 more");
      await screen.findByText(`line ${first}`);
    }
    expect(screen.queryByRole("button", { name: "500 more" })).toBeNull();
    expect(screen.getByText(/at most the last 2000 lines/)).toBeTruthy();
    expect([...new Set(asked)]).toEqual([500, 1000, 1500, 2000]);
  });

  it("offers no more when there is no more", async () => {
    open();
    await screen.findByText("This is all it has written.");
    expect(screen.queryByRole("button", { name: "500 more" })).toBeNull();
  });

  it("asks for no more while paused", async () => {
    lines = many(700);
    open();
    await screen.findByText("line 699");
    click("Pause");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "500 more" }).disabled).toBe(true);
  });

  it("keeps the line a reader is at when older ones leave and newer ones come", async () => {
    open();
    const kept = (await screen.findByText("Error: no")).parentElement;
    lines = [...lines.slice(1), line(3, "next")];
    await later();
    await screen.findByText("next");
    expect(screen.getByText("Error: no").parentElement).toBe(kept);
  });
});
