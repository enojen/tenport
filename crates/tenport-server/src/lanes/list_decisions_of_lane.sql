select at as "at!: OffsetDateTime", text as "text!: String",
       phase as "phase?: PhaseNumber", project as "project?: ProjectId",
       task as "task?: TaskId", source as "source!: DecisionSource"
from (
    select events.at, events.id, events.type as source,
           json_extract(events.body, '$.text') as text,
           json_extract(events.body, '$.phase') as phase,
           cast(null as text) as project, cast(null as text) as task
    from events
    where events.subject = ? and events.type = 'lane.decision_made'
    union all
    select events.at, events.id, events.type,
           json_extract(events.body, '$.text'),
           null, lane_tasks.project_id, lane_tasks.task_id
    from lane_tasks
    join events on events.subject = 'task:' || lane_tasks.project_id || '/' || lane_tasks.task_id
    where events.type = 'decision.made'
      and lane_tasks.organization_id = ? and lane_tasks.lane_id = ?
    union all
    select answered.at, answered.id, answered.type,
           'Question: ' || json_extract(opened.body, '$.question')
               || char(10) || 'Answer: ' || json_extract(answered.body, '$.answer'),
           null, lane_tasks.project_id, lane_tasks.task_id
    from lane_tasks
    join events as answered
         on answered.subject = 'task:' || lane_tasks.project_id || '/' || lane_tasks.task_id
    join events as opened on opened.id = json_extract(answered.body, '$.card')
                         and opened.type = 'card.opened'
    where answered.type = 'card.answered'
      and lane_tasks.organization_id = ? and lane_tasks.lane_id = ?
)
where text is not null
order by julianday(at), id
