import type { Report } from "../../report";
import type {
  Deployment,
  DeploymentJob,
  Recovery,
  Review,
  Timeline,
  TimelineEntry,
  Workspace,
} from "./contract";

/**
 * Made-up answers of the API in the shapes of the contract, for the tests and for the screenshots. Nothing
 * here names a real project, server or person.
 */

const HEX = "0123456789abcdef";
/** A made-up digest or id: the same seed gives the same one. */
export const hex = (seed: number, length = 64) => {
  let state = seed * 2654435761 + 12345;
  return Array.from({ length }, () => {
    state = (state * 1103515245 + 12345) % 2147483648;
    return HEX[Math.floor(state / 65536) % 16];
  }).join("");
};
const digest = (seed: number) => `sha256:${hex(seed)}`;

const ann = { kind: "person" as const, id: 1, name: "ann" };
const terminal = { kind: "terminal" as const, user: "deploy" };

export const ADDRESS = "shop-production";
export const FOLDER = "/srv/shop";

export function workspace(deployment: Deployment | null, owner = true): Workspace {
  return {
    name: "Shop workspace",
    environments: [
      { name: "dev", stack: 3, server: null, deployment: null },
      {
        name: "production",
        stack: null,
        server: {
          address: owner ? ADDRESS : null,
          folder: owner ? FOLDER : null,
          can_install: owner,
          can_update: owner,
        },
        deployment: owner ? deployment : null,
      },
    ],
  };
}

export const STATUS: Report = {
  name: "shop",
  environment: "production",
  outcome: "ok",
  services: [
    {
      service: "app",
      container: "shop-app-1",
      version: "1.1.0",
      state: "running",
      health: "healthy",
      since: "Up 6 days",
      ports: [8080],
      outcome: "ok",
    },
    {
      service: "worker",
      container: "shop-worker-1",
      version: "1.1.0",
      state: "running",
      health: "",
      since: "Up 6 days",
      outcome: "ok",
    },
    {
      service: "db",
      container: "shop-db-1",
      version: "",
      state: "running",
      health: "healthy",
      since: "Up 3 weeks",
      outcome: "ok",
    },
  ],
  findings: [
    { label: "backup", outcome: "ok", detail: "The last backup is 5 hours old" },
    { label: "disk", outcome: "ok", detail: "61% of the disk is free" },
  ],
};

const entry = (one: Partial<TimelineEntry> & Pick<TimelineEntry, "kind" | "started">) =>
  ({
    from: null,
    to: null,
    finished: one.started + 95,
    ending: "succeeded",
    message: null,
    by: ann,
    origin: "panel",
    job: null,
    database: "unchanged",
    ...one,
  }) satisfies TimelineEntry;

const settled = (now: number): Recovery => ({
  active: "1.1.0",
  settled: true,
  database: "unchanged",
  restore_point: null,
  backup: { configured: true, last: now - 5 * 3600, succeeded: true },
  drill: { last: now - 9 * 86400, succeeded: true },
  options: [],
});

/** A server on which the last update went well. */
export function healthyTimeline(now: number): Timeline {
  return {
    observed: now,
    server: "read",
    reason: null,
    entries: [
      entry({
        kind: "backup",
        started: now - 5 * 3600,
        finished: now - 5 * 3600 + 140,
        by: null,
        origin: "server",
      }),
      entry({ kind: "update", from: "1.0.3", to: "1.1.0", started: now - 6 * 86400, job: 44 }),
      entry({
        kind: "drill",
        started: now - 9 * 86400,
        finished: now - 9 * 86400 + 410,
        by: terminal,
        origin: "terminal",
      }),
      entry({
        kind: "update",
        from: "1.0.2",
        to: "1.0.3",
        started: now - 20 * 86400,
        by: terminal,
        origin: "terminal",
      }),
    ],
    recovery: settled(now),
  };
}

