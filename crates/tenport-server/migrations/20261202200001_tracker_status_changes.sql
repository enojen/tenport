create table tracker_status_changes (
    project_id text not null references projects (id) on delete cascade,
    task_id text not null,
    status text not null,
    event_id text not null,
    primary key (project_id, task_id)
) strict;
