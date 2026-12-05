//! Contest-owned projection cache. Source snapshot and delta computation are external.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Audience {
    Public,
    Jury,
}

impl Audience {
    fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Jury => "jury",
        }
    }
    fn from_db(value: &str) -> Self {
        if value == "public" {
            Self::Public
        } else {
            Self::Jury
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Scope {
    pub audience: Audience,
    pub category: Option<Uuid>,
}

/// Record interest once at stream entry; reconnect extends the same shared scope.
pub async fn register_demand(
    pool: &PgPool,
    contest: Uuid,
    scope: Scope,
) -> Result<bool, sqlx::Error> {
    let Some(category) = scope.category else {
        return Ok(true);
    };
    sqlx::query_scalar(
        "INSERT INTO scoreboard_projection_demands AS d (contest_id, audience, category_id, expires_at)
         SELECT t.contest_id, $2, t.id, statement_timestamp() + interval '80 seconds'
         FROM team_categories t WHERE t.contest_id = $1 AND t.id = $3
         ON CONFLICT (contest_id, audience, category_id)
         DO UPDATE SET expires_at = greatest(d.expires_at, EXCLUDED.expires_at)
         RETURNING true",
    ).bind(contest).bind(scope.audience.as_str()).bind(category)
        .fetch_optional(pool).await.map(|row| row.unwrap_or(false))
}

/// Interest for the already authorized team, refreshed at stream entry only.
pub async fn register_team_demand(
    pool: &PgPool,
    contest: Uuid,
    team_id: Uuid,
    category: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO scoreboard_projection_team_demands AS d (contest_id,category_scope,team_id,generation,expires_at)
         SELECT t.contest_id,COALESCE($4::uuid::text,''),t.id,$3,statement_timestamp()+interval '80 seconds'
         FROM teams t WHERE t.contest_id=$1 AND t.id=$2
           AND ($4 IS NULL OR EXISTS (SELECT 1 FROM team_categories c WHERE c.id=$4 AND c.contest_id=$1))
         ON CONFLICT (contest_id,category_scope,team_id) DO UPDATE SET
           generation=CASE WHEN d.expires_at<=statement_timestamp() THEN EXCLUDED.generation ELSE d.generation END,
           expires_at=greatest(d.expires_at,EXCLUDED.expires_at)
         RETURNING true",
    )
    .bind(contest)
    .bind(team_id)
    .bind(Uuid::now_v7())
    .bind(category)
    .fetch_optional(pool)
    .await
    .map(|row| row.unwrap_or(false))
}

#[derive(Clone, Copy, Debug)]
pub struct Lease {
    pub contest_id: Uuid,
    pub token: Uuid,
}

#[derive(Debug, Serialize)]
pub struct ScopedProposedHead {
    #[serde(flatten)]
    pub scope: Scope,
    pub expected_base: Option<String>,
    pub hash: String,
    pub head: Value,
    pub patch: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProposedTeamBaseline {
    pub expected_base: Option<String>,
    pub hash: String,
    pub head: Value,
    pub patch: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProposedTeamOverlay {
    pub team_id: Uuid,
    pub generation: Uuid,
    pub hash: String,
    pub descriptor: Value,
}

#[derive(Serialize)]
pub struct TeamPublication {
    pub category: Option<Uuid>,
    /// Present even when the baseline body is unchanged so overlays can be paired with it.
    pub baseline: ProposedTeamBaseline,
    pub overlays: Vec<ProposedTeamOverlay>,
}

#[derive(Debug, PartialEq)]
pub struct StoredTeamOverlay {
    pub baseline_hash: String,
    pub hash: String,
    pub descriptor: Value,
}

#[derive(Debug, PartialEq)]
pub struct TeamReplay {
    pub hash: String,
    pub patches: Option<Vec<String>>,
    /// Absent for a closed baseline; an open baseline is returned only with a paired overlay.
    pub overlay: Option<StoredTeamOverlay>,
}

#[derive(Debug, PartialEq)]
pub enum Replay {
    Missing,
    Current {
        hash: String,
        /// None requests reset; Some(empty) means already current.
        patches: Option<Vec<String>>,
    },
}

/// Fresh hints coalesce for 250 ms after publication. Clock transitions and the
/// independent 15-second convergence deadline can still wake the shared lease.
pub async fn claim(
    pool: &PgPool,
    contest: Uuid,
    hint: Option<Uuid>,
) -> Result<Option<Lease>, sqlx::Error> {
    let token = Uuid::now_v7();
    let claimed = sqlx::query_scalar::<_, Uuid>(
        "WITH missing_scope AS MATERIALIZED (
           SELECT EXISTS (
             SELECT 1 FROM scoreboard_projection_demands d
             WHERE d.contest_id = $1 AND d.expires_at > statement_timestamp()
             AND NOT EXISTS (
               SELECT 1 FROM scoreboard_projection_heads h
               WHERE h.contest_id = d.contest_id AND h.audience = d.audience
                 AND h.category_scope = d.category_id::text
             )
           ) OR EXISTS (
             SELECT 1 FROM scoreboard_projection_team_demands d
             LEFT JOIN scoreboard_projection_heads h
               ON h.contest_id=d.contest_id AND h.audience='team' AND h.category_scope=d.category_scope
             LEFT JOIN scoreboard_projection_team_overlays o
               ON o.contest_id=d.contest_id AND o.category_scope=d.category_scope AND o.team_id=d.team_id
             WHERE d.contest_id=$1 AND d.expires_at>statement_timestamp()
               AND (h.hash IS NULL OR (h.head<>'null'::jsonb AND (o.baseline_hash IS DISTINCT FROM h.hash OR o.generation IS DISTINCT FROM d.generation)))
           ) AS found
         )
         INSERT INTO scoreboard_projection_leases AS lease (contest_id, token, lease_until)
         SELECT $1, $2, statement_timestamp() + interval '5 seconds'
         WHERE NOT EXISTS (
           SELECT 1 FROM scoreboard_projection_leases l WHERE l.contest_id = $1
             AND (l.lease_until > statement_timestamp() OR
                  (l.reconciled_at > statement_timestamp() - interval '15 seconds'
                   AND (l.reconciled_at > statement_timestamp() - interval '250 milliseconds'
                        OR (($3 IS NULL OR $3 <= l.hint) AND NOT (SELECT found FROM missing_scope)))
                   AND (l.next_clock_at IS NULL OR l.next_clock_at > statement_timestamp())))
         )
         ON CONFLICT (contest_id) DO UPDATE SET token = EXCLUDED.token,
             lease_until = clock_timestamp() + interval '5 seconds'
         WHERE lease.lease_until <= clock_timestamp()
           AND (lease.reconciled_at IS NULL
                OR (lease.reconciled_at <= clock_timestamp() - interval '250 milliseconds'
                    AND (($3 IS NOT NULL AND (lease.hint IS NULL OR $3 > lease.hint))
                         OR (SELECT found FROM missing_scope)))
                OR lease.next_clock_at <= clock_timestamp()
                OR lease.reconciled_at <= clock_timestamp() - interval '15 seconds')
         RETURNING token",
    )
    .bind(contest)
    .bind(token)
    .bind(hint)
    .fetch_optional(pool)
    .await?;
    Ok(claimed.map(|token| Lease {
        contest_id: contest,
        token,
    }))
}

#[derive(Debug)]
pub struct StoredHead {
    pub hash: String,
    pub head: Value,
}

/// One read of both unfiltered audiences and actively demanded category scopes.
pub async fn scoped_heads_for_lease(
    pool: &PgPool,
    lease: &Lease,
) -> Result<Vec<(Scope, Option<StoredHead>)>, sqlx::Error> {
    let rows: Vec<(String, Option<Uuid>, Option<String>, Option<Value>)> = sqlx::query_as(
        "WITH requested AS (
           SELECT * FROM (VALUES ('public',NULL::uuid), ('jury',NULL::uuid)) x(audience,category_id)
           UNION ALL
           SELECT audience,category_id FROM scoreboard_projection_demands
           WHERE contest_id=$1 AND expires_at > statement_timestamp()
         )
         SELECT d.audience,d.category_id,h.hash,h.head
         FROM scoreboard_projection_leases l CROSS JOIN requested d
         LEFT JOIN scoreboard_projection_heads h ON h.contest_id=l.contest_id
           AND h.audience=d.audience AND h.category_scope=COALESCE(d.category_id::text,'')
         WHERE l.contest_id=$1 AND l.token=$2 AND l.lease_until>statement_timestamp()
         ORDER BY d.audience,d.category_id NULLS FIRST",
    )
    .bind(lease.contest_id)
    .bind(lease.token)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(audience, category, hash, head)| {
            let audience = Audience::from_db(&audience);
            (
                Scope { audience, category },
                hash.zip(head).map(|(hash, head)| StoredHead { hash, head }),
            )
        })
        .collect())
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct TeamDemand {
    pub team_id: Uuid,
    pub generation: Uuid,
}

