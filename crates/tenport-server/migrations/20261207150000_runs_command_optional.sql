create table run_tokens_kept as select * from run_tokens;
drop table run_tokens;

create table runs_with_optional_command (
    name text primary key,
    project_id text not null references projects (id) on delete cascade,
    task_id text not null,
    kind text not null default 'worker-agent',
    command text,
    class text not null,
    created_at text not null,
    created_by text not null,
    finished_at text,
    phase text,
    reason text,
    exit_code integer,
    oom_kill integer,
    output text,
    agent_id text
) strict;

insert into runs_with_optional_command (
    name, project_id, task_id, command, class, created_at, created_by,
    finished_at, phase, reason, exit_code, oom_kill, output, agent_id
)
select
    name, project_id, task_id, command, class, created_at, created_by,
    finished_at, phase, reason, exit_code, oom_kill, output, agent_id
from runs;

drop table runs;

alter table runs_with_optional_command rename to runs;

create index runs_by_task on runs (project_id, task_id, created_at, name);
create index unfinished_runs_by_created_at on runs (created_at, name) where finished_at is null;

create table run_tokens (
    hash text primary key not null,
    run text not null unique references runs (name) on delete cascade,
    project_id text not null,
    task_id text not null,
    user_id text not null references users (id) on delete cascade,
    created_at text not null,
    created_by text not null
) strict;

insert into run_tokens select * from run_tokens_kept;
drop table run_tokens_kept;
