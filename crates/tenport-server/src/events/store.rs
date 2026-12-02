use sqlx::{SqliteConnection, SqliteExecutor};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub kind: String,
    pub subject: String,
    pub actor: String,
    pub at: String,
    pub body: String,
}

pub async fn insert_event(conn: &mut SqliteConnection, row: &Row) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "insert into events (id, type, subject, actor, at, body) values (?, ?, ?, ?, ?, ?)
         on conflict (id) do nothing",
        row.id,
        row.kind,
        row.subject,
        row.actor,
        row.at,
        row.body,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_event_by_id(
    executor: impl SqliteExecutor<'_>,
    id: &str,
) -> Result<Option<Row>, sqlx::Error> {
    sqlx::query_as!(
        Row,
        r#"select id, type as "kind", subject, actor, at, body from events where id = ?"#,
        id,
    )
    .fetch_optional(executor)
    .await
}

pub async fn list_events_of_subject(
    executor: impl SqliteExecutor<'_>,
    subject: &str,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<Row>, sqlx::Error> {
    sqlx::query_as!(
        Row,
        r#"select id, type as "kind", subject, actor, at, body from events
           where subject = ? and (? is null or id > ?)
           order by id
           limit ?"#,
        subject,
        after,
        after,
        limit,
    )
    .fetch_all(executor)
    .await
}

#[cfg(test)]
pub async fn count_events(executor: impl SqliteExecutor<'_>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!("select count(*) from events")
        .fetch_one(executor)
        .await
}
