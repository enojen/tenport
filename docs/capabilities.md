# Capabilities

What Tenport must do. Each item has a status:

- **Today**: Tenport does it now. Until 2026-12-01 this status meant that the tenbox server
  (`tenbox/server`, TypeScript) did it, and that Tenport had to do the same. That server is gone
  now (section 9). A row that Tenport has not taken over says so.
- **Decided**: the user decided it. Tenport is built this way.
- **Proposed**: a proposal that waits for the user's yes.
- **Open**: a question with no answer yet.

## 1. Accounts

| Capability | Status |
|---|---|
| A user has a name, a GitHub login and an email | Today |
| A user calls the API with a bearer token. The server stores only the token's hash | Today |
| A user is added by hand with a server command (`user add`) | Today; login below replaces it |
| The first admin: a setting of the server names the owner's GitHub login. That person becomes admin on their first GitHub login; nobody else can. No sign-up screen, no server command | Decided |
| A person logs in from the panel, or with `tenbox login`: the CLI shows a code and the person confirms it in the browser | Decided |
| Login is with GitHub only | Open |
| An organization is Tenyard's own group of users and projects. It is not a GitHub organization | Decided |
| A user is a member of one or more organizations, as `admin` or `member` | Today |
| Data of the whole cluster, such as costs, is for an organization admin only | Not in Tenport yet: it has no data of the whole cluster (section 9, steps 8 and 9) |

## 2. Projects

| Capability | Status |
|---|---|
| A project belongs to one organization and has a name and a repository | Today |
| A project is added by hand: an organization admin calls `POST /projects`. The tenbox server had a command for it (`project add`) | Today; `tenbox init` below replaces it |
| GitHub access and the tracker belong to the project, not to the organization. They can be different for each project | Decided |
| A project gets repository access when the GitHub App is installed on its repository. The login's GitHub account only says who the person is | Decided |
| The tracker of a project is GitHub Issues or ClickUp | Decided |
| GitHub Issues needs no extra connection: the App can write issues | Done (2026-12-02): `PUT /projects/{project}/tracker` with the kind `github`. Tenport writes the issues with the App's token for the repository |
| ClickUp needs a personal token (`pk_…`) and a list id for the project. Tenport stores the token and gives it only to that project's sessions and runs | Done (2026-12-02) in another form: `PUT /projects/{project}/tracker` with the kind `clickup` takes the `list`. `PUT /projects/{project}/secrets/tracker_api_key` writes the token to the Secret `project-<project id>`, and Tenport keeps no copy. Tenport calls ClickUp itself, so no session or run gets the token |
| ClickUp OAuth and webhooks. A webhook needs a public address: a Tailscale Funnel node that opens only the webhook path, with an HMAC check | Proposed, later |
| Each project has its own steps, from its `tenbox.yaml`. Tenport sends them with the project | Decided |

### `tenbox init` (proposed)

The CLI asks for every setting once, and Tenport stores them. After that, the person only runs
commands.

1. The CLI checks the login. With no login, it asks for one first.
2. It asks for the organization.
3. It finds the repository from the git remote.
4. It asks Tenport whether the App is installed on the repository. If not, it shows the install
   link.
5. It asks for the tracker. GitHub Issues needs no more questions. ClickUp needs the token and
   the list id.
6. Tenport saves the project. The CLI writes the project id to the `id` field of `tenbox.yaml`.

Init does not open a lane.

### The steps of a task (replaced)

Replaced on 2026-12-07: there is no babysitter that picks the steps of a task. Tenbox runs the
steps of every task in one chain (`worker`, `check`, `try`, `pr-worker`), and `tenbox next`
picks the next step from the events of the task. A project with no full checks goes from the gate
to `try` when the task has Try scenarios and no Try run at the gate sha, else to `pr-worker`;
the Try rules are the same as after a green full check.

Since 2026-12-09 Tenport folds the events of the task and names the next step
(`GET /tasks/{task}/state`). `tenbox next` starts the step that Tenport names. Since 2026-12-15 Tenport starts the run of the next step of a cluster task itself. It also replaces a worker agent that ended before its step was done, up to three runs in a row, and `POST /tasks/{task}/next` starts it again for a chain that stopped.

