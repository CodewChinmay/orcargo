import { useState } from "react";
import { Card } from "@/components/page/Card";
import { Refused, send } from "../api";
import s from "../page.module.css";
import { Button } from "../parts";
import { useLook } from "../useLook";
import { ActWindow } from "./ActWindow";
import { Field } from "./fields";

type Variable = { name: string; secret: boolean };

export function Variables({ number }: { number: number }) {
  const path = `stacks/${number}/variables`;
  const listed = useLook(
    () =>
      send<Variable[]>(path, "GET").catch((error: unknown) => {
        if (error instanceof Refused && error.status === 404) return null;
        throw error;
      }),
    15_000,
  );
  const [editing, setEditing] = useState<Variable | null>();
  const [removing, setRemoving] = useState<Variable>();
  const variables = listed.seen?.value;
  if (!variables) return null;
  const done = () => {
    setEditing(undefined);
    setRemoving(undefined);
    listed.again();
  };

  return (
    <Card
      title="Variables"
      description={
        <span className={s.quiet}>
          Settings that the app reads when it starts, such as a web address or a password. Changes
          take effect the next time you start or update the app. A value is never shown again:
          replace it to change it.
        </span>
      }
      flush
      actions={<Button onClick={() => setEditing(null)}>Add variable</Button>}
    >
      {variables.length ? (
        <ul className={s.rows}>
          {variables.map((variable) => (
            <li key={variable.name} className={s.row}>
              <span className={s.what}>
                <span className={s.name}>
                  <code>{variable.name}</code>
                </span>
                {variable.secret ? <span className={s.quiet}>Secret</span> : null}
              </span>
              <span className={s.actions}>
                <Button
                  aria-label={`Replace ${variable.name}`}
                  onClick={() => setEditing(variable)}
                >
                  Replace
                </Button>
                <Button
                  tone="risk"
                  aria-label={`Remove ${variable.name}`}
                  onClick={() => setRemoving(variable)}
                >
                  Remove
                </Button>
              </span>
            </li>
          ))}
        </ul>
      ) : (
        <p className={s.empty}>This app has no variables yet.</p>
      )}
      {editing !== undefined ? (
        <EditVariable
          original={editing}
          path={path}
          onClose={() => setEditing(undefined)}
          onDone={done}
        />
      ) : null}
      {removing ? (
        <ActWindow
          title="Remove variable"
          yes="Remove"
          danger
          onClose={() => setRemoving(undefined)}
          work={async () => {
            await send(path, "DELETE", { name: removing.name });
            done();
          }}
        >
          <p>
            Remove <code>{removing.name}</code> from this app?
          </p>
        </ActWindow>
      ) : null}
    </Card>
  );
}

function EditVariable({
  original,
  path,
  onClose,
  onDone,
}: {
  original: Variable | null;
  path: string;
  onClose: () => void;
  onDone: () => void;
}) {
  const [name, setName] = useState(original?.name ?? "");
  const [value, setValue] = useState("");
  const [secret, setSecret] = useState(original?.secret ?? false);
  return (
    <ActWindow
      title={original ? "Replace variable" : "Add variable"}
      yes="Save variable"
      onClose={onClose}
      work={async () => {
        await send(path, "POST", { name, value, secret });
        onDone();
      }}
    >
      <Field
        label="Name"
        value={name}
        onChange={(event) => setName(event.target.value)}
        readOnly={original !== null}
        required
        maxLength={128}
      />
      <Field
        label="Value"
        type={secret ? "password" : "text"}
        value={value}
        onChange={(event) => setValue(event.target.value)}
        autoComplete="off"
      />
      <label className={s.check}>
        <input
          type="checkbox"
          checked={secret}
          onChange={(event) => setSecret(event.target.checked)}
        />
        Secret: hide the value while it is typed
      </label>
    </ActWindow>
  );
}
