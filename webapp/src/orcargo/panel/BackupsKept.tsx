import { useEffect, useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { send } from "../api";
import s from "../page.module.css";
import { Button, bytes } from "../parts";
import { EVERY } from "../StackView";
import { useLook } from "../useLook";
import { ActWindow } from "./ActWindow";
import { BackupTimes } from "./BackupTimes";
import type { Role } from "./session";

/** The archives in the backup folder of a catalogue app. A number that is null could not be read. */
export interface Kept {
  archives: number | null;
  bytes: number | null;
  /** Files that a backup left when it did not finish. Orcargo never removes them. */
  unfinished: number | null;
  unfinished_bytes: number | null;
  /** How many of the newest stay after each backup; null keeps all. */
  keep: number | null;
  /** The choice itself cannot be read: nothing is removed until an owner chooses again. */
  keep_unknown?: boolean;
  least: number;
  most: number;
  /** When backups are made by themselves, in UTC; empty for never, null when the choice cannot be read. */
  times: string[] | null;
  /** The moment of the next one. */
  next: number | null;
}

const many = (count: number, one: string, more: string) => `${count} ${count === 1 ? one : more}`;

/**
 * How many backup archives a catalogue app has, how large they are, and how many stay. Only an owner changes
 * that. An app whose backups Orcargo does not know has no such card: the server says so, and that is no error.
 */
export function BackupsKept({
  number,
  name,
  role,
  changes,
}: {
  number: number;
  name: string;
  role: Role;
  /** Rises when a change of the stack ended: a backup may have added an archive and removed older ones. */
  changes: number;
}) {
  const look = useLook(() => send<Kept>(`stacks/${number}/backups`, "GET"), EVERY);
  const again = look.again;
  const [open, setOpen] = useState(false);
  const [saved, setSaved] = useState(false);
  const known = useRef(changes);
  useEffect(() => {
    if (changes === known.current) return;
    known.current = changes;
    setSaved(false);
    again();
  }, [changes, again]);
  const kept = look.seen?.value;
  // Not an app from the catalogue, or its backup command is somebody's own: nothing is known, and nothing is said.
  if (!kept && (look.status === 404 || look.status === 409)) return null;
  if (!kept) {
    return look.problem ? (
      <Card title="Backups kept">
        <p className={s.quiet} role="alert">
          {look.problem}
        </p>
      </Card>
    ) : null;
  }
  const owner = role === "owner";
  return (
    <>
      <BackupTimes number={number} name={name} role={role} kept={kept} onSaved={look.again} />
      <Card title="Backups kept">
        <div className={s.form}>
          <p>
            <strong>
              {kept.archives === null
                ? "How many backups there are could not be read."
                : kept.archives === 0
                  ? "There is no backup in the folder of this app yet."
                  : `${many(kept.archives, "backup", "backups")}, ${
                      kept.bytes === null
                        ? "of a size that could not be read"
                        : `${bytes(kept.bytes)} together`
                    }.`}
            </strong>{" "}
            <span className={s.quiet}>
              Every backup and every update writes one full copy of the app's data into its{" "}
              <code>backups</code> folder, on this machine.
            </span>
          </p>
          {kept.unfinished === null ? (
            <p className={s.quiet}>Whether a backup left unfinished files could not be read.</p>
          ) : kept.unfinished > 0 ? (
            <p className={s.quiet}>
              Besides those, {many(kept.unfinished, "file", "files")} of{" "}
              {kept.unfinished_bytes === null
                ? "a size that could not be read"
                : bytes(kept.unfinished_bytes)}{" "}
              from a backup that did not finish. Orcargo never removes those: look at them in the
              folder yourself.
            </p>
          ) : null}
          {kept.keep_unknown ? (
            <Callout tone="warn" title="What is kept cannot be read" role="status">
              The choice that was written down cannot be read, so nothing is removed.{" "}
              {owner ? "Choose again to set it." : "An owner can choose again."}
            </Callout>
          ) : (
            <p className={s.keptNow}>
              <strong>
                {kept.keep === null ? "All are kept." : `The newest ${kept.keep} stay.`}
              </strong>
              <span>
                {kept.keep === null
                  ? "No number was chosen, so nothing removes a backup and the folder grows."
                  : `After each backup that succeeds, older ones are removed for good. The backup needed to go back to the previous version always stays, so there can be ${kept.keep + 1}.`}
              </span>
            </p>
          )}
          {saved ? (
            <p className={s.quiet} role="status">
              Saved. Nothing was removed by this: that happens after the next backup that succeeds.
            </p>
          ) : null}
          {look.problem ? (
            <p className={s.quiet} role="alert">
              This may be out of date. {look.problem}
            </p>
          ) : null}
          {owner ? (
            <div className={s.actions}>
              <Button onClick={() => setOpen(true)}>
                {kept.keep_unknown ? "Choose again…" : "Change…"}
              </Button>
            </div>
          ) : (
            <p className={s.quiet}>Only an owner can change what is kept.</p>
          )}
        </div>
        {open ? (
          <Choose
            number={number}
            name={name}
            kept={kept}
            onClose={() => setOpen(false)}
            onSaved={() => {
              setOpen(false);
              setSaved(true);
              look.again();
            }}
          />
        ) : null}
      </Card>
    </>
  );
}

function Choose({
  number,
  name,
  kept,
  onClose,
  onSaved,
}: {
  number: number;
  name: string;
  kept: Kept;
  onClose: () => void;
  onSaved: () => void;
}) {
  const [all, setAll] = useState(kept.keep === null);
  const [count, setCount] = useState(String(kept.keep ?? Math.max(kept.least, 3)));
  const chosen = Number(count);
  const fits = Number.isInteger(chosen) && chosen >= kept.least && chosen <= kept.most;
  // How many would go after the next backup, when that can be told: the new one counts too.
  const goes =
    !all && fits && kept.archives !== null ? Math.max(0, kept.archives + 1 - chosen) : null;
  return (
    <ActWindow
      title={`Backups kept of ${name}`}
      yes={all ? "Keep all" : fits ? `Keep the newest ${chosen}` : "Keep the newest"}
      danger={!all}
      onClose={onClose}
      work={async () => {
        await send(`stacks/${number}/backups`, "POST", { keep: all ? null : chosen });
        onSaved();
      }}
    >
      <fieldset className={s.choices}>
        <legend>What stays after each backup</legend>
        <label className={s.pick}>
          <input type="radio" name="keep" checked={all} onChange={() => setAll(true)} data-first />
          <span>
            <strong>All backups</strong>
            <span className={s.quiet}>
              Nothing is ever removed. The folder grows with every backup and update.
            </span>
          </span>
        </label>
        <label className={s.pick}>
          <input type="radio" name="keep" checked={!all} onChange={() => setAll(false)} />
          <span>
            <strong>Only the newest</strong>
            <span className={s.quiet}>Older ones are removed, and cannot be brought back.</span>
          </span>
        </label>
      </fieldset>
      {all ? null : (
        <>
          <label className={s.field}>
            <span>How many of the newest stay</span>
            <input
              type="number"
              inputMode="numeric"
              min={kept.least}
              max={kept.most}
              step={1}
              value={count}
              onChange={(event) => setCount(event.target.value)}
              aria-describedby="keep-says"
              required
            />
          </label>
          <span id="keep-says" className={s.quiet}>
            From {kept.least} to {kept.most}. The fewest is {kept.least}: a backup is only known to
            be good once it was put back, so the one made a moment ago is never the only one.
          </span>
          <Callout tone="warn" title="Older backups will be gone for good">
            <ul className={s.points}>
              <li>
                <strong>Nothing is removed now.</strong> Older backups go after the next backup or
                update that succeeds. One that fails removes nothing.
              </li>
              <li>
                <strong>What goes cannot be brought back.</strong> Copy a backup elsewhere first if
                you may need it.
              </li>
              <li>
                <strong>The backup needed to go back to the previous version always stays</strong>,
                so there can be one more than the number.
              </li>
              {goes === null ? null : (
                <li>
                  With {many(kept.archives ?? 0, "backup", "backups")} now,{" "}
                  {goes === 0
                    ? "the next backup removes none."
                    : `the next backup that succeeds removes about ${goes}.`}
                </li>
              )}
            </ul>
          </Callout>
        </>
      )}
    </ActWindow>
  );
}