pub struct TeamInputs {
    pub category: Option<Uuid>,
    pub baseline: Option<StoredHead>,
    pub teams: Vec<TeamDemand>,
}

/// Active team cohorts and their previous baselines, without private descriptors.
pub async fn team_inputs_for_lease(
    pool: &PgPool,
    lease: &Lease,
) -> Result<Option<Vec<TeamInputs>>, sqlx::Error> {
    type Row = (
        Option<Uuid>,
        Option<String>,
        Option<Value>,
        Option<sqlx::types::Json<Vec<TeamDemand>>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "WITH wanted AS (
           SELECT d.category_scope,d.category_id,
             jsonb_agg(jsonb_build_object('team_id',d.team_id,'generation',d.generation) ORDER BY d.team_id) AS teams
           FROM scoreboard_projection_team_demands d
           WHERE d.contest_id=$1 AND d.expires_at>statement_timestamp()
           GROUP BY d.category_scope,d.category_id
         )
         SELECT d.category_id,h.hash,h.head,d.teams
         FROM scoreboard_projection_leases l
         LEFT JOIN wanted d ON true
         LEFT JOIN scoreboard_projection_heads h
           ON h.contest_id=l.contest_id AND h.audience='team' AND h.category_scope=d.category_scope
         WHERE l.contest_id=$1 AND l.token=$2 AND l.lease_until>statement_timestamp()
         ORDER BY d.category_scope",
    )
    .bind(lease.contest_id)
    .bind(lease.token)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        rows.into_iter()
            .filter_map(|(category, hash, head, teams)| {
                Some(TeamInputs {
                    category,
                    baseline: hash.zip(head).map(|(hash, head)| StoredHead { hash, head }),
                    teams: teams?.0,
                })
            })
            .collect(),
    ))
}

