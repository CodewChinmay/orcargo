# The environment page

Why each environment of a workspace has a page of its own, and what the page keeps apart. The data in the
examples is made up.

## What the cards and windows could not do

Until now a remote environment was one card on the workspace screen. Everything about it opened from that card
as a window: the status report, the readiness check, the release form, the deployment log.

| Question of the operator | Card and windows | Page |
|---|---|---|
| Which environment and target? | In the card; gone once a window covers it | In the head of every part of the page |
| Which version is active? | Only per service, after "Check VPS" | One fact in the head, with where it comes from |
| How old is this? | A clock time in the card, lost on leaving the screen | An age that counts, and a word: not checked, fresh, stale, unreachable |
| What will run? | Named in a question, as text of the job | A review that is read before anything starts |
| Who approved? | Not shown | In the list of attempts and on each attempt |
| What failed? | In a log window, by reading | The stage that stopped is opened first; the log is second |
| How do service and data come back? | Not shown for a server | A part of its own: backup, drill, restore point, ways back |

A window has no address, so a colleague cannot be sent to "the failed deployment of production", and a
terminal cannot print a link to it. A card that holds five buttons and two lists is no longer scanned.

## The structure

```
#/stacks                              the workspace: one short card per environment, each links in
#/environments/production             head + what needs attention + services in short + last attempts
#/environments/production/services    every service and every check of the last look
#/environments/production/releases    choose a release, read its review, start it; all attempts
#/environments/production/recovery    backup, restore drill, restore point, ways back
#/environments/production/deploy/45   one attempt: stages, question, output
```

The head is the same on every part: target, active version, when the server was last looked at, the last
attempt, a running job, and one main button. The button is the next thing this environment needs: answer a
waiting deployment, follow a running one, decide about an unsettled one, look at a failed one, look at the
server, or review a release.

## Decisions

- **The page does not contact the server by itself.** A look is an SSH connection made as the owner. It can
  wait on a network, and it leaves a line in the server's log. So the first look stays a button, as the guide
  promises. What was seen is kept while the panel is open, with its age, and is called stale after five
  minutes or once a deployment ended after it. Tags are read from the local checkout, which is not a look.
- **Services and attempts are two facts.** "3 of 3 services run" and "the last update failed" stand side by
  side in the head. Neither colours the other.
- **Not checked, stale, unreachable and nothing there are four states**, each with its own word and shape.
  None of them is drawn as good.
- **The review is a surface, not a window.** It is read top to bottom in the order of the decision: where,
  which version, which images, what changes in the declarations, what could not be checked and why, what
  happens to the service, then the button. Before the deployment starts, the page reads the review again;
  when its id differs, it lists what changed and asks again. The job then asks its question against the same id.
- **One list of attempts** for a terminal and the panel, from the history of the server and the jobs of the
  workspace. An attempt that waits in a terminal says so and has no answer button here.
- **Stages before output.** An attempt shows its stages with the time each took and whether news still
  arrives. The output is below, folded, with search, a pause, wrapping and copy.
- **Recovery names what is lost.** Backup made, restore drill proven and restore point are three signals;
  "no record", "failed" and "not known" read differently, and no record of a drill is not
  called "never done". Each way back says what it does to the data
  and on which machine its command runs. A failed first install leads to repair and install again.
- **Other roles** get what the server sends them: the name of the environment and that it is on a server. The
  page says that the rest is for the owner of the workspace and what to do instead.

## What stays

The mark, the tokens, the type scale, the line with marks for stages, and the windows for a question that
needs the password. The stack page (`#/stacks/<number>`) stays the place for a local environment.
