create table lane_task_after (
    project_id text not null,
    task_id text not null,
    on_project_id text not null,
    on_task_id text not null,
    added_at text not null,
    added_by text not null,
    primary key (project_id, task_id, on_project_id, on_task_id),
    foreign key (project_id, task_id) references lane_tasks (project_id, task_id) on delete cascade,
    foreign key (on_project_id, on_task_id) references lane_tasks (project_id, task_id) on delete cascade
) strict;

create index lane_task_after_by_waited_for on lane_task_after (on_project_id, on_task_id);