/// Acknowledge the exact reconciliation and replace only changed heads. A
/// false result means the lease expired/replaced or the proposal base is stale.
#[cfg(test)]
pub async fn publish_scoped(
    pool: &PgPool,
    lease: &Lease,
    hint: Option<Uuid>,
    next_clock_at: Option<DateTime<Utc>>,
    values: &[ScopedProposedHead],
) -> Result<bool, sqlx::Error> {
    publish_with_team(pool, lease, hint, next_clock_at, values, &[]).await
}

pub async fn publish_with_team(
    pool: &PgPool,
    lease: &Lease,
    hint: Option<Uuid>,
    next_clock_at: Option<DateTime<Utc>>,
    values: &[ScopedProposedHead],
    team: &[TeamPublication],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "WITH requested AS MATERIALIZED (
           SELECT audience,category_id::text category_scope FROM scoreboard_projection_demands
           WHERE contest_id=$1 AND expires_at > statement_timestamp()
         ), requested_teams AS MATERIALIZED (
           SELECT category_scope,team_id,generation FROM scoreboard_projection_team_demands
           WHERE contest_id=$1 AND expires_at>statement_timestamp()
         ), team_proposal AS MATERIALIZED (
           SELECT COALESCE(g.category::text,'') AS category_scope,b.expected_base,b.hash,
             COALESCE(b.head,'null'::jsonb) head,b.patch,g.overlays
           FROM jsonb_to_recordset($6::jsonb) AS g(category uuid,baseline jsonb,overlays jsonb)
           CROSS JOIN LATERAL jsonb_to_record(g.baseline) AS b(expected_base text,hash text,head jsonb,patch text)
           WHERE EXISTS (SELECT 1 FROM requested_teams t WHERE t.category_scope=COALESCE(g.category::text,''))
         ), proposal AS MATERIALIZED (
           SELECT x.audience,COALESCE(x.category::text,'') category_scope,x.expected_base,x.hash,COALESCE(x.head,'null'::jsonb) AS head,x.patch
           FROM jsonb_to_recordset($4::jsonb)
             AS x(audience text, category uuid, expected_base text, hash text, head jsonb, patch text)
           WHERE x.category IS NULL OR EXISTS (
             SELECT 1 FROM requested d WHERE d.audience=x.audience AND d.category_scope=x.category::text
           )
           UNION ALL
           SELECT 'team',b.category_scope,b.expected_base,b.hash,b.head,b.patch FROM team_proposal b
         ), fenced AS (
           UPDATE scoreboard_projection_leases SET lease_until = clock_timestamp(),
             reconciled_at = clock_timestamp(), hint = greatest(hint, $3), next_clock_at = $5
           WHERE contest_id = $1 AND token = $2 AND lease_until > clock_timestamp()
             AND NOT EXISTS (
               SELECT 1 FROM proposal p LEFT JOIN scoreboard_projection_heads h
                 ON h.contest_id = $1 AND h.audience = p.audience AND h.category_scope=p.category_scope
               WHERE h.hash IS DISTINCT FROM p.expected_base
             )
           RETURNING contest_id
         ), changed AS (
           INSERT INTO scoreboard_projection_heads AS h (contest_id, audience, category_scope, revision, hash, head)
           SELECT f.contest_id, p.audience, p.category_scope, 1, p.hash, p.head
           FROM fenced f CROSS JOIN proposal p WHERE p.hash IS DISTINCT FROM p.expected_base
           ON CONFLICT (contest_id, audience, category_scope) DO UPDATE
             SET revision = h.revision + 1, hash = EXCLUDED.hash, head = EXCLUDED.head
           RETURNING audience, category_scope, revision
         ), kept AS (
           INSERT INTO scoreboard_projection_patches
             (contest_id, audience, category_scope, revision, base_hash, wire, published_at)
           SELECT f.contest_id, c.audience, c.category_scope, c.revision, p.expected_base, p.patch, clock_timestamp()
           FROM fenced f CROSS JOIN changed c JOIN proposal p USING (audience,category_scope)
           WHERE p.expected_base IS NOT NULL AND octet_length(p.patch) <= 65536
         ), overlays AS (
           INSERT INTO scoreboard_projection_team_overlays AS o
             (contest_id,category_scope,team_id,generation,baseline_hash,hash,descriptor)
           SELECT f.contest_id,b.category_scope,p.team_id,p.generation,b.hash,p.hash,COALESCE(p.descriptor,'null'::jsonb)
           FROM fenced f CROSS JOIN team_proposal b
           CROSS JOIN LATERAL jsonb_to_recordset(b.overlays) AS p(team_id uuid,generation uuid,hash text,descriptor jsonb)
           JOIN requested_teams d ON d.category_scope=b.category_scope AND d.team_id=p.team_id AND d.generation=p.generation
           WHERE b.head<>'null'::jsonb
           ON CONFLICT (contest_id,category_scope,team_id) DO UPDATE SET
             generation=EXCLUDED.generation,baseline_hash=EXCLUDED.baseline_hash,hash=EXCLUDED.hash,
             descriptor=CASE WHEN o.hash IS DISTINCT FROM EXCLUDED.hash THEN EXCLUDED.descriptor ELSE o.descriptor END
           WHERE (o.generation,o.baseline_hash,o.hash) IS DISTINCT FROM (EXCLUDED.generation,EXCLUDED.baseline_hash,EXCLUDED.hash)
         ), closed_overlays AS (
           DELETE FROM scoreboard_projection_team_overlays o USING fenced f, team_proposal b, requested_teams d
           WHERE b.head='null'::jsonb AND o.contest_id=f.contest_id
             AND o.category_scope=b.category_scope AND d.category_scope=b.category_scope AND o.team_id=d.team_id
         ), cleanup AS (
           DELETE FROM scoreboard_projection_patches p USING fenced f
           WHERE p.contest_id = f.contest_id
             AND (CASE WHEN p.audience='team' THEN EXISTS (
               SELECT 1 FROM requested_teams d WHERE d.category_scope=p.category_scope
             ) ELSE p.category_scope='' OR EXISTS (
               SELECT 1 FROM requested d WHERE d.audience=p.audience AND d.category_scope=p.category_scope
             ) END)
             AND (p.published_at <= clock_timestamp() - interval '120 seconds' OR EXISTS (
               SELECT 1 FROM changed c WHERE c.audience=p.audience AND c.category_scope=p.category_scope
                 AND p.revision <= c.revision - 32
             ))
         ), expired_heads AS (
           DELETE FROM scoreboard_projection_heads h USING fenced f
           WHERE h.contest_id=f.contest_id AND (
             CASE WHEN h.audience='team' THEN NOT EXISTS (
               SELECT 1 FROM requested_teams d WHERE d.category_scope=h.category_scope
             ) ELSE h.category_scope<>'' AND NOT EXISTS (
               SELECT 1 FROM requested d WHERE d.audience=h.audience AND d.category_scope=h.category_scope
             ) END
           )
         ), expired_team_demands AS (
           DELETE FROM scoreboard_projection_team_demands d USING fenced f
           WHERE d.contest_id=f.contest_id AND d.expires_at<=statement_timestamp()
         ), expired_demands AS (
           DELETE FROM scoreboard_projection_demands d USING fenced f
           WHERE d.contest_id = f.contest_id AND d.expires_at <= statement_timestamp()
         ) SELECT EXISTS (SELECT 1 FROM fenced)",
    )
    .bind(lease.contest_id)
    .bind(lease.token)
    .bind(hint)
    .bind(serde_json::to_value(values).expect("projection proposal serialization"))
    .bind(next_clock_at)
    .bind(serde_json::to_value(team).expect("team projection serialization"))
    .fetch_one(pool)
    .await
}

