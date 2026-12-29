import { IconCopy, IconSearch } from "@tabler/icons-react";
import { useState } from "react";
import s from "../page.module.css";
import { Button, PageHead } from "../parts";

type Command = { run: string; purpose: string; panel?: string; screen?: string };
const groups: { title: string; commands: Command[] }[] = [
  {
    title: "Inspect",
    commands: [
      {
        run: "status -e <environment>",
        purpose: "Inspect service versions, health and backup age.",
        panel: "Stacks",
        screen: "stacks",
      },
      {
        run: "check -e <environment>",
        purpose: "Check Compose, required settings and host readiness.",
        panel: "Stacks",
        screen: "stacks",
      },
      {
        run: "history -e <environment>",
        purpose: "Read version changes and recorded backup outcomes.",
        panel: "Activity",
        screen: "activity",
      },
      {
        run: "disk",
        purpose: "Measure Docker disk usage and identify unused images.",
        panel: "Disk",
        screen: "disk",
      },
      { run: "config -e <environment>", purpose: "Validate Orcargo settings without Docker." },
      {
        run: "export -e <environment>",
        purpose: "Print the declared images, ports, mounts and setting names.",
      },
      {
        run: "plan <manifest> -e <environment>",
        purpose: "Compare declarations with a saved manifest.",
      },
      {
        run: "watch --once -e <environment>",
        purpose: "Check the stack and send configured alerts when its state changes.",
        panel: "Problems",
        screen: "problems",
      },
    ],
  },
  {
    title: "Release and recovery",
    commands: [
      {
        run: "deploy <version> -e <environment>",
        purpose: "Ship a tagged release to the environment's configured server.",
        panel: "Workspace",
        screen: "stacks",
      },
      {
        run: "deploy --follow -e <environment>",
        purpose: "Read the latest deployment output from the server.",
        panel: "Workspace",
        screen: "stacks",
      },
      {
        run: "install <version> -e <environment>",
        purpose: "Install a release on the machine that will run it.",
      },
      {
        run: "update <version> -e <environment>",
        purpose: "Run a checked update on the machine that runs the stack.",
      },
      {
        run: "rollback -e <environment>",
        purpose: "Review the previous version and the database recovery options.",
      },
      {
        run: "backup -e <environment>",
        purpose: "Run the configured backup and verify its timestamp.",
      },
      {
        run: "restore-drill --help",
        purpose: "Review how to verify a catalogue backup in an isolated Docker project.",
      },
      { run: "preview --help", purpose: "See how to manage pull request previews." },
    ],
  },
  {
    title: "Workspace and administration",
    commands: [
      {
        run: "",
        purpose: "Open the current workspace panel.",
        panel: "Workspace",
        screen: "stacks",
      },
      {
        run: "setup",
        purpose: "Configure the workspace panel or register another local environment.",
      },
      { run: "init", purpose: "Write an initial Orcargo settings file from Compose." },
      {
        run: "stacks",
        purpose: "List the stacks registered on this machine.",
        panel: "Stacks",
        screen: "stacks",
      },
      { run: "serve", purpose: "Run the shared panel and its configured watches." },
      { run: "web", purpose: "Open a temporary stack panel." },
      {
        run: "gateway --help",
        purpose: "Review gateway and domain configuration options.",
        panel: "Addresses",
        screen: "addresses",
      },
      { run: "service --help", purpose: "Review operating-system service installation options." },
      { run: "tunnel --help", purpose: "Review how to open a private database connection." },
      { run: "setup-link", purpose: "Issue a one-time link for the first shared panel account." },
      { run: "reset-password <username>", purpose: "Issue a one-time password reset link." },
    ],
  },
];

export function CopyCommand({ command }: { command: string }) {
  const [state, setState] = useState<"ready" | "copied" | "failed">("ready");
  const template = /<[^>]+>/.test(command);
  const words = state === "copied" ? "Copied" : template ? "Copy template" : "Copy";
  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      setState("copied");
    } catch {
      setState("failed");
    }
  }
  return (
    <div className={s.commandLine}>
      <code>{command}</code>
      <Button onClick={() => void copy()} aria-label={`${words}: ${command}`}>
        <IconCopy size={15} aria-hidden />
        {words}
      </Button>
      <span role="status" className={state === "failed" ? s.quiet : s.hidden}>
        {state === "failed"
          ? "Clipboard unavailable. Select the command to copy it."
          : state === "copied"
            ? "Copied"
            : ""}
      </span>
    </div>
  );
}

export const shellArgument = (value: string) =>
  /^[a-z0-9_.-]+$/i.test(value) ? value : `'${value.replaceAll("'", "'\\''")}'`;

export function Commands({
  environments,
  workspace,
}: {
  /** Those of the workspace, else those of the stacks of the list. */
  environments: string[];
  /** Whether the panel has a workspace to open: a shared one has none. */
  workspace: boolean;
}) {
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState("");
  const environment = environments.includes(selected) ? selected : "";
  const terms = query.toLowerCase().trim().split(/\s+/);
  const matches = groups.map((group) => ({
    ...group,
    commands: group.commands.filter(({ run, purpose }) =>
      terms.every((term) =>
        `orcargo ${run} ${purpose} ${group.title}`.toLowerCase().includes(term),
      ),
    ),
  }));
  return (
    <>
      <PageHead title="Commands" />
      <div className={s.commandFilters}>
        <label className={s.commandSearch}>
          <span>Find a command</span>
          <span>
            <IconSearch size={18} aria-hidden />
            <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} />
          </span>
        </label>
        {environments.length ? (
          <label className={s.field}>
            <span>Environment</span>
            <select value={environment} onChange={(event) => setSelected(event.target.value)}>
              <option value="">Choose an environment</option>
              {environments.map((name) => (
                <option key={name}>{name}</option>
              ))}
            </select>
          </label>
        ) : null}
      </div>
      {matches.every(({ commands }) => commands.length === 0) ? (
        <p role="status">No commands match your search.</p>
      ) : null}
      {matches
        .filter(({ commands }) => commands.length > 0)
        .map(({ title, commands }) => (
          <section className={s.commandGroup} key={title} aria-label={title}>
            <h2>{title}</h2>
            <ul>
              {commands.map(({ run, purpose, panel, screen }) => (
                <li key={run}>
                  <CopyCommand
                    command={`orcargo ${environment ? run.replace("<environment>", () => shellArgument(environment)) : run}`.trimEnd()}
                  />
                  <p>{purpose}</p>
                  {screen && (workspace || panel !== "Workspace") ? (
                    <a href={`#/${screen}`}>Open {panel}</a>
                  ) : null}
                </li>
              ))}
            </ul>
          </section>
        ))}
    </>
  );
}
