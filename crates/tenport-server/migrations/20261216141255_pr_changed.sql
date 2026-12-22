update events
set type = 'pr.changed', body = json_set(body, '$.type', 'pr.changed')
where type in ('pr.synchronized', 'pr.mergeable_changed');

update events
set type = 'pr.changed', body = json_set(body, '$.type', 'pr.changed', '$.draft', json('false'))
where type = 'pr.ready_for_review';

update events
set type = 'pr.changed', body = json_set(body, '$.type', 'pr.changed', '$.draft', json('true'))
where type = 'pr.converted_to_draft';

update events
set type = 'pr.changed',
    body = json_remove(
        json_set(body, '$.type', 'pr.changed', '$.head_sha', json_extract(body, '$.sha')),
        '$.sha'
    )
where type = 'pr.ci_finished';

update events
set type = 'pr.changed', body = json_set(body, '$.type', 'pr.changed', '$.state', 'merged')
where type = 'pr.merged';

update events
set type = 'pr.changed', body = json_set(body, '$.type', 'pr.changed', '$.state', 'closed')
where type = 'pr.closed';
