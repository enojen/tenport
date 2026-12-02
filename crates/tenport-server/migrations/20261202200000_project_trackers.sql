create table project_trackers (
    project_id text primary key not null references projects (id) on delete cascade,
    kind text not null,
    queued_status text,
    in_progress_status text,
    done_status text,
    list text,
    parent text,
    changed_at text not null,
    changed_by text not null
) strict;
