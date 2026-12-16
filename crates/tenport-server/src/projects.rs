mod model;
mod store;

#[cfg(test)]
mod tests;

use sqlx::{SqliteConnection, SqliteExecutor};

use crate::accounts::{self, AccountsError, OrganizationId, Role, UserId};
use crate::cluster::{Cluster, ClusterError};
use crate::db::Db;
use crate::events::{self, Actor, ApplyError, Event, EventsError, Stamp};
use crate::name::Name;
use crate::tracker::TrackerSettings;

pub use model::{
    Project, ProjectAdded, ProjectId, ProjectSecret, ProjectsEvent, Repo, RepoError, SecretChanged,
    SecretDeleted, SecretState, SecretValue, SecretValueError, TrackerChanged, TrackerDeleted,
    project_secret,
};

#[derive(Debug, thiserror::Error)]
pub enum ProjectsError {
    #[error("only an admin of the organization {organization} adds a project to it")]
    NotAdmin { organization: OrganizationId },
    #[error("only a member of the organization of the project {project} uses it")]
    NotMember { project: ProjectId },
    #[error("only an admin of the organization of the project {project} writes its secrets")]
    NotProjectAdmin { project: ProjectId },
    #[error("the project {project} has no secret {secret}")]
    SecretNotSet {
        project: ProjectId,
        secret: ProjectSecret,
    },
    #[error("the project {project} has no tracker")]
    TrackerNotSet { project: ProjectId },
    #[error(transparent)]
    Cluster(#[from] ClusterError),
    #[error(transparent)]
    Accounts(#[from] AccountsError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot read projects: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(Debug, Clone)]
pub struct NewProject {
    pub organization: OrganizationId,
    pub name: Name,
    pub repo: Repo,
}

pub async fn add(db: &Db, user: &UserId, project: NewProject) -> Result<Project, ProjectsError> {
    require_admin(db, user, &project.organization).await?;
    let added = ProjectAdded {
        id: ProjectId::random(),
        organization: project.organization,
        name: project.name,
        repo: project.repo,
    };
    let event = Event::Projects(ProjectsEvent::ProjectAdded(added.clone()));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(added.into())
}

pub async fn list_of_user(
    db: &Db,
    user: &UserId,
    after: Option<&ProjectId>,
    limit: i64,
) -> Result<Vec<Project>, ProjectsError> {
    Ok(store::list_projects_of_user(db, user, after, limit).await?)
}

pub async fn write_secret(
    db: &Db,
    cluster: &dyn Cluster,
    user: &UserId,
    project: &ProjectId,
    secret: ProjectSecret,
    value: &SecretValue,
) -> Result<SecretState, ProjectsError> {
    require_project_admin(db, user, project).await?;
    cluster
        .write_secret_key(&project_secret(project), secret.name(), value.expose())
        .await?;
    let changed = SecretChanged {
        project: project.clone(),
        secret,
    };
    let event = Event::Projects(ProjectsEvent::SecretChanged(changed));
    events::append(db, Actor::User(user.clone()), event).await?;
    find_secret(db, project, secret)
        .await?
        .ok_or_else(|| ProjectsError::SecretNotSet {
            project: project.clone(),
            secret,
        })
}

pub async fn delete_secret(
    db: &Db,
    cluster: &dyn Cluster,
    user: &UserId,
    project: &ProjectId,
    secret: ProjectSecret,
) -> Result<(), ProjectsError> {
    require_project_admin(db, user, project).await?;
    let in_cluster = cluster
        .delete_secret_key(&project_secret(project), secret.name())
        .await?;
    let recorded = find_secret(db, project, secret).await?.is_some();
    if !in_cluster && !recorded {
        return Err(ProjectsError::SecretNotSet {
            project: project.clone(),
            secret,
        });
    }
    let deleted = SecretDeleted {
        project: project.clone(),
        secret,
    };
    let event = Event::Projects(ProjectsEvent::SecretDeleted(deleted));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(())
}

pub async fn list_secrets(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
) -> Result<Vec<SecretState>, ProjectsError> {
    require_member(db, user, project).await?;
    Ok(store::list_secrets_of_project(db, project).await?)
}

pub async fn write_tracker(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
    tracker: TrackerSettings,
) -> Result<TrackerSettings, ProjectsError> {
    require_project_admin(db, user, project).await?;
    let changed = TrackerChanged {
        project: project.clone(),
        tracker: tracker.clone(),
    };
    let event = Event::Projects(ProjectsEvent::TrackerChanged(changed));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(tracker)
}

pub async fn delete_tracker(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
) -> Result<(), ProjectsError> {
    require_project_admin(db, user, project).await?;
    if find_tracker_of_project(db, project).await?.is_none() {
        return Err(ProjectsError::TrackerNotSet {
            project: project.clone(),
        });
    }
    let deleted = TrackerDeleted {
        project: project.clone(),
    };
    let event = Event::Projects(ProjectsEvent::TrackerDeleted(deleted));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(())
}

pub async fn find_tracker(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
) -> Result<TrackerSettings, ProjectsError> {
    require_member(db, user, project).await?;
    find_tracker_of_project(db, project)
        .await?
        .ok_or_else(|| ProjectsError::TrackerNotSet {
            project: project.clone(),
        })
}

pub async fn find_tracker_of_project(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
) -> Result<Option<TrackerSettings>, sqlx::Error> {
    store::find_tracker(executor, project).await
}

async fn find_secret(
    db: &Db,
    project: &ProjectId,
    secret: ProjectSecret,
) -> Result<Option<SecretState>, ProjectsError> {
    Ok(store::find_secret(db, project, secret).await?)
}

pub(crate) async fn apply(
    conn: &mut SqliteConnection,
    event: &ProjectsEvent,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    match event {
        ProjectsEvent::ProjectAdded(added) => store::insert_project(conn, added, stamp).await?,
        ProjectsEvent::SecretChanged(changed) => store::insert_secret(conn, changed, stamp).await?,
        ProjectsEvent::SecretDeleted(deleted) => {
            store::delete_secret(conn, &deleted.project, deleted.secret).await?
        }
        ProjectsEvent::TrackerChanged(changed) => {
            store::insert_tracker(conn, changed, stamp).await?
        }
        ProjectsEvent::TrackerDeleted(deleted) => {
            store::delete_tracker(conn, &deleted.project).await?
        }
    }
    Ok(())
}

pub async fn list_with_github_tracker_of_repo(
    db: &Db,
    repo: &Repo,
) -> Result<Vec<ProjectId>, ProjectsError> {
    Ok(store::list_ids_with_github_tracker_of_repo(db, repo).await?)
}

pub async fn list_named(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    name: &Name,
) -> Result<Vec<ProjectId>, sqlx::Error> {
    store::list_projects_named(executor, organization, name).await
}

pub async fn find_organization_of_project(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
) -> Result<Option<OrganizationId>, sqlx::Error> {
    store::find_organization_of_project(executor, project).await
}

pub async fn find(db: &Db, project: &ProjectId) -> Result<Option<Project>, ProjectsError> {
    Ok(store::find_project(db, project).await?)
}

pub async fn require_member(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
) -> Result<Project, ProjectsError> {
    let (project, _) = require_project_and_role(db, user, project).await?;
    Ok(project)
}

async fn require_project_and_role(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
) -> Result<(Project, Role), ProjectsError> {
    store::find_project_and_role_of_user(db, project, user)
        .await?
        .ok_or_else(|| ProjectsError::NotMember {
            project: project.clone(),
        })
}

async fn require_project_admin(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
) -> Result<(), ProjectsError> {
    match require_project_and_role(db, user, project).await? {
        (_, Role::Admin) => Ok(()),
        (_, Role::Member) => Err(ProjectsError::NotProjectAdmin {
            project: project.clone(),
        }),
    }
}

async fn require_admin(
    db: &Db,
    user: &UserId,
    organization: &OrganizationId,
) -> Result<(), ProjectsError> {
    let role = accounts::find_role(db, organization, user).await?;
    if role == Some(Role::Admin) {
        Ok(())
    } else {
        Err(ProjectsError::NotAdmin {
            organization: organization.clone(),
        })
    }
}
