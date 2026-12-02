create table events_with_position (
    id text primary key not null,
    type text not null,
    subject text not null,
    actor text not null,
    at text not null,
    body text not null,
    position integer not null
) strict;

insert into events_with_position (id, type, subject, actor, at, body, position)
select id, type, subject, actor, at, body, row_number() over (partition by subject order by rowid)
from events
order by rowid;

drop table events;

alter table events_with_position rename to events;

create unique index events_by_subject_position on events (subject, position);
