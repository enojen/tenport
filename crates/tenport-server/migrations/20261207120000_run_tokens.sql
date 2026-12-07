create table run_tokens (
    hash text primary key not null,
    run text not null unique references runs (name) on delete cascade,
    project_id text not null,
    task_id text not null,
    user_id text not null references users (id) on delete cascade,
    created_at text not null,
    created_by text not null
) strict;
