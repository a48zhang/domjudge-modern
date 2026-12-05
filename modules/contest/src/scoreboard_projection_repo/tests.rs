use super::{
    claim, load_scoped, publish_scoped as publish, scoped_heads_for_lease, Audience, Replay, Scope,
    ScopedProposedHead,
};
use chrono::Utc;
use futures_util::future::join_all;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

fn proposal(
    audience: Audience,
    base: Option<&str>,
    hash: &str,
    patch: Option<String>,
) -> ScopedProposedHead {
    ScopedProposedHead {
        scope: unfiltered(audience),
        expected_base: base.map(str::to_owned),
        hash: hash.to_owned(),
        head: json!({"head": hash}),
        patch,
    }
}

fn unfiltered(audience: Audience) -> Scope {
    Scope {
        audience,
        category: None,
    }
}

async fn load(
    db: &PgPool,
    contest: Uuid,
    audience: Audience,
    base: Option<&str>,
) -> Result<Replay, sqlx::Error> {
    load_scoped(db, contest, unfiltered(audience), base).await
}

async fn set_reconciled_at(db: &PgPool, contest: Uuid, offset_ms: i32) {
    sqlx::query("UPDATE scoreboard_projection_leases
        SET reconciled_at = clock_timestamp() + $2::integer * interval '1 millisecond' WHERE contest_id = $1")
        .bind(contest).bind(offset_ms).execute(db).await.unwrap();
}

#[tokio::test]
#[ignore = "requires migrated disposable PostgreSQL (DJ_CONTEST_TEST_DATABASE_URL)"]
async fn projection_lease_audience_and_replay() {
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO contests(id, external_id, name) VALUES($1,$2,'Projection fixture')")
        .bind(id)
        .bind(id.to_string())
        .execute(&db)
        .await
        .unwrap();

    let hint = Uuid::now_v7();
    let (first, second) = tokio::join!(claim(&db, id, Some(hint)), claim(&db, id, Some(hint)));
    let stale = match (first.unwrap(), second.unwrap()) {
        (Some(won), None) | (None, Some(won)) => won,
        other => panic!("expected exactly one lease, got {other:?}"),
    };
    sqlx::query("UPDATE scoreboard_projection_leases SET lease_until = now() - interval '1 second' WHERE contest_id = $1")
        .bind(id).execute(&db).await.unwrap();
    assert!(!publish(&db, &stale, Some(hint), None, &[]).await.unwrap());
    let lease = claim(&db, id, Some(hint)).await.unwrap().unwrap();
    assert_ne!(stale.token, lease.token);
    assert!(!publish(&db, &stale, Some(hint), None, &[]).await.unwrap());
    assert!(publish(
        &db,
        &lease,
        Some(hint),
        Some(Utc::now()),
        &[
            proposal(Audience::Public, None, "p0", None),
            proposal(Audience::Jury, None, "j0", None),
        ]
    )
    .await
    .unwrap());
    // A due clock edge bypasses even a pinned closed hint window.
    set_reconciled_at(&db, id, 60_000).await;
    let lease = claim(&db, id, Some(hint)).await.unwrap().unwrap();
    let heads = scoped_heads_for_lease(&db, &lease).await.unwrap();
    assert_eq!(heads.len(), 2);
    assert!(heads
        .iter()
        .any(|(scope, h)| scope.audience == Audience::Jury
            && h.as_ref().is_some_and(|h| h.head == json!({"head":"j0"}))));
    assert!(publish(
        &db,
        &lease,
        Some(hint),
        None,
        &[
            proposal(
                Audience::Public,
                Some("p0"),
                "p1",
                Some("public delta".into())
            ),
            proposal(Audience::Jury, Some("j0"), "j1", Some("jury delta".into())),
        ]
    )
    .await
    .unwrap());
    assert!(claim(&db, id, Some(hint)).await.unwrap().is_none());
    assert!(claim(&db, id, Some(Uuid::nil())).await.unwrap().is_none());
    let newer = Uuid::now_v7();
    // Warm the contenders before measuring the real, closed 250 ms hint window.
    join_all((0..8).map(|_| claim(&db, id, Some(hint))))
        .await
        .into_iter()
        .for_each(|attempt| assert!(attempt.unwrap().is_none()));
    set_reconciled_at(&db, id, 0).await;
    let closed = join_all((0..8).map(|_| claim(&db, id, Some(newer)))).await;
    assert!(closed.into_iter().all(|attempt| attempt.unwrap().is_none()));

    set_reconciled_at(&db, id, -251).await;
    let ready = join_all((0..8).map(|_| claim(&db, id, Some(newer)))).await;
    let mut winners = ready.into_iter().filter_map(Result::unwrap);
    let lease = winners
        .next()
        .expect("the outstanding hint becomes eligible");
    assert!(winners.next().is_none(), "one shared recomputation");
    assert!(publish(&db, &lease, Some(newer), None, &[]).await.unwrap());

    // No newer UUID is needed for the independent reconciliation deadline.
    set_reconciled_at(&db, id, -16_000).await;
    let lease = claim(&db, id, Some(hint)).await.unwrap().unwrap();
    assert!(publish(
        &db,
        &lease,
        Some(hint),
        None,
        &[proposal(
            Audience::Jury,
            Some("j1"),
            "j1",
            Some("ignored unchanged delta".into())
        ),]
    )
    .await
    .unwrap());
    assert_eq!(
        load(&db, id, Audience::Jury, Some("j0")).await.unwrap(),
        Replay::Current {
            hash: "j1".into(),
            patches: Some(vec!["jury delta".into()]),
        }
    );
    assert_eq!(
        load(&db, id, Audience::Public, Some("j0")).await.unwrap(),
        Replay::Current {
            hash: "p1".into(),
            patches: None,
        }
    );
    assert_eq!(
        load(&db, id, Audience::Public, Some("p0")).await.unwrap(),
        Replay::Current {
            hash: "p1".into(),
            patches: Some(vec!["public delta".into()]),
        }
    );

    // UTF-8 byte limit, not the number of scalar values.
    set_reconciled_at(&db, id, -251).await;
    let hint = Uuid::now_v7();
    let lease = claim(&db, id, Some(hint)).await.unwrap().unwrap();
    assert!(publish(
        &db,
        &lease,
        Some(hint),
        None,
        &[proposal(
            Audience::Public,
            Some("p1"),
            "p2",
            Some("中".repeat(22_000))
        ),]
    )
    .await
    .unwrap());
    assert_eq!(
        load(&db, id, Audience::Public, Some("p1")).await.unwrap(),
        Replay::Current {
            hash: "p2".into(),
            patches: None,
        }
    );
    for n in 3..=35 {
        set_reconciled_at(&db, id, -251).await;
        let hint = Uuid::now_v7();
        let lease = claim(&db, id, Some(hint)).await.unwrap().unwrap();
        assert!(publish(
            &db,
            &lease,
            Some(hint),
            None,
            &[proposal(
                Audience::Public,
                Some(&format!("p{}", n - 1)),
                &format!("p{n}"),
                Some(n.to_string())
            ),]
        )
        .await
        .unwrap());
    }
    assert_eq!(
        load(&db, id, Audience::Public, Some("p2")).await.unwrap(),
        Replay::Current {
            hash: "p35".into(),
            patches: None,
        }
    );
    assert_eq!(
        load(&db, id, Audience::Public, Some("p3")).await.unwrap(),
        Replay::Current {
            hash: "p35".into(),
            patches: Some((4..=35).map(|n| n.to_string()).collect()),
        }
    );
    sqlx::query("UPDATE scoreboard_projection_patches SET published_at = now() - interval '120 seconds' WHERE contest_id = $1 AND audience = 'jury'")
        .bind(id).execute(&db).await.unwrap();
    assert_eq!(
        load(&db, id, Audience::Jury, Some("j0")).await.unwrap(),
        Replay::Current {
            hash: "j1".into(),
            patches: None,
        }
    );
    set_reconciled_at(&db, id, -251).await;
    let hint = Uuid::now_v7();
    let lease = claim(&db, id, Some(hint)).await.unwrap().unwrap();
    assert!(publish(&db, &lease, Some(hint), None, &[]).await.unwrap());
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT audience, count(*) FROM scoreboard_projection_patches WHERE contest_id = $1 GROUP BY audience",
    ).bind(id).fetch_all(&db).await.unwrap();
    assert_eq!(counts, vec![("public".to_owned(), 32)]);
    sqlx::query("DELETE FROM contests WHERE id = $1")
        .bind(id)
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires migrated disposable PostgreSQL (DJ_CONTEST_TEST_DATABASE_URL)"]
async fn category_demands_share_a_lease_but_replay_and_expire_independently() {
    use super::{publish_scoped, register_demand};

    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, other_contest, group, other_group, foreign_group] =
        std::array::from_fn::<_, 5, _>(|_| Uuid::now_v7());
    sqlx::query(
        "INSERT INTO contests(id,external_id,name)
         VALUES($1,$1::text,'Category demand'),($2,$2::text,'Other contest')",
    )
    .bind(contest)
    .bind(other_contest)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO team_categories(id,contest_id,external_id,name)
         VALUES($1,$4,$1::text,'First group'),($2,$4,$2::text,'Second group'),($3,$5,$3::text,'Foreign')")
        .bind(group).bind(other_group).bind(foreign_group).bind(contest).bind(other_contest)
        .execute(&db).await.unwrap();
    let public = Scope {
        audience: Audience::Public,
        category: Some(group),
    };
    let jury = Scope {
        audience: Audience::Jury,
        category: Some(group),
    };
    let second = Scope {
        audience: Audience::Public,
        category: Some(other_group),
    };
    let absent = Scope {
        audience: Audience::Jury,
        category: Some(other_group),
    };
    let standalone = claim(&db, contest, None).await.unwrap().unwrap();
    assert!(publish(
        &db,
        &standalone,
        None,
        None,
        &[
            proposal(Audience::Public, None, "unfiltered", None),
            proposal(Audience::Jury, None, "unfiltered-jury", None),
        ]
    )
    .await
    .unwrap());
    for scope in [public, jury, second] {
        assert!(register_demand(&db, contest, scope).await.unwrap());
    }
    assert!(!register_demand(
        &db,
        contest,
        Scope {
            audience: Audience::Public,
            category: Some(foreign_group),
        }
    )
    .await
    .unwrap());

    set_reconciled_at(&db, contest, -251).await;
    let (a, b) = tokio::join!(claim(&db, contest, None), claim(&db, contest, None));
    let lease = match (a.unwrap(), b.unwrap()) {
        (Some(lease), None) | (None, Some(lease)) => lease,
        other => panic!("missing demand must wake a single shared lease: {other:?}"),
    };
    let scopes = scoped_heads_for_lease(&db, &lease).await.unwrap();
    assert_eq!(scopes.len(), 5);
    for scope in [public, jury, second] {
        assert!(scopes
            .iter()
            .any(|(s, previous)| *s == scope && previous.is_none()));
    }
    let scoped = |scope, base: Option<&str>, hash: &str, patch: Option<&str>| ScopedProposedHead {
        scope,
        expected_base: base.map(str::to_owned),
        hash: hash.to_owned(),
        head: json!({"head":hash}),
        patch: patch.map(str::to_owned),
    };
    assert!(publish_scoped(
        &db,
        &lease,
        None,
        None,
        &[
            scoped(public, None, "common-base", None),
            scoped(jury, None, "common-base", None),
            scoped(second, None, "common-base", None),
        ]
    )
    .await
    .unwrap());

    set_reconciled_at(&db, contest, -251).await;
    let hint = Some(Uuid::now_v7());
    let lease = claim(&db, contest, hint).await.unwrap().unwrap();
    assert!(publish_scoped(
        &db,
        &lease,
        hint,
        None,
        &[
            scoped(
                public,
                Some("common-base"),
                "public",
                Some("public group patch")
            ),
            scoped(jury, Some("common-base"), "jury", Some("jury group patch")),
            scoped(
                second,
                Some("common-base"),
                "second",
                Some("second group patch")
            ),
        ]
    )
    .await
    .unwrap());
    for (scope, hash, text) in [
        (public, "public", "public group patch"),
        (jury, "jury", "jury group patch"),
        (second, "second", "second group patch"),
    ] {
        assert_eq!(
            load_scoped(&db, contest, scope, Some("common-base"))
                .await
                .unwrap(),
            Replay::Current {
                hash: hash.into(),
                patches: Some(vec![text.into()])
            }
        );
    }
    assert_eq!(
        load_scoped(&db, contest, absent, Some("common-base"))
            .await
            .unwrap(),
        Replay::Missing
    );
    assert_eq!(
        load(&db, contest, Audience::Public, Some("common-base"))
            .await
            .unwrap(),
        Replay::Current {
            hash: "unfiltered".into(),
            patches: None
        }
    );

    sqlx::query(
        "UPDATE scoreboard_projection_demands SET expires_at=now()-interval '1 second'
                 WHERE contest_id=$1 AND audience='public' AND category_id=$2",
    )
    .bind(contest)
    .bind(group)
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(
        load_scoped(&db, contest, public, None).await.unwrap(),
        Replay::Missing
    );
    set_reconciled_at(&db, contest, -16_000).await;
    let lease = claim(&db, contest, hint).await.unwrap().unwrap();
    assert!(publish_scoped(&db, &lease, hint, None, &[]).await.unwrap());
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT
           (SELECT count(*) FROM scoreboard_projection_demands WHERE contest_id=$1),
           (SELECT count(*) FROM scoreboard_projection_heads WHERE contest_id=$1),
           (SELECT count(*) FROM scoreboard_projection_patches WHERE contest_id=$1)",
    )
    .bind(contest)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(counts, (2, 4, 2));
    assert_eq!(
        load_scoped(&db, contest, jury, Some("common-base"))
            .await
            .unwrap(),
        Replay::Current {
            hash: "jury".into(),
            patches: Some(vec!["jury group patch".into()])
        }
    );
    sqlx::query("DELETE FROM team_categories WHERE contest_id IN ($1,$2)")
        .bind(contest)
        .bind(other_contest)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM contests WHERE id IN ($1,$2)")
        .bind(contest)
        .bind(other_contest)
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires migrated disposable PostgreSQL (DJ_CONTEST_TEST_DATABASE_URL)"]
async fn team_replay_pairs_only_own_overlay_with_the_fenced_baseline() {
    use super::{
        load_team, publish_scoped, publish_with_team, register_team_demand, team_inputs_for_lease,
        ProposedTeamBaseline, ProposedTeamOverlay, TeamDemand, TeamPublication,
    };
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, a, b] = std::array::from_fn::<_, 3, _>(|_| Uuid::now_v7());
    sqlx::query("INSERT INTO contests(id,external_id,name) VALUES($1,$2,'Team demand')")
        .bind(contest)
        .bind(contest.to_string())
        .execute(&db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO teams(id,contest_id,external_id,name) VALUES($1,$3,'a','A'),($2,$3,'b','B')",
    )
    .bind(a)
    .bind(b)
    .bind(contest)
    .execute(&db)
    .await
    .unwrap();

    let lease = claim(&db, contest, None).await.unwrap().unwrap();
    let public = ScopedProposedHead {
        scope: unfiltered(Audience::Public),
        expected_base: None,
        hash: "public".into(),
        head: json!({"public":true}),
        patch: None,
    };
    assert!(publish_scoped(&db, &lease, None, None, &[public])
        .await
        .unwrap());
    for team in [a, b] {
        assert!(register_team_demand(&db, contest, team, None)
            .await
            .unwrap());
    }
    set_reconciled_at(&db, contest, -251).await;
    let (one, two) = tokio::join!(claim(&db, contest, None), claim(&db, contest, None));
    let lease = match (one.unwrap(), two.unwrap()) {
        (Some(lease), None) | (None, Some(lease)) => lease,
        other => panic!("Team demand must use the one contest lease: {other:?}"),
    };
    let mut inputs = team_inputs_for_lease(&db, &lease).await.unwrap().unwrap();
    let inputs = inputs.pop().unwrap();
    assert!(inputs.baseline.is_none());
    let a_demand = *inputs.teams.iter().find(|d| d.team_id == a).unwrap();
    let b_demand = *inputs.teams.iter().find(|d| d.team_id == b).unwrap();
    let overlay = |d: TeamDemand, hash: &str| ProposedTeamOverlay {
        team_id: d.team_id,
        generation: d.generation,
        hash: hash.into(),
        descriptor: json!({"own":d.team_id,"state":hash}),
    };
    let publication =
        |old: Option<&str>, new: &str, overlays: Vec<ProposedTeamOverlay>| TeamPublication {
            category: None,
            baseline: ProposedTeamBaseline {
                expected_base: old.map(str::to_owned),
                hash: new.into(),
                head: json!({"baseline":new}),
                patch: old
                    .filter(|version| *version != new)
                    .map(|_| new.to_owned()),
            },
            overlays,
        };
    assert!(publish_with_team(
        &db,
        &lease,
        None,
        None,
        &[],
        &[publication(
            None,
            "b0",
            vec![overlay(a_demand, "a0"), overlay(b_demand, "b0-own"),]
        )]
    )
    .await
    .unwrap());
    assert_eq!(
        load_scoped(&db, contest, unfiltered(Audience::Public), Some("b0"))
            .await
            .unwrap(),
        Replay::Current {
            hash: "public".into(),
            patches: None
        }
    );

    let hint = Some(Uuid::now_v7());
    set_reconciled_at(&db, contest, -251).await;
    let stale = claim(&db, contest, hint).await.unwrap().unwrap();
    sqlx::query("UPDATE scoreboard_projection_leases SET lease_until=now()-interval '1 second' WHERE contest_id=$1")
        .bind(contest).execute(&db).await.unwrap();
    let lease = claim(&db, contest, hint).await.unwrap().unwrap();
    let revision = publication(
        Some("b0"),
        "b1",
        vec![overlay(a_demand, "a0"), overlay(b_demand, "b1-own")],
    );
    assert!(!publish_with_team(
        &db,
        &stale,
        hint,
        None,
        &[],
        std::slice::from_ref(&revision)
    )
    .await
    .unwrap());
    assert!(publish_with_team(
        &db,
        &lease,
        hint,
        None,
        &[],
        std::slice::from_ref(&revision)
    )
    .await
    .unwrap());
    for (team, own_hash) in [(a, "a0"), (b, "b1-own")] {
        let replay = load_team(&db, contest, team, None, Some("b0"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replay.hash, "b1");
        assert_eq!(replay.patches, Some(vec!["b1".into()]));
        let own = replay.overlay.unwrap();
        assert_eq!(own.baseline_hash, "b1");
        assert_eq!(own.hash, own_hash);
        assert_eq!(own.descriptor["own"], json!(team));
    }

    sqlx::query(
        "UPDATE scoreboard_projection_team_demands SET expires_at=now()-interval '1 second'
                 WHERE contest_id=$1 AND team_id=$2",
    )
    .bind(contest)
    .bind(a)
    .execute(&db)
    .await
    .unwrap();
    assert!(load_team(&db, contest, a, None, Some("b1"))
        .await
        .unwrap()
        .is_none());
    assert!(register_team_demand(&db, contest, a, None).await.unwrap());
    assert!(load_team(&db, contest, a, None, Some("b1"))
        .await
        .unwrap()
        .is_none());
    set_reconciled_at(&db, contest, -251).await;
    let lease = claim(&db, contest, hint).await.unwrap().unwrap();
    let new = team_inputs_for_lease(&db, &lease)
        .await
        .unwrap()
        .unwrap()
        .pop()
        .unwrap()
        .teams
        .into_iter()
        .find(|d| d.team_id == a)
        .unwrap();
    assert_ne!(new.generation, a_demand.generation);
    assert!(publish_with_team(
        &db,
        &lease,
        hint,
        None,
        &[],
        &[publication(
            Some("b1"),
            "b1",
            vec![overlay(a_demand, "stale"), overlay(new, "a2"),]
        )]
    )
    .await
    .unwrap());
    let joined = load_team(&db, contest, a, None, Some("b1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(joined.patches, Some(vec![]));
    assert_eq!(joined.overlay.unwrap().hash, "a2");

    let next_hint = Some(Uuid::now_v7());
    set_reconciled_at(&db, contest, -251).await;
    let lease = claim(&db, contest, next_hint).await.unwrap().unwrap();
    let mut closed = publication(Some("b1"), "closed", vec![]);
    closed.baseline.head = serde_json::Value::Null;
    closed.baseline.patch = None;
    assert!(
        publish_with_team(&db, &lease, next_hint, None, &[], &[closed])
            .await
            .unwrap()
    );
    let private = load_team(&db, contest, a, None, Some("b1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(private.hash, "closed");
    assert!(private.overlay.is_none());
    set_reconciled_at(&db, contest, -251).await;
    assert!(claim(&db, contest, None).await.unwrap().is_none());

    sqlx::query("UPDATE scoreboard_projection_team_demands SET expires_at=now()-interval '1 second' WHERE contest_id=$1")
        .bind(contest).execute(&db).await.unwrap();
    set_reconciled_at(&db, contest, -16_000).await;
    let lease = claim(&db, contest, hint).await.unwrap().unwrap();
    assert!(publish_scoped(&db, &lease, hint, None, &[]).await.unwrap());
    let counts:(i64,i64,i64)=sqlx::query_as(
        "SELECT (SELECT count(*) FROM scoreboard_projection_heads WHERE contest_id=$1 AND audience='team'),
                (SELECT count(*) FROM scoreboard_projection_team_overlays WHERE contest_id=$1),
                (SELECT count(*) FROM scoreboard_projection_patches WHERE contest_id=$1 AND audience='team')"
    ).bind(contest).fetch_one(&db).await.unwrap();
    assert_eq!(counts, (0, 0, 0));
    sqlx::query("DELETE FROM teams WHERE contest_id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM contests WHERE id=$1")
        .bind(contest)
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires migrated disposable PostgreSQL (DJ_CONTEST_TEST_DATABASE_URL)"]
async fn team_categories_isolate_replay_and_keep_an_outside_team_pair() {
    use super::{
        load_team, publish_with_team, register_team_demand, team_inputs_for_lease,
        ProposedTeamBaseline, ProposedTeamOverlay, TeamPublication,
    };
    let db = PgPool::connect(&std::env::var("DJ_CONTEST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let [contest, foreign, group, other_group, foreign_group, team] =
        std::array::from_fn::<_, 6, _>(|_| Uuid::now_v7());
    sqlx::query(
        "INSERT INTO contests(id,external_id,name)
         VALUES($1,$1::text,'Team categories'),($2,$2::text,'Foreign contest')",
    )
    .bind(contest)
    .bind(foreign)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO team_categories(id,contest_id,external_id,name)
         VALUES($1,$4,$1::text,'Home'),($2,$4,$2::text,'Away'),($3,$5,$3::text,'Foreign')",
    )
    .bind(group)
    .bind(other_group)
    .bind(foreign_group)
    .bind(contest)
    .bind(foreign)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO teams(id,contest_id,category_id,external_id,name) VALUES($1,$2,$3,'team','T')",
    )
    .bind(team)
    .bind(contest)
    .bind(group)
    .execute(&db)
    .await
    .unwrap();

    assert!(
        !register_team_demand(&db, contest, team, Some(foreign_group))
            .await
            .unwrap()
    );
    for category in [None, Some(group), Some(other_group)] {
        assert!(register_team_demand(&db, contest, team, category)
            .await
            .unwrap());
    }
    for base in [None, Some("same-base")] {
        if base.is_some() {
            set_reconciled_at(&db, contest, -251).await;
        }
        let hint = Some(Uuid::now_v7());
        let lease = claim(&db, contest, hint).await.unwrap().unwrap();
        let inputs = team_inputs_for_lease(&db, &lease).await.unwrap().unwrap();
        assert_eq!(inputs.len(), 3);
        let changes = inputs
            .into_iter()
            .map(|group_input| {
                let c = group_input.category;
                assert_eq!(
                    group_input.baseline.map(|head| head.hash),
                    base.map(str::to_owned)
                );
                let demand = group_input.teams[0];
                assert_eq!(demand.team_id, team);
                let version = c.map_or("all".into(), |value| value.to_string());
                TeamPublication {
                    category: c,
                    baseline: ProposedTeamBaseline {
                        expected_base: base.map(str::to_owned),
                        hash: base.map_or("same-base".into(), |_| version.clone()),
                        head: json!({"version": version}),
                        patch: base.map(|_| version.clone()),
                    },
                    overlays: vec![ProposedTeamOverlay {
                        team_id: team,
                        generation: demand.generation,
                        hash: version.clone(),
                        descriptor: if c == Some(other_group) {
                            json!(null)
                        } else {
                            json!({"category":c})
                        },
                    }],
                }
            })
            .collect::<Vec<_>>();
        assert!(publish_with_team(&db, &lease, hint, None, &[], &changes)
            .await
            .unwrap());
    }

    for category in [None, Some(group), Some(other_group)] {
        let version = category.map_or("all".into(), |value| value.to_string());
        let current = load_team(&db, contest, team, category, Some("same-base"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.hash, version);
        assert_eq!(current.patches, Some(vec![version.clone()]));
        let own = current.overlay.unwrap();
        assert_eq!(own.baseline_hash, version);
        assert_eq!(
            own.descriptor,
            if category == Some(other_group) {
                json!(null)
            } else {
                json!({"category": category})
            }
        );
    }

    sqlx::query("DELETE FROM team_categories WHERE id=$1")
        .bind(other_group)
        .execute(&db)
        .await
        .unwrap();
    assert!(load_team(&db, contest, team, Some(other_group), None)
        .await
        .unwrap()
        .is_none());
    assert!(load_team(&db, contest, team, Some(group), None)
        .await
        .unwrap()
        .is_some());
    sqlx::query("DELETE FROM teams WHERE id=$1")
        .bind(team)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM team_categories WHERE id IN ($1,$2)")
        .bind(group)
        .bind(foreign_group)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM contests WHERE id IN ($1,$2)")
        .bind(contest)
        .bind(foreign)
        .execute(&db)
        .await
        .unwrap();
}
