alter table tasks add column started_at text;
update tasks set started_at = created_at;
