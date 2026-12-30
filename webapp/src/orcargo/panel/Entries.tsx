import { useState } from "react";
import { send } from "../api";
import s from "../page.module.css";
import type { Look } from "../useLook";
import { ActWindow } from "./ActWindow";
import { Field } from "./fields";

/** What an app from code says about itself; null is not said. */
export interface Entries {
  data: string | null;
  before: string | null;
  health: string | null;
}

const PLAIN = { autoComplete: "off", autoCorrect: "off", autoCapitalize: "off" } as const;

/** The three answers of a window. */
export function useEntries(now?: Entries) {
  const [data, setData] = useState(now?.data ?? "");
  const [before, setBefore] = useState(now?.before ?? "");
  const [health, setHealth] = useState(now?.health ?? "");
  const said: Entries = {
    data: data.trim() || null,
    before: before.trim() || null,
    health: health.trim() || null,
  };
  return { data, setData, before, setBefore, health, setHealth, said, had: now };
}

export function EntryFields({
  entries,
  first,
}: {
  entries: ReturnType<typeof useEntries>;
  first?: boolean;
}) {
  const keeps = Boolean(entries.had?.data);
  return (
    <>
      <Field
        {...PLAIN}
        label={keeps ? "Data folder" : "Data folder (optional)"}
        value={entries.data}
        onChange={(event) => entries.setData(event.target.value)}
        placeholder="/data"
        hint="The folder in the container that holds the data, and only data. Orcargo keeps it in a volume and makes a backup before every new version. Without it there is no backup, and what the app keeps in its container is gone with every new version."
        maxLength={200}
        required={keeps}
        data-first={first}
      />
      <Field
        {...PLAIN}
        label="Command before a start (optional)"
        value={entries.before}
        onChange={(event) => entries.setBefore(event.target.value)}
        placeholder="./migrate"
        hint="Runs in the new version before it starts, such as a migration. Write no secret in it: use a variable of the app."
        maxLength={1000}
      />
      <Field
        {...PLAIN}
        label="Health page (optional)"
        value={entries.health}
        onChange={(event) => entries.setHealth(event.target.value)}
        placeholder="3000/health"
        hint="The port and path of a page that answers while the app works."
        maxLength={210}
      />
    </>
  );
}

/** What happens to the version that runs, once a new one is built. */
export function UntilItIsBuilt({ entries }: { entries?: Entries }) {
  return (
    <p className={s.quiet}>
      The version before goes on until the build is done.{" "}
      {!entries
        ? "Then Orcargo updates to the new one."
        : entries.data
          ? "Then Orcargo makes a backup and updates to the new one. If that fails, the version before runs again with the data of this backup."
          : "Then Orcargo updates to the new one, without a backup: it does not know where the app keeps its data. If that fails, the version before runs again."}
    </p>
  );
}

/** What the app says about itself, on its page. */
export function SaidOfItself({ look, onChange }: { look: Look<Entries>; onChange: () => void }) {
  const now = look.seen?.value;
  if (!now) {
    // Files that were changed by hand are no error: the owner of them knows what they say.
    return look.problem ? <p className={s.quiet}>{look.problem}</p> : null;
  }
  const facts = [
    ["Data folder", now.data, "Not set: no backup is made"],
    ["Command before a start", now.before, "None"],
    ["Health page", now.health, "None: running is enough"],
  ] as const;
  return (
    <>
      <dl className={s.said}>
        {facts.map(([name, value, none]) => (
          <div key={name}>
            <dt>{name}</dt>
            <dd>{value ? <code>{value}</code> : none}</dd>
          </div>
        ))}
      </dl>
      <div className={s.actions}>
        <button type="button" className={s.button} onClick={onChange}>
          {now.data ? "Change these…" : "Make new versions safe…"}
        </button>
      </div>
    </>
  );
}

export function EntriesWindow({
  number,
  name,
  now,
  onClose,
  onBegun,
}: {
  number: number;
  name: string;
  now: Entries;
  onClose: () => void;
  onBegun: (id: number) => void;
}) {
  const entries = useEntries(now);
  const moves = entries.said.data !== null && entries.said.data !== now.data;
  return (
    <ActWindow
      title={`New versions of ${name}`}
      yes="Save"
      onClose={onClose}
      work={async () => {
        const { id } = await send<{ id: number }>(`stacks/${number}/entries`, "POST", entries.said);
        onClose();
        onBegun(id);
      }}
    >
      <EntryFields entries={entries} first />
      <p className={s.quiet}>
        {moves
          ? "The app stops while its data moves into the volume, and starts again. Orcargo asks before other files that the app wrote in its container go."
          : "The next version uses these. Nothing that runs stops now."}
      </p>
    </ActWindow>
  );
}