/// Head versions and their replay history are read in one MVCC snapshot. A gap (due
/// to a reset, oversized patch or expiration) requires a full board reload.
pub async fn load_scoped(
    pool: &PgPool,
    contest: Uuid,
    scope: Scope,
    known_base: Option<&str>,
) -> Result<Replay, sqlx::Error> {
    let row: Option<(String, Option<Vec<String>>)> = sqlx::query_as(
        "SELECT h.hash, CASE WHEN h.hash = $3 THEN ARRAY[]::text[]
           ELSE (SELECT CASE WHEN count(*) = h.revision - b.revision + 1
                     THEN array_agg(p.wire ORDER BY p.revision) END
                 FROM scoreboard_projection_patches p WHERE p.contest_id = h.contest_id
                   AND p.audience = h.audience AND p.category_scope=h.category_scope
                   AND p.revision BETWEEN b.revision AND h.revision
                   AND p.published_at > statement_timestamp() - interval '120 seconds')
           END
         FROM scoreboard_projection_heads h
         LEFT JOIN LATERAL (
           SELECT max(revision) AS revision FROM scoreboard_projection_patches
           WHERE contest_id = h.contest_id AND audience = h.audience AND category_scope=h.category_scope AND base_hash = $3
             AND published_at > statement_timestamp() - interval '120 seconds'
         ) b ON true
         WHERE h.contest_id = $1 AND h.audience = $2 AND h.category_scope=COALESCE($4::uuid::text,'')
           AND ($4 IS NULL OR EXISTS (
             SELECT 1 FROM scoreboard_projection_demands d WHERE d.contest_id=h.contest_id
               AND d.audience=h.audience AND d.category_id=$4 AND d.expires_at>statement_timestamp()
           ))",
    )
    .bind(contest)
    .bind(scope.audience.as_str())
    .bind(known_base)
    .bind(scope.category)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        None => Replay::Missing,
        Some((hash, patches)) => Replay::Current { hash, patches },
    })
}

