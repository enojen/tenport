# Try

The Tenbox try agent tries a change of Tenport on a running server. Tenbox builds the image from
the root `Dockerfile` and starts it with the root `compose.yaml`. Both are only for Try: the
server of Tenyard is built from `crates/tenport-server/Dockerfile`.

The image is published as `ghcr.io/enojen/tenport-try`, public, so that a pull needs no login: the
tag `<sha>` on each push to main, and `latest`. Another project pins it by digest
(`ghcr.io/enojen/tenport-try@sha256:...`) in its own `compose.yaml` to start Tenport in try mode.

## The try mode

With `TENPORT_MODE=try` the server:

- sends the runs to a fake cluster, not to Kubernetes: a run is made, but no job runs; the
  run template is the one of the HTTP tests (`crates/tenport-server/tests/run-template`);
- sends its calls to GitHub and ClickUp to fakes inside the server,
  not to the real services, and keeps each request for `GET /try/requests`;
- adds the try user at the start, an admin of the organization `Try`, with the token of
  `TENPORT_TRY_TOKEN`;
- answers the Try paths below; without try mode they answer 404.

Every other setting points to a fake file in the image (`/etc/tenport/try/`).

## The fakes

- The fake GitHub has one state for every repo, and the GitHub App is installed on every repo.
  It knows a branch only after `PUT /try/github/branches/{branch}`. The url of a pull request is
  always `https://github.com/enojen/tenport/pull/<number>`; take the number from the answer of
  `POST /pull-requests`.
- The fake GitHub answers `GET /repos/{repo}/contents/tenbox.yaml` for every repo and every sha with one fixed `tenbox.yaml`
  that has one full check (`test: "true"`), and answers 404 for `compose.yaml`, so a check run in
  try mode has no backing service. No Try path sets these files.
- The fake GitHub keeps each issue that `POST /tasks` makes, so `GET /tasks/{id}` reads it back with
  its title and description until the server stops. A task that was never made answers 404.
- The fake ClickUp starts empty: it has no task and no list, so a flow that reads a ClickUp task
  cannot be tried yet.
- Each fake starts empty when the server starts.

## The keys a scenario can use

The address is `http://localhost:18080`.

| Who calls Tenport | Key |
| --- | --- |
| A user (Tenbox, the panel) | `Authorization: Bearer tbx_0000000000000000000000000000000000000000000000000000000000000001` |
| The injector | `Authorization: Bearer try-injector-token` |
| A GitHub webhook | the secret `try-webhook-secret` for the `X-Hub-Signature-256` signature |

These keys are not secret: they work only in the try image.

## The try user and its ids

A request takes ids, not names. `GET /me` gives the id of the organization `Try`
(`organizations[0].id`, such as `o-kd6ssl`). A run needs a project of that organization
(`POST /projects`) and an agent of the user: `POST /agents` with
`{"kind": "claude-code", "name": "try"}`.

## The Try paths

A run waits in its fake job until the scenario ends the job; Tenport records the end at the next
tick. `POST /try/tick` runs a tick at once, and the server's timer runs one every 30 seconds, as
on Kubernetes.

| Path | What it does |
| --- | --- |
| `POST /try/jobs/{name}` | Ends the job of the run `{name}`: `{"phase": "Succeeded"}`, or `{"phase": "Failed", "reason": "DeadlineExceeded"}`. Answers 204 |
| `GET /try/jobs/{name}` | The Job manifest that the fake cluster got for the run `{name}`, as JSON. Answers 404 when there is no such job |
| `POST /try/tick` | Runs the background work once: records the finished runs, writes the commit statuses, sends the tracker status changes, scales buildkitd down when idle. Answers `{"finished_runs": 1, "buildkit_scaled_down": false}` |
| `GET /try/requests` | The requests Tenport sent to the fakes, oldest first: `service` (`github` or `clickup`), `method`, `path`, `body`, the `status` the fake answered, and `at`. `?service=github` gives the requests to one fake |
| `PUT /try/github/branches/{branch}` | Pushes the branch to the fake GitHub: `{"sha": "4b825dc642cb6eb9a060e54bf8d69288fbee4904"}`. A slash in the name is written `%2F`: `feat%2F99`. Answers 204 |
| `POST /try/github/pulls/{number}/merge` | Merges the pull request on the fake GitHub with a merge commit: `{"merge_commit_sha": "7d1f0c2b3a4e5f60718293a4b5c6d7e8f9a0b1c2"}`. Answers 204. Tenport sees the merge on the next `pull_request` webhook |

