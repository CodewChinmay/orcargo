import { useEffect, useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { api, type Order, type Restore, type RestorePoint, type Stack } from "./api";
import s from "./page.module.css";
import { ActWindow } from "./panel/ActWindow";
import { Field } from "./panel/fields";
import { byWhom } from "./panel/who";
import { Button, bytes, moment, Sentence, When } from "./parts";
import { useLook } from "./useLook";

/** How many are shown before somebody asks for the others. */
const FEW = 5;

/**
 * The backups that are there, and putting the data back to one of them. Only an owner may, as it loses what is
 * newer. A stack whose backups Orcargo does not know has no such card: the server says so, and that is no error.
 */
export function RestorePoints({
  number,
  stack,
  last,
  changed,
  mayRestore,
  running,
  held,
  onOrder,
}: {
  number: number;
  stack: Stack;
  /** The last time the data was put back, or was meant to. */
  last: Restore | null;
  /** Another value after a change of the stack ended: there may be another backup. */
  changed: unknown;
  mayRestore: boolean;
  /** A change is under way. It is not settled yet, and that is no problem to tell about. */
  running: boolean;
  /** Nothing can be started now. */
  held: boolean;
  onOrder: (order: Order) => Promise<void>;
}) {
  // The list is the answer of a command of the stack, so it is not asked for again and again.
  const look = useLook(() => api.restorePoints(number), null);
  const again = look.again;
  const known = useRef(changed);
  useEffect(() => {
    if (changed === known.current) return;
    known.current = changed;
    again();
  }, [changed, again]);
  const [chosen, setChosen] = useState<RestorePoint | null>(null);
  const [all, setAll] = useState(false);
  const list = look.seen?.value;
  if (!list && (look.status === 404 || look.status === 409)) return null;
  if (!list) {
    // When nobody answers, the page says so already.
    return look.problem && look.status !== null ? (
      <Card title="Put data back">
        <p className={s.quiet} role="alert">
          {look.problem}
        </p>
      </Card>
    ) : null;
  }
  const shown = all ? list.backups : list.backups.slice(0, FEW);
  const can = list.blocked === null && list.backups.some((one) => one.refused === null);
  return (
    <Card title="Put data back">
      <div className={s.form}>
        {last ? <LastRestore last={last} /> : null}
        {list.backups.length === 0 ? (
          <p>
            <strong>There is no backup to choose from yet.</strong>
          </p>
        ) : (
          <p className={s.quiet}>
            The data goes back to one of these backups, and version {list.version} stays. Only a
            backup of the version in use can be put back.
          </p>
        )}
        {list.blocked && !running ? (
          <Callout tone="warn" title="Nothing can be put back now" role="status">
            <Sentence>{list.blocked}</Sentence>
          </Callout>
        ) : null}
        {shown.length > 0 ? (
          <ul className={s.restoreRows} aria-label="Backups">
            {shown.map((one) => (
              <li key={one.name}>
                <div>
                  <strong>
                    <When at={one.time} />
                  </strong>
                  <span className={s.quiet}>
                    {one.version ? `Version ${one.version}` : "Version not known"}
                    {one.bytes === null ? "" : `, ${bytes(one.bytes)}`} · <code>{one.name}</code>
                  </span>
                  {one.refused && !list.blocked ? (
                    <span className={s.quiet}>
                      Cannot be put back: <Sentence>{one.refused}</Sentence>
                    </span>
                  ) : null}
                </div>
                {mayRestore && !one.refused && !list.blocked ? (
                  <Button
                    disabled={held}
                    aria-label={`Put back the backup of ${moment(one.time)}`}
                    onClick={() => setChosen(one)}
                  >
                    Put back…
                  </Button>
                ) : null}
              </li>
            ))}
          </ul>
        ) : null}
        {list.backups.length > FEW ? (
          <div className={s.actions}>
            <Button onClick={() => setAll(!all)}>
              {all ? "Show fewer" : `Show all ${list.backups.length}`}
            </Button>
          </div>
        ) : null}
        {all && list.left_out > 0 ? (
          <p className={s.quiet}>
            {list.left_out} older ones are not listed here; <code>orcargo backups</code> shows them.
          </p>
        ) : null}
        {can && !mayRestore ? (
          <p className={s.quiet}>
            Only an owner can put one back, because everything written since then is lost.
          </p>
        ) : null}
        {look.problem ? (
          <p className={s.quiet} role="alert">
            This may be out of date. {look.problem}
          </p>
        ) : null}
      </div>
      {chosen ? (
        <PutBack
          stack={stack}
          point={chosen}
          canBackUp={list.can_backup}
          onClose={() => setChosen(null)}
          onOrder={async (order) => {
            await onOrder(order);
            setChosen(null);
          }}
        />
      ) : null}
    </Card>
  );
}

function LastRestore({ last }: { last: Restore }) {
  const by = last.by ? `, by ${byWhom(last.by)}` : "";
  if (last.succeeded) {
    return (
      <p>
        <strong>
          The data was put back to <When at={last.made} />
        </strong>{" "}
        <span className={s.quiet}>
          on <When at={last.finished ?? last.started} />
          {by}.
          {last.kept ? (
            <>
              {" "}
              What was there before is in the backup of <When at={last.kept} />.
            </>
          ) : null}
        </span>
      </p>
    );
  }
  return (
    <p>
      <strong>
        Putting the data back to <When at={last.made} />{" "}
        {last.succeeded === false ? "failed" : "has no known end"}
      </strong>{" "}
      <span className={s.quiet}>
        on <When at={last.started} />
        {by}. {last.message ? <Sentence>{last.message}</Sentence> : null}
      </span>
    </p>
  );
}

function PutBack({
  stack,
  point,
  canBackUp,
  onClose,
  onOrder,
}: {
  stack: Stack;
  point: RestorePoint;
  canBackUp: boolean;
  onClose: () => void;
  onOrder: (order: Order) => Promise<void>;
}) {
  const [name, setName] = useState("");
  const [without, setWithout] = useState(false);
  const backsUp = canBackUp && !without;
  return (
    <ActWindow
      title={`Put the data of ${stack.name} back?`}
      yes={backsUp ? "Back up, then put back" : "Put back, lose what is newer"}
      danger
      onClose={onClose}
      work={() =>
        onOrder({
          do: "restore",
          backup: point.name,
          made: point.time,
          name,
          ...(without ? { without_backup: true as const } : {}),
        })
      }
    >
      <Callout tone="bad" title={`Everything written since ${moment(point.time)} is lost`}>
        The data goes back to that moment, for everybody who uses {stack.name}.
      </Callout>
      <ul className={s.points}>
        <li>
          {backsUp
            ? "Orcargo first backs up the data as it is now. If that fails, nothing is changed."
            : "No backup of the data as it is now is made first. What is newer is lost for good."}
        </li>
        <li>
          The app can stop meanwhile. Then version {point.version} starts again on the older data.
        </li>
      </ul>
      <label className={`${s.check} ${s.pledge}`}>
        <input
          type="checkbox"
          checked={without}
          onChange={(event) => setWithout(event.target.checked)}
          required={!canBackUp}
        />
        <span>
          {canBackUp
            ? "Go without the backup, because it cannot be made."
            : "I know that no backup is made first."}
        </span>
      </label>
      <Field
        label={`Type ${stack.name} to confirm`}
        value={name}
        onChange={(event) => setName(event.target.value)}
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        spellCheck={false}
        required
        data-first
      />
    </ActWindow>
  );
}
