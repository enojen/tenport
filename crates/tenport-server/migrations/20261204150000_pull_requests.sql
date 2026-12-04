create table pull_requests (
    project_id text not null references projects (id) on delete cascade,
    number integer not null,
    task_id text not null,
    url text not null,
    draft integer not null,
    state text not null,
    opened_at text not null,
    opened_by text not null,
    primary key (project_id, number)
) strict;

create index pull_requests_by_task on pull_requests (project_id, task_id, number);
