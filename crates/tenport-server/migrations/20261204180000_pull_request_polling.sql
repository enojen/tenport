alter table pull_requests add column head_sha text;
alter table pull_requests add column ci text;
alter table pull_requests add column merge_commit_sha text;
alter table pull_requests add column head_in_base integer;
alter table pull_requests add column mergeable integer;
alter table pull_requests add column mergeable_state text;

create index pull_requests_by_state on pull_requests (state);
