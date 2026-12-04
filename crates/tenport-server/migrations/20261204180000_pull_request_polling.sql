alter table pull_requests add column head_sha text;
alter table pull_requests add column ci text;
alter table pull_requests add column merge_commit_sha text;
alter table pull_requests add column head_in_base integer;

create index pull_requests_by_state on pull_requests (state);
