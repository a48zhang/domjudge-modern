//! Focused checks of prerequisites required by contest submission admission.
use crate::{require, Error};
use axum::{
    extract::{Path, State},
    routing::get,
    Extension, Json, Router,
};
use identity::{AuthContext, Role};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct ConfigReadinessReport {
    ready: bool,
    checks: Vec<ConfigReadinessCheck>,
}
#[derive(Serialize, utoipa::ToSchema)]
struct ConfigReadinessCheck {
    code: &'static str,
    ok: bool,
    detail: String,
}
#[derive(Debug)]
struct Summary {
    scheduled: bool,
    teams: i64,
    assigned: i64,
    problems: i64,
    runnable: i64,
    languages: i64,
}

fn report(s: Summary) -> ConfigReadinessReport {
    let checks = vec![
        ConfigReadinessCheck {
            code: "schedule",
            ok: s.scheduled,
            detail: if s.scheduled {
                "Start and end are set".into()
            } else {
                "Set an enabled start and a later end".into()
            },
        },
        ConfigReadinessCheck {
            code: "team_accounts",
            ok: s.teams > 0 && s.assigned == s.teams,
            detail: format!(
                "{} of {} teams have an enabled team account",
                s.assigned, s.teams
            ),
        },
        ConfigReadinessCheck {
            code: "contest_problems",
            ok: s.problems > 0 && s.runnable == s.problems,
            detail: format!(
                "{} of {} contest problems have an active version with test data",
                s.runnable, s.problems
            ),
        },
        ConfigReadinessCheck {
            code: "submission_languages",
            ok: s.languages > 0,
            detail: format!("{} languages enabled for submissions", s.languages),
        },
    ];
    ConfigReadinessReport {
        ready: checks.iter().all(|c| c.ok),
        checks,
    }
}

#[utoipa::path(get,path="/api/contests/{id}/config-check",tag="contest",params(("id"=Uuid,Path)),responses((status=200,description="Contest configuration readiness",body=ConfigReadinessReport)))]
pub(crate) async fn check(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<ConfigReadinessReport>, Error> {
    require(&auth, &[Role::Admin, Role::Jury])?;
    let (scheduled,teams,assigned,problems,runnable,languages):(bool,i64,i64,i64,i64,i64)=sqlx::query_as(r#"
        SELECT COALESCE(c.start_time_enabled AND c.end_time>c.start_time,false),
               roster.total, roster.configured, catalog.total, catalog.configured,
               (SELECT count(*) FROM languages WHERE allow_submit)
        FROM contests c
        CROSS JOIN LATERAL (
            SELECT count(*) total, count(*) FILTER(WHERE u.enabled AND 'team'=ANY(u.roles)) configured
            FROM teams t LEFT JOIN users u ON u.id=t.user_id WHERE t.contest_id=c.id
        ) roster
        CROSS JOIN LATERAL (
            SELECT count(*) total, count(*) FILTER(WHERE jsonb_array_length(v.testcases)>0) configured
            FROM contest_problems cp JOIN problems p ON p.id=cp.problem_id
            LEFT JOIN problem_versions v ON v.id=p.active_version_id WHERE cp.contest_id=c.id
        ) catalog
        WHERE c.id=$1
    "#).bind(id).fetch_one(&db).await?;
    Ok(Json(report(Summary {
        scheduled,
        teams,
        assigned,
        problems,
        runnable,
        languages,
    })))
}

pub(crate) fn routes() -> Router<PgPool> {
    Router::new().route("/api/contests/{id}/config-check", get(check))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_localizes_missing_config() {
        let r = report(Summary {
            scheduled: true,
            teams: 2,
            assigned: 1,
            problems: 3,
            runnable: 3,
            languages: 1,
        });
        assert!(!r.ready);
        assert_eq!(
            r.checks
                .into_iter()
                .filter(|c| !c.ok)
                .map(|c| c.code)
                .collect::<Vec<_>>(),
            vec!["team_accounts"]
        );
    }
}
