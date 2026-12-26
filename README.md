# Tenport

Tenport is the backend of Tenyard. It is one service, written in Rust, that holds all the state:
the users and their organizations, the projects, the lanes and their tasks, the agents, the runs,
the pull requests and the reports. Every change is an event. Tenport writes the event to a log
and updates its tables in the same transaction. Everything else talks to Tenport over HTTP.

Tenport also talks to the outside for the other repositories. It starts the runs on Kubernetes,
writes the tasks in the tracker (ClickUp or GitHub Issues), opens the pull request of a task and
reads its CI from the webhooks of GitHub.

## The four repositories

| Repository | What it is | How it uses Tenport |
|---|---|---|
| `tenport` | The backend, the injector, procs and the try sidecar | |
| `tenbox` | The CLI and the box image in which a coding agent works on one task | Sends the events of each task and lane, reads the state, starts runs, opens the pull request |
| `tenyard` | The cluster: k3s on Hetzner, kept in git and applied by Flux | Runs the images of Tenport and holds their manifests, their Secrets and the run templates |
| `tenface` | The web panel | Shows the state; Tenport is its backend |

## One task, from the side of Tenport

1. A task comes from the tracker. `POST /tasks` writes a new one there, and
   `POST /lanes/{lane}/tasks` writes it and adds it to a phase of a lane.
2. Tenbox sends `task.started` to `POST /events`, with the branch and the base. Tenport sets the
   `in_progress` status of the project's tracker on the task.
3. The worker session records its work as events: `intent.written`, `decision.made`,
   `proof.recorded`, `note.added`, the `check.finished` of the `fast` tier and
   `review.finished`. A session in a box sends them with its run token.
4. `POST /tasks/{task}/gate` checks the events at the pushed HEAD. With no gap, Tenport writes
   `gate.passed`. Else it answers 409 with the gaps.
5. `GET /tasks/{task}/state` folds the events of the task and gives the next step: `worker`,
   `check`, `try`, `pr-worker` or `none`. Tenbox runs that step. For a task that runs on the cluster,
   Tenport starts the run of the next step itself when it stores an event that ends a step
   (`gate.passed`, a `check.finished` of the `full` tier, `try.finished` or `runtime.failed`), and
   writes `step.run_started` or `step.run_failed`. A worker agent that ends before its step is done,
   with no open card, is replaced within a minute, up to three runs in a row; then Tenport writes
   `step.run_failed`. `POST /tasks/{task}/next` starts the step again
   for a chain that stopped.
6. `check`: a run of kind `check-run` runs the `full` tier of the checks at the gate sha. Tenbox
   sends its `check.finished`.
7. `try`: a run of kind `project-runtime` starts the project at that sha with the try sidecar
   next to it. A run of kind `try-agent` then tries the change and records `try.call_made`,
   `try.db_queried`, `try.logs_read`, `try.scenario_finished` and `try.finished`.
8. `pr-worker`: `POST /pull-requests` opens the pull request of the task's branch, or updates
   it. Tenport writes the body from the events of the task and writes `pr.opened`. It also
   writes each `check.finished` to GitHub as the commit status `tenbox/fast` or `tenbox/full`.
9. GitHub calls `POST /github/webhook`. Tenport reads the pull request and its CI, and writes
   `pr.changed` with the fields that changed: the head, the CI, the draft and the mergeable.
10. A person merges the pull request; Tenport never merges. On the webhook Tenport writes
    `pr.changed` with `state` `merged`, then `task.closed`, and sets the `done` status of the
    tracker on the task. For a project with a `github` tracker, the `issues` webhook also
    closes the task of a closed issue.

A lane is one long piece of work: its goal, its phases in order, and its decisions, notes and
handoffs. Tenbox sends the `lane.*` events to `POST /events`, and `GET /lanes/{lane}` gives the
phases with their tasks.

An agent can find a bug or a missing piece of Tenbox or Tenyard. It files a report with
`POST /reports`. A person reads the report, then opens it as an issue in `enojen/tenbox` or
`enojen/tenyard` (`POST /reports/{report}/issue`) or dismisses it.

## The runs

A run is one Kubernetes Job, or a Pod and a Service for a project runtime. Tenport makes it in
the `tenbox` namespace from the templates in `TENPORT_RUN_TEMPLATE`. A run has one of four kinds:

| Kind | What it runs |
|---|---|
| `worker-agent` | One tenbox command in a box, with an agent of the user |
| `check-run` | The `full` tier of the checks of one commit; Tenport scales BuildKit up for it |
| `project-runtime` | The running project of one commit, with its backing services and the try sidecar |
| `try-agent` | The try agent, which tries a project runtime |

