import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { sendWith } from "../../api";
import { Root } from "../../Root";
import type { Role } from "../session";
import type { DeploymentJob } from "./contract";
import {
  ADDRESS,
  askingJob,
  deploymentOf,
  failedInstallJob,
  failedInstallTimeline,
  failedJob,
  failedMigrationTimeline,
  healthyTimeline,
  review,
  runningJob,
  STATUS,
  terminalJob,
  workspace,
} from "./fixtures";

type Give = unknown | ((body: unknown) => unknown);
let server: Record<string, Give>;
let asked: { what: string; body: unknown }[];
const NOW = Math.floor(Date.now() / 1000);

const refused = (status: number, text: string) => () => new Response(text, { status });
const sent = (what: string) => asked.filter((one) => one.what === what);
const toServer = () =>
  asked.filter((one) => /^POST workspace\/(status|timeline|review|check)/.test(one.what));

beforeEach(() => {
  HTMLDialogElement.prototype.showModal ??= function show(this: HTMLDialogElement) {
    this.open = true;
  };
  asked = [];
  server = {
    "GET hello": { mode: "people", setup: false },
    "GET stacks": [],
    "GET problems": [],
    "GET activity": { entries: [], next: null, unread: [] },
    "GET workspace": workspace(null),
    "POST workspace/status": STATUS,
    "POST workspace/timeline": healthyTimeline(NOW),
    "POST workspace/versions": ["1.2.0", "1.1.0"],
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      const what = `${init.method} ${url.replace("api/v1/", "").split("?")[0]}`;
      const body = init.body ? JSON.parse(String(init.body)) : undefined;
      asked.push({ what, body });
      const give = server[what];
      if (give === undefined) return new Response("there is nothing here", { status: 404 });
      const value = typeof give === "function" ? await give(body) : give;
      return value instanceof Response ? value : new Response(JSON.stringify(value));
    }),
  );
});

afterEach(() => {
  cleanup();
  sendWith(null);
  localStorage.clear();
  history.replaceState(null, "", "/");
  vi.unstubAllGlobals();
});

async function open(at: string, role: Role = "owner") {
  localStorage.setItem("orcargo.session", "s1");
  server["GET me"] = {
    id: 1,
    name: "ann",
    role,
    authenticator: false,
    must_set_up: false,
    terminal_link_until: null,
    sessions: [],
  };
  history.replaceState(null, "", `/#/${at}`);
  render(<Root />);
  await screen.findByRole("navigation", { name: "Menu" });
  await screen.findByRole("heading", { level: 1 });
  // The heading is there before the workspace was read.
  await waitFor(() => expect(screen.queryByText("One moment…")).toBeNull());
}

const facts = () => within(screen.getByLabelText("How production stands"));
const job = (one: DeploymentJob) => {
  server["GET workspace"] = workspace(deploymentOf(one));
  server["POST workspace/job"] = one;
};

it("does not ask the server until somebody says so, and then shows how old the answer is", async () => {
  await open("environments/production");
  await screen.findByRole("heading", { name: "production" });
  expect(screen.getByText(ADDRESS)).toBeTruthy();
  expect(facts().getByText("Not checked")).toBeTruthy();
  expect(facts().getAllByText("Not known").length).toBeGreaterThan(0);
  // Every part can be opened without a look.
  for (const part of ["Services", "Recovery", "Overview"]) {
    fireEvent.click(screen.getByRole("link", { name: part }));
    await waitFor(() =>
      expect(screen.getByRole("link", { name: part }).getAttribute("aria-current")).toBe("page"),
    );
  }
  expect(toServer()).toHaveLength(0);

  fireEvent.click(screen.getByRole("button", { name: "Check the server" }));
  await waitFor(() => expect(facts().getByText("Fresh")).toBeTruthy());
  expect(sent("POST workspace/status")[0]?.body).toEqual({ environment: "production" });
  expect(sent("POST workspace/timeline")).toHaveLength(1);
  expect(facts().getByText("1.1.0")).toBeTruthy();
  expect(facts().getByText("3 of 3 services are running")).toBeTruthy();
  expect(facts().getByText(/^just now, at /)).toBeTruthy();
  expect(
    within(screen.getByRole("list", { name: "Services" })).getByText("shop-worker-1"),
  ).toBeTruthy();
  // The workspace keeps what was seen, and still asks nothing by itself.
  fireEvent.click(screen.getByRole("link", { name: "Shop workspace" }));
  const cards = await screen.findByRole("region", { name: "Workspace environments" });
  expect(within(cards).getByText(/3 of 3 services are running, seen just now/)).toBeTruthy();
  expect(within(cards).getByRole("link", { name: "Open production" }).getAttribute("href")).toBe(
    "#/environments/production",
  );
  expect(sent("POST workspace/status")).toHaveLength(1);
});