/** An update that failed in its migration, after the database could change. */
export function failedMigrationTimeline(now: number): Timeline {
  const before = now - 26 * 60;
  return {
    observed: now,
    server: "read",
    reason: null,
    entries: [
      entry({
        kind: "update",
        from: "1.1.0",
        to: "1.2.0",
        started: now - 28 * 60,
        finished: now - 25 * 60,
        ending: "failed",
        message: "The step that migrates the database ended with status 1.",
        job: 47,
        database: "may_have_changed",
      }),
      ...healthyTimeline(now).entries,
    ],
    recovery: {
      active: "1.1.0",
      settled: false,
      database: "may_have_changed",
      restore_point: before,
      backup: { configured: true, last: before - 60, succeeded: true },
      drill: { last: null, succeeded: null },
      options: [
        {
          kind: "retry_update",
          command: "orcargo deploy 1.2.0 -e production",
          runs_on: "laptop",
          address: null,
          folder: "~/projects/shop",
          loses_since: null,
          note: "Repairs nothing by itself: fix the migration in a new release or on the server, then run the update again. The database stays as the failed migration left it.",
        },
        {
          kind: "rollback_code",
          command: "orcargo rollback --database keep --env production",
          runs_on: "server",
          address: ADDRESS,
          folder: FOLDER,
          loses_since: null,
          note: "Starts 1.1.0 again on the database as it is now. Safe only when 1.1.0 can read what the migration changed.",
        },
        {
          kind: "rollback_restore",
          command: "orcargo rollback --database restore --env production",
          runs_on: "server",
          address: ADDRESS,
          folder: FOLDER,
          loses_since: before,
          note: "Starts 1.1.0 again and puts the database back from the backup made before the migration.",
        },
      ],
    },
  };
}

/** A first install that stopped: nothing ran before it. */
export function failedInstallTimeline(now: number): Timeline {
  return {
    observed: now,
    server: "read",
    reason: null,
    entries: [
      entry({
        kind: "install",
        to: "1.0.0",
        started: now - 12 * 60,
        finished: now - 10 * 60,
        ending: "failed",
        message: "The service app did not become healthy within 2 minutes.",
        job: 48,
        database: "unknown",
      }),
    ],
    recovery: {
      active: null,
      settled: false,
      database: "unknown",
      restore_point: null,
      backup: { configured: true, last: null, succeeded: null },
      drill: { last: null, succeeded: null },
      options: [
        {
          kind: "retry_install",
          command: "orcargo deploy 1.0.0 --first -e production",
          runs_on: "laptop",
          address: null,
          folder: "~/projects/shop",
          loses_since: null,
          note: "Read why app did not become healthy, repair it, then install again. The files of the release are already in the folder on the server.",
        },
      ],
    },
  };
}

/** The review of 1.2.0. With `moved`, the registry meanwhile gives another image for the same tag. */
export function review(now: number, moved = false): Review {
  const app = moved ? digest(9) : digest(5);
  return {
    id: hex(moved ? 21 : 20),
    observed: now,
    environment: "production",
    address: ADDRESS,
    folder: FOLDER,
    version: "1.2.0",
    tag: "v1.2.0",
    revision: hex(4, 40),
    first: false,
    active: "1.1.0",
    platform: "linux/arm64",
    images: [
      {
        service: "app",
        reference: "ghcr.io/example/shop:1.2.0",
        digest: app,
        running: digest(2),
        platform_ok: true,
        reason: null,
      },
      {
        service: "worker",
        reference: "ghcr.io/example/shop:1.2.0",
        digest: app,
        running: digest(2),
        platform_ok: true,
        reason: null,
      },
      {
        service: "db",
        reference: "postgres:16",
        digest: null,
        running: digest(3),
        platform_ok: null,
        reason: "The registry asked for a sign-in that the server does not have.",
      },
    ],
    changes: {
      added: ["mailer"],
      removed: [],
      changed: [{ service: "app", fields: ["image", "variables"] }],
      unresolved: [{ service: "db", fields: ["image"] }],
      variables_added: ["MAIL_FROM", "MAIL_QUEUE_SIZE"],
      variables_removed: [],
    },
    changes_reason: null,
    steps: { before_migrate: 2, migrate: 1, after_migrate: 1 },
    backup: true,
    bound: "not_bound",
    bound_reason: "The digest of db is not known.",
    findings: [
      { label: "compose", outcome: "ok", detail: "The Compose file of the tag is valid" },
      { label: "settings", outcome: "ok", detail: "Every required setting has a value" },
      { label: "disk", outcome: "warn", detail: "12% of the disk is free" },
      {
        label: "lock",
        outcome: "unknown",
        detail: "Whether a change runs on the server could not be seen",
      },
    ],
  };
}

const job = (
  one: Partial<DeploymentJob> & Pick<DeploymentJob, "id" | "started">,
): DeploymentJob => ({
  title: "Deploy 1.2.0",
  finished: null,
  running: true,
  problem: null,
  by: ann,
  question: null,
  lines: [],
  next: 0,
  origin: "panel",
  ...one,
});

const release = (now: number) => ({
  version: "1.2.0",
  revision: hex(4, 40),
  review: review(now).id,
  address: ADDRESS,
  folder: FOLDER,
  deployment: hex(6, 32),
});

