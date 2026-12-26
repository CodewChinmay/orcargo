import { useId, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { send } from "../api";
import s from "../page.module.css";
import { Button, Copy, moment, PageHead, State, toScreen, Window } from "../parts";
import { useLook } from "../useLook";
import { ActWindow } from "./ActWindow";
import { Field } from "./fields";
import { manages, ROLES, type Role } from "./session";
import type { Me, Person } from "./types";

/** The same, said to the person who has the role. */
export const YOU_MAY: Record<Role, string> = {
  viewer: "You can see the stacks and what happened, but you cannot change anything or read logs.",
  operator: "You can see everything, read logs, and start, stop, update and go back.",
  admin:
    "You can do what an operator can, remove stacks from the list, and manage viewers and operators.",
  owner:
    "You can do everything here, including managing admins and owners and requiring an authenticator app.",
};

export const MAY: Record<Role, string> = {
  viewer: "Sees the stacks and what happened. Cannot change anything or read logs.",
  operator: "Also reads logs, and can start, stop, update and go back.",
  admin: "Also removes stacks from the list, and manages viewers and operators.",
  owner: "Also manages admins and owners, and can require an authenticator app.",
};

export function RoleField({
  value,
  onChange,
  roles,
}: {
  value: Role;
  onChange: (role: Role) => void;
  roles: readonly Role[];
}) {
  const about = useId();
  return (
    <div className={s.field}>
      <label className={s.field}>
        <span>Role</span>
        <select
          value={value}
          aria-describedby={about}
          onChange={(event) => onChange(event.target.value as Role)}
        >
          {roles.map((role) => (
            <option key={role} value={role}>
              {role}
            </option>
          ))}
        </select>
      </label>
      <span id={about} className={s.quiet}>
        {MAY[value]}
      </span>
    </div>
  );
}

type Choice = "role" | "link" | "shut-out" | "remove";
type Act = { what: "invite" } | { what: Choice | "manage"; person: Person };

/** What can be done with a person, with the words of the button and its whole name. */
function choices(person: Person): [Choice, string, string][] {
  const all: [Choice, string, string][] = [
    ["role", "Role…", `Change the role of ${person.name}`],
    person.invited
      ? ["link", "New link…", `New link for ${person.name}`]
      : ["link", "Reset link…", `Reset link for ${person.name}`],
    ["shut-out", "Block…", `Block ${person.name}`],
    ["remove", "Remove…", `Remove ${person.name}`],
  ];
  return all.filter(([what]) => what !== "shut-out" || !person.shut_out);
}

/** A link to hand over. It is shown once and kept nowhere. */
interface Made {
  name: string;
  code: string;
  lasts: string;
}

const INVITATION = "3 days";
const RESET = "30 minutes";

export function People({ me }: { me: Me }) {
  const people = useLook(() => send<Person[]>("people", "GET"), 30_000);
  const [act, setAct] = useState<Act | null>(null);
  const [made, setMade] = useState<Made | null>(null);
  const done = () => {
    setAct(null);
    people.again();
  };
  const roles = ROLES.filter((role) => manages(me.role, role));

  return (
    <>
      <PageHead
        title="People"
        lead="Who may sign in here, and what each may do."
        actions={
          <Button tone="main" onClick={() => setAct({ what: "invite" })}>
            Invite somebody…
          </Button>
        }
      />
      {people.problem ? (
        <Callout tone="bad" title="This may be out of date" role="alert">
          {people.problem}
        </Callout>
      ) : null}
      {people.seen ? (
        <Card flush aria-label="People">
          <ul className={s.rows}>
            {people.seen.value.map((one) => {
              const mine = one.id !== me.id && manages(me.role, one.role);
              return (
                <li key={one.id} className={s.row} aria-label={one.name}>
                  <span className={s.mark}>
                    <State tone={one.shut_out ? "crit" : one.invited ? "warn" : "good"}>
                      {one.shut_out ? "Blocked" : one.invited ? "Invited" : "Active"}
                    </State>
                  </span>
                  <span className={s.what}>
                    <span className={s.name}>
                      {one.name}
                      {one.id === me.id ? " (you)" : ""}
                    </span>
                    <span className={s.quiet}>
                      {one.role} ·{" "}
                      {one.seen === null ? "never signed in" : `last seen ${moment(one.seen)}`} ·{" "}
                      {one.authenticator ? "has an authenticator app" : "no authenticator app"}
                    </span>
                  </span>
                  {mine ? (
                    <>
                      <span className={`${s.actions} ${s.wide}`}>
                        {choices(one).map(([what, words, name]) => (
                          <Button
                            key={what}
                            aria-label={name}
                            onClick={() => setAct({ what, person: one })}
                          >
                            {words}
                          </Button>
                        ))}
                      </span>
                      <span className={`${s.actions} ${s.narrow}`}>
                        <Button
                          aria-label={`Manage ${one.name}`}
                          onClick={() => setAct({ what: "manage", person: one })}
                        >
                          Manage…
                        </Button>
                      </span>
                    </>
                  ) : null}
                </li>
              );
            })}
          </ul>
        </Card>
      ) : people.problem ? null : (
        <p className={s.quiet} role="status">
          One moment…
        </p>
      )}

      {act?.what === "invite" ? (
        <Invite
          roles={roles}
          onClose={() => setAct(null)}
          onMade={(one) => {
            setMade(one);
            done();
          }}
        />
      ) : act?.what === "manage" ? (
        <Window title={`Manage ${act.person.name}`} onClose={() => setAct(null)}>
          {choices(act.person).map(([what, words, name]) => (
            <Button
              key={what}
              aria-label={name}
              onClick={() => setAct({ what, person: act.person })}
            >
              {words}
            </Button>
          ))}
        </Window>
      ) : act?.what === "role" ? (
        <ChangeRole person={act.person} roles={roles} onClose={() => setAct(null)} onDone={done} />
      ) : act?.what === "link" ? (
        <ActWindow
          title={`A new link for ${act.person.name}?`}
          yes="Make the link"
          onClose={() => setAct(null)}
          work={async () => {
            const { code } = await send<{ code: string }>(`people/${act.person.id}/link`, "POST");
            const lasts = act.person.invited ? INVITATION : RESET;
            setMade({ name: act.person.name, code, lasts });
            done();
          }}
        >
          <p>
            {act.person.invited
              ? "A new invitation. Older links of this person stop working."
              : "With it they choose a new password. Nothing changes until they use it; then their old password, authenticator app, sessions and keys end."}{" "}
            It works once, for {act.person.invited ? INVITATION : RESET}.
          </p>
        </ActWindow>
      ) : act?.what === "shut-out" ? (
        <ActWindow
          title={`Block ${act.person.name}?`}
          yes="Block"
          danger
          onClose={() => setAct(null)}
          work={async () => {
            await send(`people/${act.person.id}/shut-out`, "POST");
            done();
          }}
        >
          <p>
            <strong>{act.person.name} cannot sign in any more, from this moment.</strong> Use it
            when an account may be in wrong hands. Their password, authenticator app, sessions, keys
            and the links they made end at once. They stay in the list; a reset link from you lets
            them back in.
          </p>
        </ActWindow>
      ) : act?.what === "remove" ? (
        <ActWindow
          title={`Remove ${act.person.name}?`}
          yes="Remove"
          danger
          onClose={() => setAct(null)}
          work={async () => {
            await send(`people/${act.person.id}`, "DELETE");
            done();
            toScreen();
          }}
        >
          <p>
            The account is gone, with its sessions, keys and links. What it did stays in the
            activity.
          </p>
        </ActWindow>
      ) : null}

      {made ? (
        <Window title={`The link for ${made.name}`} onClose={() => setMade(null)}>
          <p>
            Give it to {made.name} yourself. It works once, for {made.lasts}, and is shown only now.
          </p>
          <Copy label="Link" value={`${location.origin}/#link=${made.code}`} />
        </Window>
      ) : null}
    </>
  );
}

function Invite({
  roles,
  onClose,
  onMade,
}: {
  roles: readonly Role[];
  onClose: () => void;
  onMade: (made: Made) => void;
}) {
  const [name, setName] = useState("");
  const [role, setRole] = useState<Role>("viewer");
  return (
    <ActWindow
      title="Invite somebody"
      yes="Invite"
      onClose={onClose}
      work={async () => {
        const { code } = await send<{ code: string }>("people", "POST", { name, role });
        onMade({ name: name.toLowerCase(), code, lasts: INVITATION });
      }}
    >
      <p>
        You get a link to give them, with which they choose a password. It works once, for{" "}
        {INVITATION}.
      </p>
      <Field
        label="Name"
        value={name}
        onChange={(event) => setName(event.target.value)}
        autoComplete="off"
        autoCapitalize="none"
        maxLength={64}
        pattern="[A-Za-z0-9._+@\-]+"
        title="Letters, digits and . _ - + @"
        required
        data-first
      />
      <RoleField value={role} onChange={setRole} roles={roles} />
    </ActWindow>
  );
}

function ChangeRole({
  person,
  roles,
  onClose,
  onDone,
}: {
  person: Person;
  roles: readonly Role[];
  onClose: () => void;
  onDone: () => void;
}) {
  const [role, setRole] = useState<Role>(person.role);
  return (
    <ActWindow
      title={`Change the role of ${person.name}`}
      yes="Change"
      onClose={onClose}
      work={async () => {
        await send(`people/${person.id}`, "PATCH", { role });
        onDone();
      }}
    >
      <p>It counts from their next request on. Keys of theirs above the new role end.</p>
      <RoleField value={role} onChange={setRole} roles={roles} />
    </ActWindow>
  );
}