it("shows healthy services and a failed last attempt as two facts", async () => {
  job(failedJob(NOW));
  server["POST workspace/timeline"] = failedMigrationTimeline(NOW);
  await open("environments/production");
  fireEvent.click(screen.getByRole("button", { name: "Check the server" }));
  await waitFor(() => expect(facts().getByText("Good")).toBeTruthy());
  expect(facts().getByText("Failed")).toBeTruthy();
  expect(
    facts()
      .getByRole("link", { name: /Update 1\.1\.0 → 1\.2\.0/ })
      .getAttribute("href"),
  ).toBe("#/environments/production/deploy/47");
  expect(screen.getByRole("link", { name: "Decide how to recover" }).getAttribute("href")).toBe(
    "#/environments/production/recovery",
  );
  const attention = within(screen.getByRole("region", { name: "Needs attention" }));
  expect(attention.getByText(/The services that run are healthy all the same/)).toBeTruthy();
});

it("says unreachable, and nothing good, when the server gives no report", async () => {
  server["POST workspace/status"] = refused(502, "ssh: connection timed out");
  server["POST workspace/timeline"] = refused(502, "ssh: connection timed out");
  await open("environments/production");
  fireEvent.click(screen.getByRole("button", { name: "Check the server" }));
  await waitFor(() => expect(facts().getByText("Unreachable")).toBeTruthy());
  expect(facts().queryByText("Good")).toBeNull();
  expect(facts().queryByText("Fresh")).toBeNull();
  expect(screen.getByRole("alert").textContent).toContain("ssh: connection timed out.");
});

it("asks again when the review changed after it was read, and sends the id that was approved", async () => {
  let reads = 0;
  server["POST workspace/review"] = () => review(NOW, ++reads >= 2);
  server["POST workspace/deploy"] = { id: 46 };
  server["POST workspace/job"] = askingJob(NOW);
  server["POST workspace/reply"] = {};
  await open("environments/production/releases");
  await screen.findByRole("option", { name: "1.2.0" });
  fireEvent.change(screen.getByLabelText("Release"), { target: { value: "1.2.0" } });
  fireEvent.change(screen.getByLabelText("Deployment type"), { target: { value: "update" } });
  fireEvent.click(screen.getByRole("button", { name: "Read the review" }));
  const surface = within(
    await screen.findByRole("region", { name: "Review of 1.2.0 for production" }),
  );
  expect(sent("POST workspace/review")[0]?.body).toEqual({
    environment: "production",
    version: "1.2.0",
    first: false,
  });
  expect(surface.getByText(/The registry asked for a sign-in/)).toBeTruthy();
  expect(surface.getByText("MAIL_QUEUE_SIZE")).toBeTruthy();
  expect(surface.getByText("Images are not held to this review")).toBeTruthy();

  // Images that are not held to the review need a yes of their own.
  const start = () => surface.getByRole("button", { name: /^Start/ }) as HTMLButtonElement;
  expect(start().disabled).toBe(true);
  fireEvent.click(surface.getByRole("checkbox"));
  expect(start().disabled).toBe(false);
  fireEvent.click(start());
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain("The review changed since you read it");
  expect(alert.textContent).toContain("The image of app to be pulled is now");
  expect(sent("POST workspace/deploy")).toHaveLength(0);

  // The new review is another one: it is accepted and started anew.
  const again = within(screen.getByRole("region", { name: "Review of 1.2.0 for production" }));
  const next = again.getByRole("button", {
    name: "Start with the new review",
  }) as HTMLButtonElement;
  expect(next.disabled).toBe(true);
  fireEvent.click(again.getByRole("checkbox"));
  fireEvent.click(next);
  await screen.findByRole("heading", { name: "Deploy 1.2.0" });
  expect(sent("POST workspace/deploy")[0]?.body).toEqual({
    environment: "production",
    version: "1.2.0",
    first: false,
    address: ADDRESS,
    folder: "/srv/shop",
    review: review(NOW, true).id,
  });
  expect(location.hash).toBe("#/environments/production/deploy/46");
  expect(sent("POST workspace/reply")).toHaveLength(0);
  fireEvent.click(await screen.findByRole("button", { name: "Deploy 1.2.0 to production" }));
  await waitFor(() =>
    expect(sent("POST workspace/reply")[0]?.body).toEqual({
      environment: "production",
      reply: { job: 46, question: 1, yes: true },
    }),
  );
});