The box never sees a real token. It gets a placeholder (`tbxph_...`), and the injector asks
Tenport for the real GitHub token while the run is open (`POST /run-credentials`). A run also
gets a run token (`tbxr_...`) that reaches only its own task. Tenport records the end of each
run as `run.finished`, and scales BuildKit down when it is idle.

## The crates

The repository is one Cargo workspace. Each program has its own image.

| Crate | What it is | Image |
|---|---|---|
| `crates/tenport-server` | The backend, binary `tenport` | `ghcr.io/enojen/tenport-server` |
| `crates/tenport-injector` | The proxy that writes the real token into a request of a box to GitHub | `ghcr.io/enojen/tenport-injector` |
| `crates/tenport-procs` | The sidecar of each box pod: the CPU and memory of each group of processes | `ghcr.io/enojen/tenport-procs` |
| `crates/tenport-try-sidecar` | Stands next to a project runtime: records each call to it and queries its database | `ghcr.io/enojen/tenport-try-sidecar` |
| `crates/tenport-run-credentials` | The request and the answer between the server and the injector | a library |

The root `Dockerfile` and `compose.yaml` build and start the server in try mode, for the try
agent of Tenbox. That image is `ghcr.io/enojen/tenport-try`. The server of the cluster is built
from `crates/tenport-server/Dockerfile`.

## Build, run and test

`rust-toolchain.toml` pins Rust 1.99.1, the same version as the images.

```sh
cargo build --workspace
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
docker compose up --build       # Tenport in try mode on localhost:18080, with fakes
```

`tenport` with no arguments serves the API. `tenport user add --name <name> --github <login>
--organization <organization>` adds a user and prints its token once, as JSON. `tenport token
add --github <login>` gives a user one more token, and `tenport token delete --github <login>`
deletes every token of a user, for a token that leaked.

The SQL is checked at compile time. `CLAUDE.md` says how to make the local database, add a
migration and update `.sqlx/`. The HTTP tests in `crates/tenport-server/tests/it/` start a real
server on a real SQLite, with a fake cluster and no mocks.

## Configuration

The server reads environment variables. `RUST_LOG` sets the log filter.

| Variable | What it is |
|---|---|
| `TENPORT_DATABASE` | The SQLite file. Required |
| `TENPORT_LISTEN` | The address and the port. Default `127.0.0.1:8080` |
| `TENPORT_RUN_TEMPLATE` | The directory of the run templates. Default `/etc/tenport/run-template` |
| `TENPORT_RUN_NAMESPACE` | The namespace of the runs. Default `tenbox` |
| `TENPORT_BOX_IMAGE` | The box image of a run |
| `TENPORT_REGISTRY`, `TENPORT_TRY_SIDECAR_IMAGE` | The registry of the project images and the try sidecar image, for a project runtime |
| `TENPORT_BUILDKIT_NAMESPACE`, `TENPORT_BUILDKIT_STATEFULSET`, `TENPORT_BUILDKIT_IDLE_SECONDS` | BuildKit, and how long it stays up when idle |
| `TENPORT_RUN_CREDENTIAL_KEY_FILE` | The key of the placeholders. Required |
| `TENPORT_INJECTOR_TOKEN_FILE` | The token of the injector. Required |
| `TENPORT_GITHUB_APP_ID`, `TENPORT_GITHUB_APP_KEY_FILE` | The GitHub App. Required |
| `TENPORT_GITHUB_WEBHOOK_SECRET_FILE` | The webhook secret. Without it, `POST /github/webhook` answers 404 |
| `TENPORT_MODE`, `TENPORT_TRY_TOKEN` | `try` starts the try mode, with fakes for the cluster, GitHub and ClickUp |

## The API and its events

`crates/tenport-server/openapi.json` is the API as the server makes it, and `GET /openapi.json`
serves it. Tenbox keeps a copy and checks its events against it. A change only adds: a new
endpoint, a new event type or a new optional field. `GET /tasks/{task}/events?follow=true` sends
the events of a task as an SSE stream.

## More

- `CLAUDE.md`: the layout of the code and the rules for a change.
- `docs/tests.md`: how to write an HTTP test and drive the fakes.
- `docs/try.md`: the try mode and its fakes.
- `docs/capabilities.md`: what Tenport must do, and the history of its decisions.
- The READMEs of the injector, procs and the try sidecar, in their crates.

## License

FSL 1.1 with Apache 2.0 as the future license. See `LICENSE`.
