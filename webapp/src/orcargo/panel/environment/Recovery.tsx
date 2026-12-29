import { IconAlertTriangle, IconDeviceLaptop, IconServer } from "@tabler/icons-react";
import type { ReactNode } from "react";
import type { DeskTone } from "@/components/desk/ToneChip";
import { Callout } from "@/components/page/Callout";
import s from "../../page.module.css";
import { moment, State, When } from "../../parts";
import { CopyCommand } from "../Commands";
import type { Recovery as RecoveryFacts, Timeline } from "./contract";
import e from "./environment.module.css";
import { ago, DATABASE, machineOf, OPTIONS } from "./model";

interface Signal {
  word: string;
  tone: DeskTone;
  said: ReactNode;
}

/**
 * Whether a backup was made. Null and false are kept apart all the way: "none recorded" is not "failed", and
 * neither is "not known".
 */
export function backupSignal(backup: RecoveryFacts["backup"], now: number): Signal {
  if (backup.configured === false) {
    return {
      word: "No backup command",
      tone: "crit",
      said: "This environment has no backup command, so Orcargo makes no backup before an update.",
    };
  }
  if (backup.last === null) {
    return backup.configured === null
      ? {
          word: "None known",
          tone: "warn",
          said: "The settings of this environment name no backup, and none is written down on the server.",
        }
      : {
          word: "No record",
          tone: "warn",
          said: "A backup command is set. No backup is written down in the history of the server.",
        };
  }
  const when = `${moment(backup.last)} (${ago(backup.last, now)})`;
  if (backup.succeeded === true) {
    return { word: "Made", tone: "good", said: `The last backup was made ${when}.` };
  }
  if (backup.succeeded === false) {
    return { word: "Failed", tone: "crit", said: `The last backup failed ${when}.` };
  }
  return {
    word: "Outcome not known",
    tone: "neutral",
    said: `A backup started ${when}. How it ended is not recorded.`,
  };
}

/** Whether a backup was ever put back in a drill. A backup that was made says nothing about this. */
export function drillSignal(drill: RecoveryFacts["drill"], now: number): Signal {
  if (drill.last === null) {
    return {
      word: "No record",
      tone: "warn",
      said: "No restore drill is written down. One may have been done before records were kept; nothing here proves that a backup can be put back.",
    };
  }
  const when = `${moment(drill.last)} (${ago(drill.last, now)})`;
  if (drill.succeeded === true) {
    return { word: "Proven", tone: "good", said: `The last drill put a backup back ${when}.` };
  }
  if (drill.succeeded === false) {
    return { word: "Failed", tone: "crit", said: `The last drill failed ${when}.` };
  }
  return {
    word: "Outcome not known",
    tone: "neutral",
    said: `A drill started ${when}. How it ended is not recorded.`,
  };
}

export function restorePointSignal(recovery: RecoveryFacts, now: number): Signal {
  if (recovery.restore_point !== null) {
    return {
      word: "Recorded",
      tone: recovery.database === "may_have_changed" ? "warn" : "neutral",
      said: `${moment(recovery.restore_point)} (${ago(recovery.restore_point, now)}): the moment before the database could change.`,
    };
  }
  if (recovery.database === "unchanged") {
    return {
      word: "Not needed",
      tone: "neutral",
      said: "The last attempt did not reach the database, so there is no moment to go back to.",
    };
  }
  return {
    word: "Not known",
    tone: "neutral",
    said: "No moment before a change of the database is recorded.",
  };
}

/** How service and data come back: three signals that are not the same thing, then the ways back. */
export function Recovery({
  timeline,
  now,
  old,
}: {
  timeline: Timeline;
  now: number;
  old: boolean;
}) {
  const recovery = timeline.recovery;
  if (!recovery) {
    return (
      <Callout tone="warn" title="Recovery could not be read" role="status">
        {timeline.reason ??
          "The server gave no facts about backups and ways back. Nothing here says that they are fine."}
      </Callout>
    );
  }
  const signals = [
    { name: "Backup made", ...backupSignal(recovery.backup, now) },
    { name: "Restore drill proven", ...drillSignal(recovery.drill, now) },
    { name: "Restore point", ...restorePointSignal(recovery, now) },
  ];
  const first = recovery.options.some((one) => one.kind === "retry_install");
  const database = DATABASE[recovery.database];
  return (
    <div className={`${s.stack} ${e.frame} ${old ? e.old : ""}`}>
      {recovery.settled === false ? (
        <Callout tone="bad" title="The last attempt is not settled" role="status">
          {first
            ? "The first install did not finish. Nothing ran before it, so there is no version to go back to: repair what stopped it, then install again."
            : "It stopped part of the way, and a person must decide how it goes on. Read what each way back does to the data before you choose."}
        </Callout>
      ) : null}
      <dl className={e.readings}>
        <div>
          <dt>Active version</dt>
          <dd>{recovery.active ?? "Not known"}</dd>
        </div>
        <div>
          <dt>Last attempt</dt>
          <dd>
            {recovery.settled === null
              ? "Not known whether it is settled"
              : recovery.settled
                ? "Settled"
                : "Not settled"}
          </dd>
        </div>
        <div>
          <dt>Database</dt>
          <dd>
            <State tone={database.tone}>{database.word}</State>
          </dd>
        </div>
      </dl>
      <ul className={e.signals} aria-label="Signals of recovery">
        {signals.map((one) => (
          <li key={one.name} className={e.signal}>
            <h3>{one.name}</h3>
            <State tone={one.tone}>{one.word}</State>
            <p>{one.said}</p>
          </li>
        ))}
      </ul>
      <h2 className={s.sectionTitle}>Ways back</h2>
      {recovery.options.length === 0 ? (
        <p className={s.quiet}>
          {recovery.settled === false
            ? "The server names no way back. Read the attempt and its output before changing anything."
            : "Nothing to recover from: the server names no way back now."}
        </p>
      ) : (
        <ul className={e.ways}>
          {recovery.options.map((one) => (
            <li key={`${one.kind}-${one.command}`} className={e.way}>
              <h3>{OPTIONS[one.kind]}</h3>
              <p>{one.note}</p>
              {one.loses_since !== null ? (
                <p className={e.loss}>
                  <IconAlertTriangle size={16} stroke={1.8} aria-hidden />
                  <span>
                    <strong>Data is lost:</strong> everything written since{" "}
                    <When at={one.loses_since} /> ({ago(one.loses_since, now)}).
                  </span>
                </p>
              ) : null}
              <div className={e.runs}>
                <p>
                  {one.runs_on === "laptop" ? (
                    <IconDeviceLaptop size={16} aria-hidden />
                  ) : (
                    <IconServer size={16} aria-hidden />
                  )}
                  <strong>Where it runs:</strong> {machineOf(one)}
                </p>
                <CopyCommand command={one.command} />
              </div>
            </li>
          ))}
        </ul>
      )}
      <p className={s.quiet}>
        The panel does not run these. Each is typed on the machine named with it: check the address
        and the folder before you press Enter.
      </p>
    </div>
  );
}