it("follows a deployment by its stages and keeps the output second", async () => {
  job(runningJob(NOW));
  await open("environments/production/deploy/46");
  await screen.findByRole("heading", { name: "Deploy 1.2.0" });
  const stages = within(await screen.findByRole("list", { name: "Stages of the deployment" }));
  expect(stages.getByText("Steps on the server").closest("li")?.getAttribute("aria-current")).toBe(
    "step",
  );
  expect(screen.getByText("Live")).toBeTruthy();
  expect(sent("POST workspace/job")[0]?.body).toMatchObject({ environment: "production", id: 46 });
  const output = screen.getByText("Full output").closest("details") as HTMLDetailsElement;
  expect(output.open).toBe(false);
  fireEvent.change(within(output).getByLabelText("Only lines with"), {
    target: { value: "pulled" },
  });
  expect(within(output).getByText("2 of 14 lines contain these words.")).toBeTruthy();
  expect(within(output).getByRole("button", { name: "Pause following" })).toBeTruthy();
  expect(
    within(output).getByRole("button", { name: "Wrap lines" }).getAttribute("aria-pressed"),
  ).toBe("true");
});

it("does not send the reader of the page to lines above, as the terminal does", async () => {
  const problem =
    "the server did not finish it; the reason is above. Commands named there run on the server, in /srv/shop";
  job({ ...failedJob(NOW), problem });
  await open("environments/production/deploy/47");
  expect(await screen.findByText(/Its last lines say why/)).toBeTruthy();
  expect(screen.queryByText(/the reason is above/)).toBeNull();
});

it("names who approved a deployment beside who started it", async () => {
  job({ ...failedJob(NOW), answered_by: [{ kind: "person", name: "bea" }] } as DeploymentJob);
  await open("environments/production/deploy/47");
  const approved = await screen.findByText("Approved by");
  expect(approved.nextElementSibling?.textContent).toBe("bea");
});

it("offers no answer for a deployment that waits in a terminal", async () => {
  job(terminalJob(NOW));
  await open("environments/production/deploy/49");
  await screen.findByText("It waits for an answer in a terminal");
  expect(screen.getByText("Waiting in a terminal")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Deploy|No, stop/ })).toBeNull();
});

it("opens a failed deployment at the stage that stopped, and does not say that nothing changed", async () => {
  job(failedJob(NOW));
  await open("environments/production/deploy/47");
  const stopped = within(
    await screen.findByRole("region", { name: "Stopped at: Steps on the server" }),
  );
  expect(
    stopped.getByText("The step that migrates the database ended with status 1."),
  ).toBeTruthy();
  expect(stopped.getByText(/server had received the release/)).toBeTruthy();
  expect(stopped.getByText(/column "queue" of relation "mails" does not exist/)).toBeTruthy();
  expect(stopped.getByRole("link", { name: "How to recover" }).getAttribute("href")).toBe(
    "#/environments/production/recovery",
  );
  expect(screen.queryByText(/[Nn]othing was changed/)).toBeNull();
});

it("leads a failed first install to repair and retry, on the machine where the command runs", async () => {
  job(failedInstallJob(NOW));
  server["POST workspace/timeline"] = failedInstallTimeline(NOW);
  await open("environments/production/recovery");
  fireEvent.click(screen.getByRole("button", { name: "Check the server" }));
  await screen.findByRole("heading", { name: "Repair, then install again" });
  expect(screen.queryByRole("heading", { name: /Go back/ })).toBeNull();
  expect(screen.getByText(/there is no version to go back to/)).toBeTruthy();
  expect(screen.getByText("On this computer, in ~/projects/shop")).toBeTruthy();
  expect(screen.getByText("orcargo deploy 1.0.0 --first -e production")).toBeTruthy();
  const signals = within(screen.getByRole("list", { name: "Signals of recovery" }));
  // No record is not "failed", and neither is drawn as good.
  expect(signals.getAllByText("No record")).toHaveLength(2);
  expect(signals.queryByText(/^(Made|Proven|Failed)$/)).toBeNull();
  expect(signals.getByText(/may have been done before records were kept/)).toBeTruthy();
});