For example, a run that fails: `POST /runs`, then `POST /try/jobs/<name>` with `Failed`, then
`POST /try/tick` gives `finished_runs: 1`, `GET /runs/<name>` gives phase `Failed`, and the table
`events` has a `run.finished` row.

A pull request that is merged:

1. `POST /events` with `task.started` (with `branch` and `base`) and a `check.finished` of the
   `fast` and of the `full` tier at the sha.
2. `PUT /try/github/branches/<branch>` with that sha.
3. `POST /pull-requests` answers 201 with the `number`; the table `events` has `pr.opened`, and
   `GET /try/requests?service=github` has `POST /repos/<repo>/pulls` with status 201.
4. `POST /try/github/pulls/<number>/merge`, then the `pull_request` webhook
   `{"action": "closed", "number": <number>, "pull_request": {"number": <number>}, "repository": {"full_name": "<repo>"}}`,
   signed with the webhook secret, answers 204, and the table `events` has `pr.changed` with
   `state: merged` and `head_in_base: true`.

## A task at the gate

`POST /events` refuses with 400 an event that the fold of the task state cannot read, and the
message names the event and the missing field. A scenario that brings a task to its gate sends
these bodies (each also has `project` and `task`; `sha` is the 40 digits of the head):

| Event | Body |
| --- | --- |
| `task.started` | `{"id": <id>, "at": <time>, "type": "task.started", "project": P, "task": "T-1", "branch": "feat/t-1", "base": "main"}` |
| `check.finished` (green, fast) | `{"type": "check.finished", "sha": SHA, "tier": "fast", "ok": true, "summary": "all 3 check(s) pass"}`; `ok` and `summary` are both needed, or `checks` to write them from |
| `review.finished` | `{"type": "review.finished", "sha": SHA, "items": [], "new_words": [], "findings": []}` |
| `try.written` | `{"type": "try.written", "scenarios": ["one sentence"]}`, or `{"none": true, "reason": "R"}` |
| `note.added` | `{"type": "note.added", "text": "T"}` |

Then `POST /tasks/T-1/gate?project=P` with `{"head": SHA, "clean": true, "full_checks": false}`
answers 200 and writes `gate.passed`. Never send `gate.passed` through `POST /events`: it
answers 400.

## What the try agent can see

- The answer of each call, and the API at `/openapi.json`.
- The side effects: `GET /try/requests` gives each request Tenport sent to GitHub and
  ClickUp.
- A followed stream (`?follow=true`) does not end by itself. Read it with `curl -N --max-time 5`
  and keep the output in a file: without `-N`, a curl that a timeout kills loses the bytes it
  still holds, and the stream looks empty. The log of a run (`GET /runs/{name}/log`) answers
  409 `box-not-started`, because the fake cluster starts no box.
- The database: `/data/tenport.db`, SQLite. Every change is an event in the table `events`,
  and the tables of each topic show the result. `EXPLAIN QUERY PLAN <query>` shows whether a
  query uses an index: `SEARCH ... USING INDEX` does, `SCAN <table>` reads the whole table.
- The logs: JSON lines on stderr, each with its `level` and its text in `fields.message`. A run
  of the server in try mode writes no `WARN` or `ERROR` line by itself. A line written during a
  call has `span.request_id`: the sidecar gives each call the header `x-request-id`, and its
  record has the same `request_id`. The Try sets `RUST_LOG=info,sqlx::query=debug`, so each SQL
  query is a `DEBUG` line of the target `sqlx::query` with `fields.summary` (the start of the
  query), `fields.db.statement` (the whole query when the summary is cut, else empty),
  `rows_returned` and `elapsed_secs`; a query of a call has the `span.request_id` of the call. A
  query over 1 second is a `WARN` line `slow statement: ...`.