## 3. Agents

Three names, decided 2026-11-18. An **agent** is a coding agent that a user connects, with its
account: a kind (`claude-code` today; `codex` or `opencode` can come later), the account's
login or key, and a name, such as "personal" or "work". A **session** is one agent at work
(section 4). A **role** is the work of a session: the agents of the Tenbox plugin, `worker`,
`reviewer` and `try`. Only the roles are the user's own workflow; projects, tasks, runs, agents
and sessions do not know it, so a second workflow would change the roles only. The lane session
of section 4 is the session the user talks to; it has no role of its own.

| Capability | Status |
|---|---|
| A user adds one or more agents, each with its kind, its account and its name: `POST /agents` and `GET /agents` today, the panel later | Done (2026-11-19), panel open |
| A session and a run use an agent of the person who started them, never another person's | Decided |
| A user's first agent is their default, and the user can make another agent the default at any time. A session or a run may name another agent of the user; else it uses the default. A user with no agent cannot start one: Tenport answers 400 | Done for runs (2026-11-19): `POST /runs` takes `agent`, else the default; `no-agent` is the 400. Making another agent the default is open |
| The account of an agent is the Secret `agent-<agent id>` in namespace `tenbox`, key `credentials.json`, and a Job reads the Secret of its agent (`__AGENT_ID__` in the template). `PUT /agents/{agent}/login` writes it; Tenport keeps no copy, not in its database, not in an event, not in a log, and never gives it back. `agent.login_changed` and `GET /agents` tell only when it changed | Done (2026-11-19) |
| Phase 1, one user: the claude.ai login, as today, and chat with Remote Control | Proposed |
| Phase 2, other users: each organization brings its own API key, and the chat moves into Tenface with the Agent SDK | Proposed |
| In phase 2, the API key belongs to the organization or to the user | Open |

What the Claude Code docs say (checked 2026-11-16):

- Remote Control (chat from the phone) needs a claude.ai login. It does not work with an API key
  or with `claude setup-token`.
- `claude setup-token` makes a token that is good for one year and "can only make model
  requests".
- On the first start, `claude remote-control` asks "Enable Remote Control? (y/n)" and asks to
  trust the folder. With no terminal, it stops with "Workspace not trusted". The docs show no
  flag that skips this. Whether it starts in a pod without a question is not proven yet.
- Anthropic's terms do not allow a product to offer the claude.ai login to its users. Each end
  user must use their own API key, subscription or cloud provider credential. So if Tenyard is
  offered to other people, each organization brings its own API key.

## 4. Lanes and sessions

A lane is one long piece of work: its goal, its phases in order, and its decisions, notes and
handoffs. A phase is one part of a lane, with a name, a "done when" text and a state
(`planned`, `started`, `finished`, `skipped`); it can have no task, or many tasks. A task is
one PR, as before, and it can belong to one phase of one lane. A lane belongs to an
organization and can hold tasks of any of its projects. Tenbox keeps no lane data: the lane
session, the Claude Code session the user talks to about a lane, reads the lane from Tenport.

