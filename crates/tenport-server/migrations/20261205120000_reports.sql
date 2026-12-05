create table reports (
    id text primary key not null,
    state text not null,
    title text not null,
    why text not null,
    what text not null,
    done text not null,
    evidence text not null,
    labels text not null,
    repository text not null,
    project_id text references projects (id) on delete cascade,
    task_id text,
    tenbox_commit text,
    from_agent integer not null,
    issue_number integer,
    issue_url text,
    reason text,
    filed_at text not null,
    filed_by text not null,
    closed_at text,
    closed_by text
) strict;

create index reports_by_state on reports (state, filed_at, id);
