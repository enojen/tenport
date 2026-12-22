# try-sidecar

The Tenbox try agent tries a project with its own tools (`curl`, `jq`). Its calls must still be
recorded, and it must read the project's database. The try sidecar does both, for every project:
it knows nothing of Tenport. On a computer Tenbox starts it next to the project, and on the
cluster it is a container of the `project-runtime` run. The project shares the sidecar's network
and publishes no port, so every call goes through the sidecar.

One static Rust binary on `scratch`.

## Options

| Flag | What it is |
|---|---|
| `--proxy-listen` | The proxy port: every path goes on to the project as it is. A body over 8 MB is a 413, and a project that does not answer in 60 seconds is a 502. Default `0.0.0.0:7700` |
| `--listen` | The sidecar's own port, with only the paths below. Default `0.0.0.0:7701` |
| `--project` | The project's address, such as `127.0.0.1:8080` |
| `--database` | Optional: the project's database as a `sqlx` URL, such as `sqlite:///data/tenport.db` |

`RUST_LOG` sets the log filter.

## The sidecar's own paths

- `GET /records`: `{ records }`, in order. Each record has a `kind`. A `call` is a call through
  the proxy: `method`, `path`, `body`, `status`, `answer` (JSON, or text when it is not JSON).
  A `query` is a `POST /db`: `sql`, and `rows` or `error`. Both have `started_at`, `duration_ms`
  and `scenario`: the scenario started when the call or the query started, null before the first.
  Tenbox takes them and sends them as events of the task.
- `POST /scenario` `{ scenario }`: 204. The records that start after it belong to this scenario,
  until the next `POST /scenario`. With `--database`, it also keeps a copy of the database, for
  `GET /changes`.
- `GET /scenario`: `{ scenario }`, the started scenario, null before the first.
- `POST /db` `{ sql }`: `{ rows }`. The query runs on a new copy of the database (with its `-wal`
  and `-shm` files), so a write changes only the copy. A query with the word `attach` or `vacuum`
  is refused, because it reaches a file that is not the copy. A query is stopped after 5 seconds,
  and one with more than 1000 rows is refused. A wrong, stopped or refused query is a 400
  `{ error }`; a project with no `--database` is a 404.
- `POST /plan` `{ sql }`: `{ rows }`, the rows of `EXPLAIN QUERY PLAN <sql>` on a copy of the
  database. It writes no record. A query may keep its unbound `?`.
- `GET /changes`: `{ tables }`, the rows that changed since the last `POST /scenario`. Each table
  that changed has `table`, `added`, `removed` and `changed` (`before` and `after`). The rows are
  paired by the primary key; a table without one has only `added` and `removed`. Before a scenario
  starts it is a 409 `{ error }`; a project with no `--database` is a 404.

## Code

| File | Does |
|---|---|
| `src/main.rs` | starts the two ports |
| `src/options.rs` | the flags |
| `src/proxy.rs` | passes each call on to the project and records it |
| `src/records.rs` | the records of the calls |
| `src/api.rs` | the sidecar's own paths |
| `src/database.rs` | copies the database, runs a query or a plan on the copy, compares a copy with the database now |
