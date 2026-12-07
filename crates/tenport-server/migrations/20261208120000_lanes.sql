create table lanes (
    organization_id text not null references organizations (id) on delete cascade,
    id text not null,
    goal text not null,
    opened_at text not null,
    opened_by text not null,
    primary key (organization_id, id)
) strict;

create table lane_phases (
    organization_id text not null,
    lane_id text not null,
    phase integer not null,
    name text not null,
    done_when text not null,
    state text not null,
    evidence text,
    planned_at text not null,
    started_at text,
    finished_at text,
    primary key (organization_id, lane_id, phase),
    foreign key (organization_id, lane_id) references lanes (organization_id, id) on delete cascade
) strict;

create table lane_tasks (
    project_id text not null references projects (id) on delete cascade,
    task_id text not null,
    organization_id text not null,
    lane_id text not null,
    phase integer not null,
    added_at text not null,
    added_by text not null,
    primary key (project_id, task_id),
    foreign key (organization_id, lane_id, phase) references lane_phases (organization_id, lane_id, phase) on delete cascade
) strict;

create index lane_tasks_by_phase on lane_tasks (organization_id, lane_id, phase);