| Capability | Status |
|---|---|
| The lane events `lane.opened`, `lane.phase_planned`, `lane.phase_started`, `lane.phase_finished` and `lane.task_added` go to `POST /events`, in a request with no task event | Today |
| `POST /lanes/{lane}/tasks` adds a task to a phase by the name of its project: with `title` and `description` it first writes the task in the tracker, with `task` it takes a task that exists; the phase and the project are checked before the tracker is written. `POST /lanes/{lane}/task-orders` sets or removes the order of two tasks by the names of their projects | Today |
| `POST /lanes/{lane}/phases` plans the next phase: Tenport gives it the next number of the lane and writes `lane.phase_planned`, so two clients that plan at once get two numbers | Today |
| A lane id is a short name the user gives, such as `thin-tenbox`, and is taken once in an organization | Today |
| A phase takes the next number of its lane. It starts once, and finishes only when every task of the phase is closed | Today |
| A task closes with `task.closed`. Tenbox sends it with `tenbox close`, and Tenport writes it as the server when the GitHub issue of the task is closed (the `issues` webhook, for a project with a `github` tracker), also for a task that never started: someone else may have done the work | Today |
| A task is in one lane at most, of a project in the organization of the lane, and joins a phase that is not finished | Today |
| `lane.decision_made`, `lane.note_added` and `lane.handoff_written` keep the fields their sender gives, as the records of a task do | Today |
| `GET /lanes/{lane}` gives the phases in order, each with its tasks and their state (`not_started`, `started`, `closed`), the fields of the last `lane.handoff_written` (`handoff`, none before the first) and the projects of its tasks with their repos (`projects`); `GET /lanes/{lane}/events` gives the events | Today |
| Only a member of the organization writes or reads a lane. A run token sends no lane event | Today |
| The lane session starts with `tenbox lane start <lane>`, in an empty directory of the Tenbox home, and goes on after a handoff with the same command | Decided, 2026-12-07 |
| A pause of a lane (`lane.paused`, and `tenbox next` starts nothing) | Later, when needed |

Decided on 2026-12-07: the lane above takes the place of the planner and babysitter sessions,
the lane branch, and the messages between sessions that this section proposed before. The
user opens a lane; there is no planner. Each task opens its PR into `main`, as before.

## 5. Runs on the cluster

| Capability | Status |
|---|---|
| For each Job, Tenport makes a one-hour GitHub App token for that project's repository only | Today |
| The box never sees the real token. It gets a placeholder, and the injector asks Tenport for the real token while the Job is open (`POST /run-credentials`). This route opens nothing else | Today |
| The placeholder is made from the Job's uid with a key. A changed key breaks the runs that are open at that time | Today |
| Tenport reads the boot log of each ended pod and stores it as a `run.finished` event. It lists the runs of a task | Today |
| The tracker key of a project goes to a Secret. Tenport writes it when an admin changes it, and keeps no copy (section 9) | Decided; done: `PUT /projects/{project}/secrets/tracker_api_key`. The CLI no longer writes it, and the Job template of Tenyard does not read it: Tenport calls the tracker itself (section 2) |
| The claude.ai login of the boxes is copied from the computer to a Secret. The agents of section 3 replace this copy | Decided, 2026-11-18; done: `tenbox agent login` sends the login to `PUT /agents/{agent}/login` |

## 6. Events, costs and notices

| Capability | Status |
|---|---|
| The CLI sends an event each time a task moves. Tenport stores each event once, in one transaction | Today |
| Tenport watches the Nodes and stores an event when a worker comes or goes, with its Hetzner type and hourly price | Not in Tenport yet (section 9, step 8) |
| Tenport watches the task volumes and stores their size and price | Dropped: there are no task volumes (section 9) |
| A closed task's volume is deleted after a grace period. An idle open volume sends a notice to ntfy | Dropped: there are no task volumes (section 9) |
| The costs of a time window: what the workers and the task volumes cost, and each task's share | Not in Tenport yet (section 9, step 9) |
| A `/metrics` page for Prometheus with the workers and the volumes that are up | Not in Tenport yet (section 9, step 9) |
| A copy of the database to a file (`backup`), which goes to Object Storage each day | Not in Tenport yet (section 9, step 10). Tenport's database has no backup today |
| The API documents itself: `/openapi.json` and `/docs` | Today for `/openapi.json`; `/docs` is not built (section 9, step 10) |

### Every change is an event (decided, 2026-11-16)

Every change reaches Tenport as an event: a task step, a question of a session, an answer, a
node that comes or goes. Tenport writes the event to a log that is never changed. In the same
transaction it updates the tables that hold the state now, and the SSE stream tells the panel.

- The log gives the history, the panel's timeline and the costs. The tables give fast reads.
- A broken table can be built again from the log. Tenport does not replay the log on each
  start: this is not full event sourcing.
