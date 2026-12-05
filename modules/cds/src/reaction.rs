use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::{feed::Event, Cds, Error};

#[derive(Debug)]
pub struct Recording {
    pub id: Uuid,
    pub lease_epoch: i64,
    pub input_url: String,
}

pub(crate) async fn observe(
    cds: &Cds,
    contest: &str,
    surface: &str,
    event: &Event,
) -> Result<(), Error> {
    if !cds.reactions || surface != "restricted" || event.kind != "judgements" {
        return Ok(());
    }
    let Some(body) = &event.data else {
        return Ok(());
    };
    let Some(submission_id) = body.get("submission_id").and_then(Value::as_str) else {
        return Ok(());
    };
    let Some(verdict) = body.get("judgement_type_id").and_then(Value::as_str) else {
        return Ok(());
    };
    let Some(end) = body
        .get("end_time")
        .and_then(Value::as_str)
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
    else {
        return Ok(());
    };
    let elapsed = Utc::now()
        .signed_duration_since(end.with_timezone(&Utc))
        .num_seconds();
    if !(0..=30).contains(&elapsed) {
        return Ok(());
    }
    sqlx::query("INSERT INTO cds_recordings (id,contest_id,submission_id,input_url)
       SELECT $4,$1,$2,m.url
       FROM cds_entities s JOIN media_assets m ON m.contest_id=s.contest_id AND m.owner_ref=s.body->>'team_id'
       WHERE s.contest_id=$1 AND s.surface='restricted' AND s.kind='submissions' AND s.external_id=$2
       AND m.kind='camera_stream'
       AND ($3='AC' OR EXISTS (SELECT 1 FROM cds_entities j WHERE j.contest_id=$1 AND j.surface='restricted'
          AND j.kind='judgement-types' AND j.external_id=$3 AND j.body->'solved'='true'::jsonb))
       ORDER BY m.id DESC LIMIT 1 ON CONFLICT (contest_id,submission_id) DO NOTHING")
       .bind(contest).bind(submission_id).bind(verdict).bind(Uuid::now_v7()).execute(&cds.db).await?;
    Ok(())
}

impl Cds {
    pub fn with_reactions(mut self) -> Self {
        self.reactions = true;
        self
    }
    pub async fn claim_recording(&self) -> Result<Option<Recording>, Error> {
        let row: Option<(Uuid,i64,String)> = sqlx::query_as("UPDATE cds_recordings
           SET status='running',lease_epoch=lease_epoch+1,lease_until=now()+interval '45 seconds'
           WHERE id=(SELECT id FROM cds_recordings WHERE status='queued' OR (status='running' AND lease_until<=now())
             ORDER BY id FOR UPDATE SKIP LOCKED LIMIT 1)
           RETURNING id,lease_epoch,input_url")
           .fetch_optional(&self.db).await?;
        Ok(row.map(|(id, lease_epoch, input_url)| Recording {
            id,
            lease_epoch,
            input_url,
        }))
    }
    pub async fn record_complete(
        &self,
        job: &Recording,
        playback_url: String,
    ) -> Result<bool, Error> {
        let rows=sqlx::query("WITH done AS (
            UPDATE cds_recordings SET status='complete' WHERE id=$1 AND lease_epoch=$2 AND status='running'
              AND lease_until>now() RETURNING contest_id,submission_id
          )
          INSERT INTO media_assets (id,contest_id,kind,owner_ref,name,url,public)
          SELECT $1,contest_id,'reaction_video',submission_id,'Submission reaction',$3,false FROM done")
          .bind(job.id).bind(job.lease_epoch).bind(playback_url).execute(&self.db).await?.rows_affected();
        Ok(rows == 1)
    }
    pub async fn record_fail(&self, job: &Recording, reason: &'static str) -> Result<(), Error> {
        sqlx::query("UPDATE cds_recordings SET status='failed',failure=$3 WHERE id=$1 AND lease_epoch=$2 AND status='running'")
            .bind(job.id).bind(job.lease_epoch).bind(reason).execute(&self.db).await?;
        Ok(())
    }
    pub async fn recording_epoch(
        &self,
        id: Uuid,
        token: Option<&str>,
    ) -> Result<Option<i64>, Error> {
        if !matches!(
            self.view(token)?,
            crate::View::Admin | crate::View::Analyst | crate::View::Presentation
        ) {
            return Err(Error::Forbidden);
        }
        Ok(sqlx::query_scalar(
            "SELECT lease_epoch FROM cds_recordings WHERE id=$1 AND status='complete'",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await?)
    }
}
