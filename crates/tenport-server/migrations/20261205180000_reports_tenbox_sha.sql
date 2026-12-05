alter table reports rename column tenbox_commit to tenbox_sha;

update events
set body = json_remove(json_set(body, '$.tenbox_sha', json_extract(body, '$.tenbox_commit')), '$.tenbox_commit')
where type = 'report.filed';