const OUTPUT = [
  "Deploy 1.2.0 to production: review " + hex(20, 12),
  "The review is the one that was approved.",
  "Sending the release to shop-production:/srv/shop",
  "Sent 14 files.",
  "Update of shop (production): from 1.1.0 to 1.2.0.",
  "> docker compose pull",
  " app Pulled",
  " worker Pulled",
  "> docker compose run --rm app bin/prepare",
  "prepared 3 queues",
  "Making a backup.",
  "Backup made at 2030-01-01 02:00:11.",
  "> docker compose run --rm app bin/migrate",
  "migrating 20300101020000_add_mail_queue",
];

/** A deployment that runs its steps on the server. */
export function runningJob(now: number): DeploymentJob {
  return job({
    id: 46,
    started: now - 130,
    stages: [
      { stage: "review", time: now - 130 },
      { stage: "approval", time: now - 118 },
      { stage: "send", time: now - 96 },
      { stage: "start", time: now - 81 },
      { stage: "server", time: now - 74 },
    ],
    release: release(now),
    lines: OUTPUT,
    next: OUTPUT.length,
  });
}

/** The same deployment while it waits for the person to approve the review. */
export function askingJob(now: number): DeploymentJob {
  return job({
    id: 46,
    started: now - 14,
    stages: [
      { stage: "review", time: now - 14 },
      { stage: "approval", time: now - 3 },
    ],
    release: release(now),
    question: {
      number: 1,
      text: "Deploy 1.2.0 to production? The services that change stop for a moment.",
    },
    lines: OUTPUT.slice(0, 2),
    next: 2,
  });
}

/** A deployment that somebody started in a terminal and that waits there. */
export function terminalJob(now: number): DeploymentJob {
  return job({
    ...askingJob(now),
    id: 49,
    by: terminal,
    origin: "terminal",
    question: null,
    waiting_in_terminal: true,
  });
}

/** The update whose migration failed. */
export function failedJob(now: number): DeploymentJob {
  const lines = [
    ...OUTPUT,
    'PG::UndefinedColumn: ERROR:  column "queue" of relation "mails" does not exist',
    "migration 20300101020000_add_mail_queue failed",
    "The step ended with status 1.",
    "The database may have changed. Version 1.1.0 was not started again.",
  ];
  return job({
    id: 47,
    started: now - 28 * 60,
    finished: now - 25 * 60,
    running: false,
    problem:
      "The step that migrates the database ended with status 1.\n\ndocker compose run --rm app bin/migrate: exit status 1",
    stages: [
      { stage: "review", time: now - 28 * 60 },
      { stage: "approval", time: now - 28 * 60 + 12 },
      { stage: "send", time: now - 28 * 60 + 40 },
      { stage: "start", time: now - 28 * 60 + 55 },
      { stage: "server", time: now - 28 * 60 + 61 },
    ],
    release: release(now),
    lines,
    next: lines.length,
  });
}

/** The first install whose service did not become healthy. */
export function failedInstallJob(now: number): DeploymentJob {
  const lines = [
    "Deploy 1.0.0 to production, as a first install: review " + hex(22, 12),
    "Sending the release to shop-production:/srv/shop",
    "Sent 14 files.",
    "Install of shop (production): 1.0.0.",
    "> docker compose up -d",
    " Container shop-db-1 Started",
    " Container shop-app-1 Started",
    "Waiting until app is healthy, at most 2 minutes.",
    "app is unhealthy: connection refused on port 8080",
  ];
  return job({
    id: 48,
    title: "Deploy 1.0.0",
    started: now - 12 * 60,
    finished: now - 10 * 60,
    running: false,
    problem: "The service app did not become healthy within 2 minutes.",
    stages: [
      { stage: "review", time: now - 12 * 60 },
      { stage: "approval", time: now - 12 * 60 + 9 },
      { stage: "send", time: now - 12 * 60 + 30 },
      { stage: "start", time: now - 12 * 60 + 41 },
      { stage: "server", time: now - 12 * 60 + 47 },
    ],
    release: { ...release(now), version: "1.0.0", review: hex(22) },
    lines,
    next: lines.length,
  });
}

/** What `GET workspace` says of a job. */
export const deploymentOf = (one: DeploymentJob): Deployment => ({
  id: one.id,
  title: one.title,
  running: one.running,
  failed: one.problem !== null,
  finished: one.finished,
  origin: one.origin,
  stages: one.stages,
  release: one.release,
  artifact: one.artifact,
  waiting_in_terminal: one.waiting_in_terminal,
});