- Each event type is a Rust type, with one function that updates the tables.
- Every command that changes the state sends an event, from a person or from a session. A command
  that only reads, such as `status`, sends none. Tenport writes who did it from the token, so the
  log is the audit (decided, 2026-11-16).
- An event type that is out only gets new fields, and a new field is optional. A field never
  changes its meaning; a new meaning is a new event type. So an older CLI keeps working, and an
  event needs no version field. Tenport refuses an unknown type, and the CLI then says to update
  tenbox (decided, 2026-11-16).

A card, for example: a decision the worker asks the user.

1. The worker runs `tenbox ask`, which sends `card.opened` with the question and the options,
   and waits.
2. The user answers with `tenbox answer`, which sends `card.answered`. With no answer in time,
   Tenbox sends `card.expired`, and the card stays open.
3. The worker gets the answer from the events of the task.

When the panel answers a card, it writes an event, so this will be an exception to "the panel
only shows" (see the open question on the panel's buttons).

## 7. The panel's API

Rules from the panel's RAM measurements (2026-11-15). Low browser RAM is the user's first concern.

| Capability | Status |
|---|---|
| The panel reads the state over SSE | Decided |
| On connect and on each reconnect, Tenport sends the full state at once: a summary of all projects and the full task tree of the project in view | Decided |
| The summary of a project has its name, its task counts and the open cards of its tasks. Only the project in view gets its task tree. A lane belongs to an organization, not to a project, so it has its own view | Decided; lanes and cards changed on 2026-12-07 |
| Finished tasks and session notes go with a limit (the last N), so the state does not grow without end | Decided |
| The stream always answers 200 with the SSE content type. Any other answer stops the browser's retries, and the panel stays offline | Decided |
| `Cache-Control: no-cache`, and no buffering on any proxy in between | Decided |
| Tenport refuses a move that puts a task under itself or under one of its children. The panel only shows what it gets | Decided |
| One name for each task state. Today the state says `todo` and the screen says `waiting` | Open |
| One source for "needs you": the open cards, which only events change | Decided; cards since 2026-12-07 |

## 8. What stays outside Tenport

- The git and worktree work and the `fast` checks: the CLI does them where the code is. The
  `full` checks run in a `check-run` run on the cluster, and Tenport opens the pull request
  (`POST /pull-requests`).
- The roles of the Tenbox plugin (`worker`, `reviewer`, `try`) and its skills: they stay with
  the coding agents. They write their state to Tenport instead of to local files.
- The cluster's manifests and its own Secrets: they stay in the `tenyard` repository. The
  Secrets `project-<project id>` are the exception: Tenport writes them (section 9).

## 9. The move from the tenbox server

Tenport takes over every job of the tenbox server, and every talk with the cluster, one PR at a
time. In the end only Tenport talks to Kubernetes: the CLI on a computer and the session in a box
send their requests to Tenport, and a computer keeps only `TENPORT_URL` and `TENPORT_TOKEN`; no
kubeconfig, no project secrets. Then `server/` and the CLI's Kubernetes code are
deleted from tenbox. The live server ran the image of tenbox commit `71dbd66` to its end; no
commit after it changed the server.