it("says what each way back loses, and where it is typed", async () => {
  job(failedJob(NOW));
  server["POST workspace/timeline"] = failedMigrationTimeline(NOW);
  await open("environments/production/recovery");
  fireEvent.click(screen.getByRole("button", { name: "Check the server" }));
  const restore = within(
    (
      await screen.findByRole("heading", {
        name: "Go back to the old version and restore the database",
      })
    ).closest("li") as HTMLElement,
  );
  expect(restore.getByText(/everything written since/)).toBeTruthy();
  expect(restore.getByText(`On the server ${ADDRESS}, in /srv/shop`)).toBeTruthy();
  const signals = within(screen.getByRole("list", { name: "Signals of recovery" }));
  expect(signals.getByText("Made")).toBeTruthy();
  expect(signals.getByText("No record")).toBeTruthy();
  expect(signals.getByText("Recorded")).toBeTruthy();
});

it("tells somebody who is not the owner why there is nothing, and asks the server for nothing", async () => {
  server["GET workspace"] = workspace(null, false);
  await open("environments/production", "viewer");
  await screen.findByText("This environment is for the owner of the workspace");
  expect(screen.getByText(/signed in as a viewer/)).toBeTruthy();
  expect(screen.queryByText(ADDRESS)).toBeNull();
  expect(screen.queryByRole("button", { name: /Check/ })).toBeNull();
  expect(screen.getByText("orcargo status -e production")).toBeTruthy();
  expect(asked.filter((one) => one.what.startsWith("POST workspace"))).toHaveLength(0);
});

it("starts a release that the environment refuses only with a written reason", async () => {
  const against = "releases are held since 2027-01-15 08:00:00+00: stock count";
  const held = (more: { label: string; outcome: "fail"; detail: string }[] = []) => ({
    ...review(NOW),
    bound: "enforced" as const,
    findings: [{ label: "release rules", outcome: "fail" as const, detail: against }, ...more],
  });
  server["POST workspace/review"] = held();
  server["POST workspace/deploy"] = { id: 46 };
  server["POST workspace/job"] = askingJob(NOW);
  await open("environments/production/releases");
  await screen.findByRole("option", { name: "1.2.0" });
  fireEvent.change(screen.getByLabelText("Release"), { target: { value: "1.2.0" } });
  fireEvent.change(screen.getByLabelText("Deployment type"), { target: { value: "update" } });
  fireEvent.click(screen.getByRole("button", { name: "Read the review" }));
  const region = { name: "Review of 1.2.0 for production" };
  const surface = within(await screen.findByRole("region", region));
  const start = () => surface.getByRole("button", { name: /^Start/ }) as HTMLButtonElement;
  const reason = surface.getByLabelText("Why it goes on all the same");
  expect(start().disabled).toBe(true);
  fireEvent.change(reason, { target: { value: "   " } });
  expect(start().disabled).toBe(true);
  fireEvent.change(reason, { target: { value: " the shop is down " } });
  fireEvent.click(start());
  await screen.findByRole("heading", { name: "Deploy 1.2.0" });
  expect(sent("POST workspace/deploy")[0]?.body).toMatchObject({ override: "the shop is down" });
});

it("offers no reason for a release that cannot work", async () => {
  server["POST workspace/review"] = {
    ...review(NOW),
    bound: "enforced",
    findings: [
      { label: "release rules", outcome: "fail", detail: "releases are held" },
      { label: "health proof", outcome: "fail", detail: "nothing could show that it works" },
    ],
  };
  await open("environments/production/releases");
  await screen.findByRole("option", { name: "1.2.0" });
  fireEvent.change(screen.getByLabelText("Release"), { target: { value: "1.2.0" } });
  fireEvent.change(screen.getByLabelText("Deployment type"), { target: { value: "update" } });
  fireEvent.click(screen.getByRole("button", { name: "Read the review" }));
  const start = (await screen.findByRole("button", { name: /^Start/ })) as HTMLButtonElement;
  fireEvent.change(screen.getByLabelText("Why it goes on all the same"), {
    target: { value: "the shop is down" },
  });
  expect(start.disabled).toBe(true);
});

it("says on the overview that releases are held", async () => {
  server["POST workspace/status"] = {
    ...(server["POST workspace/status"] as object),
    findings: [
      { label: "hold", outcome: "ok", detail: "releases are held since then: stock count" },
    ],
  };
  await open("environments/production");
  fireEvent.click(screen.getByRole("button", { name: "Check the server" }));
  expect(await screen.findByText("No release goes out now")).toBeTruthy();
  expect(screen.getByText(/stock count/)).toBeTruthy();
});
