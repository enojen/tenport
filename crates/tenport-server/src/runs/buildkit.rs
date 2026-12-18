use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;

use super::{Runs, RunsError, store};
use crate::cluster::{ClusterError, StatefulSetRef};
use crate::db::Db;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub struct Buildkit {
    pub statefulset: StatefulSetRef,
    pub idle: Duration,
}

impl Runs {
    pub(super) async fn scale_up_buildkit_for_check_run(&self) {
        if let Err(error) = self.scale_buildkit_up_from_0().await {
            tracing::warn!(%error, "cannot scale buildkitd up: the build of the image may fail");
        }
    }

    pub async fn scale_buildkit_to_the_check_runs(
        &self,
        db: &Db,
        now: OffsetDateTime,
    ) -> Result<bool, RunsError> {
        if store::count_unfinished_runs_that_build_an_image(db).await? > 0 {
            self.scale_buildkit_up_from_0().await?;
            return Ok(false);
        }
        if self.buildkit_is_wanted(db, now).await? {
            return Ok(false);
        }
        Ok(self.scale_buildkit_down_to_0().await?)
    }

    async fn buildkit_is_wanted(&self, db: &Db, now: OffsetDateTime) -> Result<bool, RunsError> {
        if store::count_unfinished_check_runs(db).await? > 0 {
            return Ok(true);
        }
        let last_finish = store::find_last_check_run_finish(db).await?;
        Ok(last_finish.is_some_and(|finish| now - finish < self.buildkit.idle))
    }

    async fn scale_buildkit_up_from_0(&self) -> Result<(), ClusterError> {
        let statefulset = &self.buildkit.statefulset;
        if self.cluster.read_scale(statefulset).await? > 0 {
            return Ok(());
        }
        self.cluster.write_scale(statefulset, 1).await
    }

    async fn scale_buildkit_down_to_0(&self) -> Result<bool, ClusterError> {
        let statefulset = &self.buildkit.statefulset;
        if self.cluster.read_scale(statefulset).await? == 0 {
            return Ok(false);
        }
        self.cluster.write_scale(statefulset, 0).await?;
        Ok(true)
    }

    pub async fn scale_buildkit_to_the_check_runs_every(self: Arc<Self>, db: Db, period: Duration) {
        let mut ticks = tokio::time::interval(period);
        loop {
            ticks.tick().await;
            if let Err(error) = self
                .scale_buildkit_to_the_check_runs(&db, OffsetDateTime::now_utc())
                .await
            {
                tracing::warn!(%error, "cannot scale buildkitd to the check runs");
            }
        }
    }
}