Each step deletes the code it leaves dead, in the same step and in every repository (decided,
2026-11-18), while the work is fresh: the CLI's Kubernetes code goes in step 6, not in step 11.
`server/` was the one exception: the live server was frozen at `71dbd66` and still watched the
nodes, the costs and the backups, so it went whole. `server/` left tenbox on 2026-12-01, and the
live server left the cluster on 2026-12-07 (tenyard #181). Steps 8 to 10 are not built: Tenport
stores no nodes and no costs, and its database has no backup yet.

Decided (2026-11-17):

- Tenport starts the Jobs. `run/job.yaml` stays in tenyard; Flux gives it to Tenport as a
  ConfigMap. Tenport's ServiceAccount may create, read and delete Jobs and Secrets in the
  `tenbox` namespace only.
- Tenport talks to the cluster with the `kube` crate, behind one trait with a fake for tests.
  It lists the cluster on a timer and turns each change into an event; no watch streams.
- A project secret (the tracker key, the ntfy URL) goes from the admin's CLI to Tenport, and
  Tenport writes it to the Secret `project-<project id>`. Tenport keeps no copy: not in its
  database, not in a log. The API only writes a Secret and never gives it back; it tells only
  that it is there and when it changed. Only an organization admin may write one. k3s has
  `secrets-encryption` (tenyard #127), so the Secrets are encrypted on disk.
- While both servers run, Tenport's Jobs have their own label,
  `app.kubernetes.io/managed-by: tenport` in place of `app: tenyard`, so the tenbox server never
  touches them. The one egress proxy's injector asks Tenport (decided, 2026-11-18, tenyard
  #131), so a Job of the CLI, whose placeholder the tenbox server writes, has no GitHub until
  step 6. A second proxy would keep the CLI's Jobs working only for that time. Every box pod has the label
  `box: "true"`, and Tetragon and the process metrics select it, so they see the boxes of both.
- Tenport is open on the tailnet only, like Grafana. A public domain waits for more users. The
  one exception is `POST /github/webhook`: a Tailscale Funnel node opens this path only, so
  GitHub can reach it (tenyard, `apps/tenport/tailnet.yaml`).
- The task home is no longer a volume: a worker agent starts from
  git and from the events in Tenport, so Tenport does not watch volumes.
- The box's directories come from the project id, not from its name (decided, 2026-11-18):
  `~/wt/<project id>/main` and `~/wt/<project id>/<task>`. The
  CLI takes the name from `tenbox.yaml` or from the checkout's directory, which can change at
  any time, and Tenport from `POST /projects`; the two names can differ, and a run then clones
  again next to the home it restored. The id is the same in both and never changes. The box
  moves a restored home's one `wt/<name>/` to `wt/<project id>/` once. This is a tenbox change;
  until it ships, Tenport fills `__PROJECT__` (the `project` label and `TENBOX_PROJECT`) with the
  name as a label value: each character other than a letter, a digit, `-`, `_` or `.` becomes
  `-`, at most 63 characters, ends that are not a letter or a digit cut, and the project id when
  nothing is left. The `project` label stays the name after the move (decided, 2026-11-18): it is
  for reading in kubectl and Grafana; `project-id` is the one that matches.

What the tenbox server and the CLI did, and where Tenport is:

| The tenbox server and the CLI | Tenport |
|---|---|
| `GET /health`, `GET /openapi.json` | Done |
| Users, organizations, memberships (`admin` or `member`), tokens; each request needs a user token | Done |
| `project add` command: a repository joins an organization as a project | Done as `POST /projects` and `GET /projects` |
| `POST /events`: takes the task events; an id that comes twice is stored once | Done; the CLI sends `task.started` and `task.closed` |
| The CLI starts, follows, stops and deletes the Jobs with a kubeconfig | Done in steps 3 and 6 |
| The CLI writes the Secret `project-<project id>` before each Job | Done as `PUT /projects/{project}/secrets/{name}`; the CLI stops in step 6 |
| `POST /run-credentials`: the injector sends a Job's placeholder and gets the real GitHub token, good for one hour and only for that project's repository. This route needs the injector token, not a user token | Done |
| A placeholder Secret for each new Job | Done |
| `run.finished` when a box container ends, with the OOM count and the close output from the pod log | Done: with the exit code and the output of every command, not of `close` only |
| `GET /tasks/{task}/runs`: the runs of a task | Done as `GET /runs?project=<id>&task=<id>` |
| Nodes, every 30 seconds: a worker that comes or goes, with its Hetzner type and hourly price | Step 8; not built |
| Task volumes: their price, the deletion after the grace period and the ntfy notice | Not moved: no task volumes |
| `GET /costs?from&to`, the `costs` command and `GET /metrics` | Step 9; not built |
| `user add` command: a new user; the token shows once, in its output | Done as `tenport user add` |
| `backup --to <file>` command: a copy of the database. A CronJob runs it each day at 03:00 and keeps 7 days | Step 10; not built |
| `GET /docs`: the Swagger page | Step 10; not built |

The steps, in order:

1. `POST /events`, and the CLI sends its events to it. Done.
2. Tenport in the cluster, next to the tenbox server: its image, its ServiceAccount and Role,
   and a Tailscale node, in tenyard's manifests. It answers `/health` on the tailnet. The
   `user add` command comes here, so the first admin can be made in the pod. Done (2026-11-17):
   tenport #18 and tenyard #122; the first admin is made.
3. Tenport starts the Jobs. The template comes from the ConfigMap `run-template`
   (tenyard #124). The backing services of a check run come from the `compose.yaml` of the
   project. A run is one tenbox command in a box; its Kubernetes object is
   one Job with one pod, and the run has the Job's name. The run stays in Tenport after the Job
   is deleted. Its events are `run.started` and, in step 5, `run.finished`.
   Done (2026-11-17): the cluster client (tenport #20), `POST /runs` (tenport #21), the box
   label (tenyard #123), the Role and the ConfigMaps (tenyard #124), the runs API (tenport #24),
   and the image of tenport main in tenyard (tenyard #125), with a real run from the live
   Tenport.
   - The run kind `project-runtime` (`POST /runs` with `sha`; class `build` by default) starts the
     running project of a task: a Pod and a Service (and a NetworkPolicy) from the template
     `project-runtime.yaml`. The project image is `<TENPORT_REGISTRY>/<project>:<sha>`, as the check
     run pushed it; the environment, the port and the healthcheck of the `build` service of the
     `compose.yaml` at the sha go to the project container; each backing service becomes a
     sidecar; each compose service name is a host alias of 127.0.0.1; the try sidecar
     (`TENPORT_TRY_SIDECAR_IMAGE`) gets the project port and, with `try.database` of
     `tenbox.yaml` (sqlite), the directory of the database as a volume shared with the project.
     It has no run token and does not make the task busy. When its pod is ready, `GET
     /runs/{name}` gives `address` and `sidecar` (full cluster URLs, ports 7700 and 7701).
     `DELETE /runs/{name}` removes it; a pod that ended (the template's deadline) is removed at the
     next tick. The run token of a run of the same task may start, read and remove it.
   - The runs API: `GET /runs?project=<id>&task=<id>` lists the runs of a task (the CLI's
     `machine ls`); `GET /runs/{name}` gives one run: `name`, `project`, `task`, `command`,
     `class`, `created`, `phase` and `reason`; `GET /runs/{name}/log?follow=true` gives the
     log of the box container as plain text; `DELETE /runs/{name}` stops the run and deletes
     its Job and pod (the CLI's `machine stop` lists the running runs of the task and deletes
     each). `phase` uses the Kubernetes words `Running`, `Succeeded`, `Failed`, and `Unknown`
     when the Job is gone (10 minutes after it ends) and no `run.finished` is stored yet.
     `reason` is the box container's, such as `OOMKilled` or `CreateContainerConfigError`.
     404 for a run Tenport does not know, 403 for a user outside the project's organization.
     The log does not wait. When the box container has not started, it answers 409 with the
     code `box-not-started`, the reason, and `Retry-After: 5`: the client asks again after 5
     seconds. When the Job is gone, 409 with the code `job-gone`: asking again does not help.
   - Deleting a task moves to step 4.
4. Done (2026-11-18); k3s has `secrets-encryption` (tenyard #127). What a run needs comes from Tenport: the
   project secrets, the GitHub App token, the placeholder Secret and `POST /run-credentials`.
   Deleting a task (the CLI's `machine rm`). One PR for each, in this order.
   - The project secrets: `PUT /projects/{project}/secrets/{name}` with `{"value": ...}`,
     `DELETE /projects/{project}/secrets/{name}`, and `GET /projects/{project}/secrets`, which
     gives each `name` and when it `changed`, never a value. A name is `tracker_api_key` or
     `ntfy_url`, the keys the Job template reads. Their events are `project.secret_changed` and
     `project.secret_deleted`, with the name only. Until step 6 the CLI still writes the whole
     Secret before each of its Jobs, with the values of the computer. Done: tenport #31.
   - Deleting a task: `DELETE /tasks/{task}?project=<id>`, with the event `task.deleted`. A
     member of the project's organization may delete, as with `machine rm`. It answers 409
     `machine-busy` while a Job of the task runs, and deletes nothing. Else it writes `task.deleted`
     and answers `project` and `task`, so a second delete is safe. Only Tenport writes
     `task.deleted`: `POST /events` refuses it with 400. Done: tenport #34.
   - The placeholder (4a): right after a Job is created, Tenport writes the Secret
     `<job>-placeholder` with the key `placeholder`: the prefix `tbxph_` and the base64url
     HMAC-SHA256 of the Job's uid under the key of `TENPORT_RUN_CREDENTIAL_KEY_FILE`, the same
     as the tenbox server's. The Job owns the Secret, so Kubernetes deletes it with the Job. When the write
     fails, Tenport deletes the Job. Tenport does not serve without the key. Done: tenport #36.
   - `POST /run-credentials` (4b): the injector sends `{placeholder, host}` with the injector
     token of `TENPORT_INJECTOR_TOKEN_FILE` and gets `{ok, value}`, the one-hour token of the
     GitHub App (`TENPORT_GITHUB_APP_ID`, `TENPORT_GITHUB_APP_KEY_FILE`) for the repository of
     the open Job whose placeholder it is. Only a Running Job labelled
     `app.kubernetes.io/managed-by=tenport` counts; the host must be `github.com` or
     `api.github.com`. 404 for any other placeholder or host, or when the App is not installed
     on the repository; 401 without the injector token. Tenport keeps the token of each open Job
     and makes a new one 5 minutes before it ends. The answer is `{value}`: Tenport's answers
     have no `ok`, and the injector reads only `value`. Done: tenport #37.
   - tenyard (4c): the injector of the egress proxy asks Tenport, with Tenport's injector
     token. The App key is the same; the placeholder key and the injector token are new
     values, so neither server can use the other's. Done: tenyard #131, with a real run from
     the live Tenport (tenport 59eb6df): `start`, `approve` and `build` of a task of
     `enojen/tenbox-demo` cloned the private repository, pushed its branch and opened a draft
     PR as the App (tenbox-demo #20).
5. The runs: `run.finished`, so `GET /runs?project=<id>&task=<id>` and `GET /runs/{name}` keep
   the phase after the Job is deleted. `run.finished` also keeps the JSON result of the tenbox
   command (the last JSON line of the box log) as `output`, and `GET /runs/{name}` gives it. A
   session waits for a run with `GET /runs/{name}` until `phase` is not `Running`, and reads
   `phase`, `reason` and `output` there: it never reads a log. A followed log is for a person,
   in a terminal or in the panel.
   Done (2026-11-18): `run.finished` holds `phase` (`Succeeded`, `Failed` or `Unknown`),
   `reason`, `exit_code`, `oom_kill` and `output`. `reason` is the most exact one: the Job's
   (`DeadlineExceeded`; not `BackoffLimitExceeded`, which only says the pod failed), else the
   pod's (`Evicted`), else the box container's (`Completed`, `Error`, `OOMKilled`); a run that
   `DELETE /runs/{name}` stops is `Failed` with `Stopped`. `exit_code` is the box container's,
   the code of the tenbox command (`boot.sh` exits with it), 137 when the box was killed.
   `oom_kill` is the count of the boot line: processes killed for memory inside a box that
   went on, which no Kubernetes reason shows; null when the box wrote no boot line. `output`
   is the last top-level JSON object of the box log, a `{` line to a `}` line at column 0, as
   tenbox prints it. Tenport writes it in
   two places: a timer lists Tenport's Jobs every 30 seconds, and `GET /runs` and
   `GET /runs/{name}` write it when they see an ended Job first, so a session that sees
   `Succeeded` also sees `output`. A run has one `run.finished`; a second is refused. A run
   whose Job went before Tenport saw it end, as when Tenport is down for more than the 10
   minutes a Job is kept, ends `Unknown`, so the timer stops looking for it.
6. The CLI stops talking to the cluster: `tenbox machine run/logs/wait/stop/ls` go to
   Tenport. The kubeconfig leaves the computer.
   Done (2026-11-19, tenbox #318): `machine run` puts the project secrets
   (`PUT /projects/{id}/secrets/{name}`), then `POST /runs`; `--wait` reads
   `GET /runs/{name}` until `phase` is not `Running`, and never a log; `logs` reads
   `GET /runs/{name}/log`; `stop` deletes each `Running` run of the task. The CLI has no
   Kubernetes code. Each request to Tenport is tried again, once a second for up to
   10 seconds, when Tenport does not answer or answers 502 or 503: the gap of a deploy.
   - `machine ls <id>...` took one or more task ids. Lanes became rows in Tenport's database
     (decided 2026-11-18, built 2026-12-07: section 4), so no session reads a lane from a
     markdown file. The machine commands left Tenbox with its new flow.
   - `machine rm` is gone (decided, 2026-11-18). A person deletes, never an agent: the panel
     will call `DELETE /tasks/{task}`.
   - A 409 `box-not-started` whose reason does not go away alone, such as
     `CreateContainerConfigError` or `ErrImagePull`, stops `logs` and shows the reason.
   - One project, one id: Tenport's. `tenbox.yaml` takes the id that `POST /projects` gives
     (`tenbox-demo`: `7ihtah`, tenbox-demo #22), as `tenbox init` does (section 2).
   - Still on the computer then: the kubeconfig, for one job only. `machines/login` copied the
     user's Claude login to the cluster with `kubectl`. It left when Tenport gave the box its
     Claude login, with the agents (section 3): `machines/login` now runs
     `tenbox agent login`, which calls `PUT /agents/{agent}/login`. The computer needs no
     kubeconfig.
   - Later: the tracker key goes through the injector, as the GitHub token does, from a login
     on the panel; then the CLI stops putting it. ntfy leaves the tasks when the panel shows
     the notices; it stays for the platform's alerts, to the owner only.
     The CLI stopped putting the tracker key in another way: Tenport calls the tracker itself
     (section 2), and a box gets no tracker key. The Job template of Tenyard reads no
     `ntfy_url` either.
7. A session in a box reaches Tenport from inside the cluster with a run token that starts runs
   in its own project only, with a limit on nested runs and on open runs at one time.
   Done in part (2026-12-07): each run gets a run token (`tbxr_...`) that reaches only its own
   task. A run starts no Job while another Job of its task runs (409 `machine-busy`). No other
   limit on nested runs or open runs is built.
8. The cluster watch: nodes, with their Hetzner type and price. Not built.
9. Costs: `GET /costs`, the `costs` command and `GET /metrics`, with the workers. Not built.
10. The `backup` command and `/docs`. Not built.
11. The tenbox server stops: copy its data into Tenport, then delete `server/` and the CLI's
    Kubernetes code from tenbox. Tenport's Jobs go back to the label `app: tenyard`, and the
    pod label `box: "true"` (tenyard #123) goes: Tetragon and the process metrics select
    `app: tenyard` again.
    Done in part: `server/` left tenbox on 2026-12-01, and the server left the cluster on
    2026-12-07 (tenyard #181). Tenport's Jobs still have
    `app.kubernetes.io/managed-by: tenport` and no `app` label, and Tetragon and the process
    metrics still select `box: "true"`.

## Open questions

1. Is the two-phase plan for Claude right?
2. In phase 2, does the API key belong to the organization or to the user?
3. Do "Start" and "Stop" of a lane session go in the panel, or only in the CLI?
4. Is login with GitHub only?
5. Try Remote Control in a pod before the server work: does it start without a question?
6. Which name does a task state use: `todo` or `waiting`?
