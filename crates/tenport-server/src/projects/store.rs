use sqlx::{SqliteConnection, SqliteExecutor};

use super::model::{
    Project, ProjectAdded, ProjectId, ProjectSecret, Repo, SecretChanged, SecretState,
    TrackerChanged,
};
use crate::accounts::{OrganizationId, Role, UserId};
use crate::events::Stamp;
use crate::name::Name;
use crate::tasks::TaskId;
use crate::tracker::{ListId, TrackerKind, TrackerSettings, TrackerStatuses};

pub async fn list_ids_with_github_tracker_of_repo(
    executor: impl SqliteExecutor<'_>,
    repo: &Repo,
) -> Result<Vec<ProjectId>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select projects.id as "id: ProjectId" from projects
           join project_trackers on project_trackers.project_id = projects.id
           where projects.repo = ? collate nocase and project_trackers.kind = 'github'"#,
        repo,
    )
    .fetch_all(executor)
    .await
}

pub async fn insert_project(
    conn: &mut SqliteConnection,
    added: &ProjectAdded,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into projects (id, organization_id, name, repo, created_at, created_by)
         values (?, ?, ?, ?, ?, ?)",
        added.id,
        added.organization,
        added.name,
        added.repo,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn list_projects_of_user(
    executor: impl SqliteExecutor<'_>,
    user: &UserId,
    after: Option<&ProjectId>,
    limit: i64,
) -> Result<Vec<Project>, sqlx::Error> {
    sqlx::query_as!(
        Project,
        r#"select projects.id as "id: _", projects.organization_id as "organization: _", projects.name as "name: _",
                  projects.repo as "repo: _"
           from projects join memberships on memberships.organization_id = projects.organization_id
           where memberships.user_id = ?
             and (? is null
                  or (projects.name, projects.id) > (select name, id from projects where id = ?))
           order by projects.name, projects.id
           limit ?"#,
        user,
        after,
        after,
        limit,
    )
    .fetch_all(executor)
    .await
}

pub async fn find_project(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
) -> Result<Option<Project>, sqlx::Error> {
    sqlx::query_as!(
        Project,
        r#"select id as "id: _", organization_id as "organization: _", name as "name: _", repo as "repo: _"
           from projects where id = ?"#,
        project,
    )
    .fetch_optional(executor)
    .await
}

struct ProjectRoleRow {
    id: ProjectId,
    organization: OrganizationId,
    name: Name,
    repo: Repo,
    role: Role,
}

pub async fn find_project_and_role_of_user(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    user: &UserId,
) -> Result<Option<(Project, Role)>, sqlx::Error> {
    let row = sqlx::query_as!(
        ProjectRoleRow,
        r#"select projects.id as "id: _", projects.organization_id as "organization: _", projects.name as "name: _",
                  projects.repo as "repo: _", memberships.role as "role: _"
           from projects join memberships on memberships.organization_id = projects.organization_id
           where projects.id = ? and memberships.user_id = ?"#,
        project,
        user,
    )
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|row| {
        let project = Project {
            id: row.id,
            organization: row.organization,
            name: row.name,
            repo: row.repo,
        };
        (project, row.role)
    }))
}

pub async fn insert_secret(
    conn: &mut SqliteConnection,
    changed: &SecretChanged,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into project_secrets (project_id, secret, changed_at, changed_by)
         values (?, ?, ?, ?)
         on conflict (project_id, secret)
         do update set changed_at = excluded.changed_at, changed_by = excluded.changed_by",
        changed.project,
        changed.secret,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_secret(
    conn: &mut SqliteConnection,
    project: &ProjectId,
    secret: ProjectSecret,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "delete from project_secrets where project_id = ? and secret = ?",
        project,
        secret,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn find_secret(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    secret: ProjectSecret,
) -> Result<Option<SecretState>, sqlx::Error> {
    sqlx::query_as!(
        SecretState,
        r#"select secret as "secret: _", changed_at as "changed: _"
           from project_secrets where project_id = ? and secret = ?"#,
        project,
        secret,
    )
    .fetch_optional(executor)
    .await
}

pub async fn list_secrets_of_project(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
) -> Result<Vec<SecretState>, sqlx::Error> {
    sqlx::query_as!(
        SecretState,
        r#"select secret as "secret: _", changed_at as "changed: _"
           from project_secrets where project_id = ? order by secret"#,
        project,
    )
    .fetch_all(executor)
    .await
}

pub async fn insert_tracker(
    conn: &mut SqliteConnection,
    changed: &TrackerChanged,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    let tracker = &changed.tracker;
    sqlx::query!(
        "insert into project_trackers (project_id, kind, queued_status, in_progress_status,
                                       done_status, list, parent, changed_at, changed_by)
         values (?, ?, ?, ?, ?, ?, ?, ?, ?)
         on conflict (project_id)
         do update set kind = excluded.kind, queued_status = excluded.queued_status,
                       in_progress_status = excluded.in_progress_status,
                       done_status = excluded.done_status, list = excluded.list,
                       parent = excluded.parent, changed_at = excluded.changed_at,
                       changed_by = excluded.changed_by",
        changed.project,
        tracker.kind,
        tracker.statuses.queued,
        tracker.statuses.in_progress,
        tracker.statuses.done,
        tracker.list,
        tracker.parent,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_tracker(
    conn: &mut SqliteConnection,
    project: &ProjectId,
) -> Result<(), sqlx::Error> {
    sqlx::query!("delete from project_trackers where project_id = ?", project)
        .execute(conn)
        .await?;
    Ok(())
}

struct TrackerRow {
    kind: TrackerKind,
    queued: Option<Name>,
    in_progress: Option<Name>,
    done: Option<Name>,
    list: Option<ListId>,
    parent: Option<TaskId>,
}

pub async fn find_tracker(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
) -> Result<Option<TrackerSettings>, sqlx::Error> {
    let row = sqlx::query_as!(
        TrackerRow,
        r#"select kind as "kind: _", queued_status as "queued: _",
                  in_progress_status as "in_progress: _", done_status as "done: _",
                  list as "list: _", parent as "parent: _"
           from project_trackers where project_id = ?"#,
        project,
    )
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|row| TrackerSettings {
        kind: row.kind,
        statuses: TrackerStatuses {
            queued: row.queued,
            in_progress: row.in_progress,
            done: row.done,
        },
        list: row.list,
        parent: row.parent,
    }))
}

pub async fn list_projects_named(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    name: &Name,
) -> Result<Vec<ProjectId>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select id as "id: ProjectId" from projects
           where organization_id = ? and name = ?
           order by id"#,
        organization,
        name,
    )
    .fetch_all(executor)
    .await
}

pub async fn find_organization_of_project(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
) -> Result<Option<OrganizationId>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select organization_id as "organization_id: OrganizationId" from projects where id = ?"#,
        project,
    )
    .fetch_optional(executor)
    .await
}
