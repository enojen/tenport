# Try

The Tenbox try agent tries a change of Tenport on a running server. Tenbox builds the image from
the root `Dockerfile` and starts it with the root `compose.yaml`. Both are only for Try: the
server of Tenyard is built from `crates/tenport-server/Dockerfile`.

## The try mode

With `TENPORT_MODE=try` the server:

- sends the runs to a fake cluster, not to Kubernetes: a run is made, but no job runs; the
  run template is the one of the HTTP tests (`crates/tenport-server/tests/run-template`);
- adds the try user at the start, an admin of the organization `Try`, with the token of
  `TENPORT_TRY_TOKEN`;
- answers the Try paths below; without try mode they answer 404.

Every other setting points to a fake file in the image (`/etc/tenport/try/`). The GitHub App key
is a new key that GitHub does not know, so every call to GitHub fails: the flows of pull requests,
commit statuses and the tracker cannot be tried yet.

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
tick, as it does every minute on Kubernetes.

| Path | What it does |
| --- | --- |
| `POST /try/jobs/{name}` | Ends the job of the run `{name}`: `{"phase": "Succeeded"}`, or `{"phase": "Failed", "reason": "DeadlineExceeded"}`. Answers 204 |
| `POST /try/tick` | Runs the background work once: records the finished runs, writes the commit statuses, sends the tracker status changes, scales buildkitd down when idle. Answers `{"finished_runs": 1, "buildkit_scaled_down": false}` |

For example, a run that fails: `POST /runs`, then `POST /try/jobs/<name>` with `Failed`, then
`POST /try/tick` gives `finished_runs: 1`, `GET /runs/<name>` gives phase `Failed`, and the table
`events` has a `run.finished` row.

## What the try agent can see

- The answer of each call, and the API at `/openapi.json`.
- The database: `/data/tenport.db`, SQLite. Every change is an event in the table `events`,
  and the tables of each topic show the result.
- The logs: JSON lines on stderr. A run of the server in try mode writes no `WARN` or `ERROR`
  line by itself.
