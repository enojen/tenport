# HTTP tests

The tests of `crates/tenport-server/tests/it` call a real server over a real SQLite database,
with no mocks. Only the outside world is fake: GitHub, ClickUp and the cluster. A test knows the
server only through HTTP, the helpers of `client.rs` and the fakes. Each example below is
taken from a test that exists.

## Start the server and make a user

`TestServer::start()` starts the server on a free port with an empty database and its fakes.
`server.add_user(organization, github, role)` makes the organization, the user and a token, and
returns the token. `add_user_with_agent` also adds the agent `personal`, which a run needs.

```rust
let server = TestServer::start().await;
let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
```

A project is made with `project_of(&server, &token)` (in `runs.rs`), which returns its id. The
organization id is `organization_of(&server, &token)`.

`TestServer::start_on(cluster)` starts with a `FakeCluster` that you made.
`start_in_try_mode` also opens the `/try/...` endpoints. `start_with(cluster, limits)` sets
the limits of the server.

## Call an operation

`client.rs` has one function for each operation of `openapi.json`, and its name is the
`operationId` of the operation: `me`, `add_agent`, `record_events`, `read_lane`. The test
`every_operation_of_openapi_json_has_a_helper` fails when an operation has no helper. A helper
takes the server, the token, then the path parts, the query and the body. It returns the
`reqwest::Response`; the test reads the status and the body.

```rust
let response = client::me(&server, &token).await;
assert_eq!(response.status(), StatusCode::OK);
let me: Value = response.json().await.unwrap();
assert_eq!(me["organizations"][0]["role"], "admin");
```

A call with no token is made with `reqwest::get(server.url("/me"))`.

## Read what a call stored

Read it over HTTP, with the operation that shows it. `stored_events.rs` gives
`stored_events(&server, &scope)` for a task: it lists the events of the task and removes
`position`, `id` and `at`, so that a test compares the rest. `stored_events_of_type` keeps one
type.

```rust
let scope = TaskScope { token: &token, project: &project, task: "TEN-1" };
let stored = stored_events(&server, &scope).await;
```

## Drive a fake and read it

Each fake is a field of the `TestServer`, and a test sets it up before the call and reads
it after.

- `server.github` (`FakeGithub`): `install(repo)` lets the app act on a repo; `push_branch`,
  `merge_pull`, `set_check_runs` and `set_statuses` set what GitHub shows; `created_issues()`,
  `created_labels()`, `statuses(sha)` and `pull(number)` give what Tenport wrote.

  ```rust
  server.github.install("enojen/tenport");
  assert_eq!(
      server.github.created_issues(),
      vec![json!({
          "title": "tenbox check loses the output of a failed check",
          "body": body,
          "labels": ["bug", "cli", "agent"]
      })]
  );
  ```

- `server.clickup` (`FakeClickUp`): `add_task(id, task, comments)` and `add_list(id, statuses)`
  set what ClickUp shows; `created()` and `status_changes()` give what Tenport wrote;
  `fail_next(n)` makes the next requests fail.

  ```rust
  assert_eq!(
      server.clickup.status_changes(),
      vec![("86c1abcde".to_owned(), "In Progress".to_owned())]
  );
  ```

- `server.cluster` (`FakeCluster`): a call that starts a run makes a Job there. `jobs()` lists
  them, `set_pod(job, state, log)` sets the pod and its log, and `set_phase`, `fail` and
  `secret(name)` change or read the rest.

  ```rust
  let jobs = server.cluster.jobs();
  assert_eq!(credentials_secret_of(&jobs[0]), format!("agent-{id}"));
  ```

- Every request that Tenport sent to GitHub or ClickUp is kept. In try mode a test reads them
  with `client::list_fake_requests(&server, &token, &[("service", "github")])`.

A fake is only for the outside world. The state of Tenport is never set through a fake.

## The query record

`client::record_queries(&server, call)` runs one call and returns its output with a
`QueryRecord`: the SQL statements that the call ran, and none of the setup or of another call at
the same time. Use it to show how many statements a call needs.

```rust
let (response, record) =
    client::record_queries(&server, client::record_events(&server, &token, &body)).await;
assert_eq!(record.count_of("insert into events"), 4, "{record}");
```

- `count_of(part)` counts the statements that contain `part`.
- `repeats()` lists each statement that ran more than once, with its count.
- `whole_table_reads()` lists each statement that scans a whole table.
- `{record}` prints all of them; put it in the assert message.

## What a test must not do

- Read the tables of the server with SQL (`server.db`). A table is an implementation detail and
  a change of schema would break the test. Read it over HTTP. The query record is the one place
  where SQL shows, because its subject is SQL.
- Depend on a name inside `crates/tenport-server/src` (a private type, a module, a function). A
  test that only needs HTTP and the fakes keeps working when the code moves.
- Compare `position`, `id` or `at` of an event. They change on each run; `stored_events` removes
  them.
- Share a server between tests. Each test starts its own, so that the order of the tests does
  not matter.
- Mock the database or a topic of the server. The fakes stand for the outside only.