/// Read a Team's baseline replay and current own descriptor in one MVCC snapshot.
pub async fn load_team(
    pool: &PgPool,
    contest: Uuid,
    team_id: Uuid,
    category: Option<Uuid>,
    known_base: Option<&str>,
) -> Result<Option<TeamReplay>, sqlx::Error> {
    type Row = (
        String,
        Option<Vec<String>>,
        Option<String>,
        Option<String>,
        Option<Value>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT h.hash,CASE WHEN h.hash=$3 THEN ARRAY[]::text[]
           ELSE (SELECT CASE WHEN count(*)=h.revision-b.revision+1
                     THEN array_agg(p.wire ORDER BY p.revision) END
                 FROM scoreboard_projection_patches p
                 WHERE p.contest_id=h.contest_id AND p.audience=h.audience AND p.category_scope=h.category_scope
                   AND p.revision BETWEEN b.revision AND h.revision
                   AND p.published_at>statement_timestamp()-interval '120 seconds') END,
           o.baseline_hash,o.hash,o.descriptor
         FROM scoreboard_projection_heads h
         JOIN scoreboard_projection_team_demands d ON d.contest_id=h.contest_id
           AND d.category_scope=h.category_scope AND d.team_id=$4 AND d.expires_at>statement_timestamp()
         LEFT JOIN scoreboard_projection_team_overlays o
           ON o.contest_id=d.contest_id AND o.category_scope=d.category_scope AND o.team_id=d.team_id AND o.baseline_hash=h.hash
           AND o.generation=d.generation AND h.head<>'null'::jsonb
         LEFT JOIN LATERAL (
           SELECT max(revision) revision FROM scoreboard_projection_patches
           WHERE contest_id=h.contest_id AND audience=h.audience AND category_scope=h.category_scope AND base_hash=$3
             AND published_at>statement_timestamp()-interval '120 seconds'
         ) b ON true
         WHERE h.contest_id=$1 AND h.audience=$2 AND h.category_scope=COALESCE($5::uuid::text,'')
           AND (h.head='null'::jsonb OR o.team_id IS NOT NULL)",
    )
    .bind(contest)
    .bind("team")
    .bind(known_base)
    .bind(team_id)
    .bind(category)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(
        |(hash, patches, baseline_hash, own_hash, descriptor)| TeamReplay {
            hash,
            patches,
            overlay: baseline_hash.zip(own_hash).zip(descriptor).map(
                |((baseline_hash, hash), descriptor)| StoredTeamOverlay {
                    baseline_hash,
                    hash,
                    descriptor,
                },
            ),
        },
    ))
}

#[cfg(test)]
mod tests;
