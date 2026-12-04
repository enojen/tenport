create table commit_statuses (
    project_id text not null references projects (id) on delete cascade,
    task_id text not null,
    sha text not null,
    context text not null,
    state text not null,
    description text not null,
    event_id text not null,
    primary key (project_id, sha, context)
) strict;
