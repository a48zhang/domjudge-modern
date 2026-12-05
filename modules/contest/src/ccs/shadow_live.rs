//! Operator-configured upstream CCS subscription. Compared data remains in the request stream.
use super::shadow::{reconcile, ExternalRank, RemoteBoard, RemoteState};
use crate::{require, Error};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
    routing::post,
    Extension, Json, Router,
};
use futures_util::{Stream, StreamExt};
use identity::{AuthContext, Role};
use reqwest::{Client, Url};
use serde::Deserialize;
use sqlx::PgPool;
use std::{collections::BTreeMap, convert::Infallible, time::Duration};
use uuid::Uuid;

#[derive(Clone)]
pub struct ShadowUpstream {
    base: Url,
    client: Client,
    credentials: Option<(String, String)>,
}
impl ShadowUpstream {
    pub fn new(base: &str, credentials: Option<(String, String)>) -> Result<Self, &'static str> {
        let mut base = Url::parse(base).map_err(|_| "invalid shadow CCS URL")?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err("invalid shadow CCS URL");
        }
        base.path_segments_mut()
            .map_err(|_| "invalid shadow CCS URL")?
            .pop_if_empty();
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| "could not configure shadow CCS client")?;
        Ok(Self {
            base,
            client,
            credentials,
        })
    }
    fn request(&self, contest: &str, resource: &str) -> reqwest::RequestBuilder {
        let mut path = self.base.clone();
        path.path_segments_mut()
            .expect("hierarchical CCS base validated")
            .extend(["contests", contest, resource]);
        let req = self.client.get(path);
        match &self.credentials {
            Some((user, password)) => req.basic_auth(user, Some(password)),
            None => req,
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct FollowInput {
    external_contest: String,
    submission_ids: BTreeMap<String, Uuid>,
    #[serde(default)]
    team_ids: BTreeMap<String, Uuid>,
}

async fn remote_board(upstream: &ShadowUpstream, contest: &str) -> Option<Vec<ExternalRank>> {
    let response = upstream
        .request(contest, "scoreboard")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let board = response.json::<RemoteBoard>().await.ok()?;
    Some(board.into_ranks())
}

#[utoipa::path(post,path="/api/contests/{id}/shadow-live",tag="contest",params(("id"=Uuid,Path)),request_body=FollowInput,responses((status=200,description="SSE reconciliation updates (diff, unavailable, complete, error)",body=String,content_type="text/event-stream")))]
pub(crate) async fn follow(
    State(db): State<PgPool>,
    Extension(auth): Extension<AuthContext>,
    upstream: Option<Extension<ShadowUpstream>>,
    Path(contest): Path<Uuid>,
    Json(input): Json<FollowInput>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Error> {
    require(&auth, &[Role::Jury, Role::Admin])?;
    let Extension(upstream) = upstream.ok_or(Error(
        StatusCode::SERVICE_UNAVAILABLE,
        "shadow_upstream_not_configured",
    ))?;
    if input.external_contest.is_empty() {
        return Err(Error(StatusCode::BAD_REQUEST, "external_contest_required"));
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM contests WHERE id=$1)")
        .bind(contest)
        .fetch_one(&db)
        .await?;
    if !exists {
        return Err(Error(StatusCode::NOT_FOUND, "not_found"));
    }
    let source = tokio::time::timeout(
        Duration::from_secs(15),
        upstream
            .request(&input.external_contest, "event-feed")
            .send(),
    )
    .await
    .ok()
    .and_then(|r| r.ok())
    .and_then(|r| r.error_for_status().ok())
    .ok_or(Error(StatusCode::BAD_GATEWAY, "shadow_feed_unavailable"))?;
    let stream = async_stream::stream! {
        let mut feed=source.bytes_stream();
        let mut buf=Vec::new();
        let mut index=RemoteState::default();
        let mut dirty=false;
        let mut last_report=None::<String>;
        let mut scoreboard_failed=false;
        let mut tick=tokio::time::interval_at(tokio::time::Instant::now()+Duration::from_secs(2),Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop{
            let ended=tokio::select!{
                value=feed.next()=>{
                    match value{
                        Some(Ok(chunk))=>{
                            buf.extend_from_slice(&chunk);
                            let mut consumed=0;
                            while let Some(offset)=buf[consumed..].iter().position(|b|*b==b'\n'){
                                let end=consumed+offset;
                                let valid=std::str::from_utf8(&buf[consumed..end]).ok().and_then(|line|index.feed(line,&input.submission_ids).ok());
                                let Some(changed)=valid else{yield Ok(Event::default().event("error").data("invalid_upstream_event"));return;};
                                dirty|=changed||end==consumed;
                                consumed=end+1;
                            }
                            if consumed>0{buf.drain(..consumed);}
                            if buf.len()>8*1024*1024{yield Ok(Event::default().event("error").data("upstream_event_too_large"));return;}
                            continue;
                        }
                        Some(Err(_))=>{yield Ok(Event::default().event("error").data("upstream_stream_interrupted"));return;},
                        None=>true,
                    }
                }
                _=tick.tick()=>false,
            };
            if ended&&!buf.is_empty(){yield Ok(Event::default().event("error").data("incomplete_upstream_event"));return;}
            if dirty||ended||last_report.is_some(){
                dirty=false;
                let board=if input.team_ids.is_empty(){None}else{remote_board(&upstream,&input.external_contest).await};
                if !input.team_ids.is_empty()&&board.is_none(){
                    if !scoreboard_failed{yield Ok(Event::default().event("unavailable").data("upstream_scoreboard_unavailable"));}
                    scoreboard_failed=true;
                }else{scoreboard_failed=false;}
                let result=reconcile(&db,contest,&input.submission_ids,&input.team_ids,&index.latest(),board.as_deref()).await;
                let data=result.ok().and_then(|x|serde_json::to_string(&x).ok());
                let Some(data)=data else{yield Ok(Event::default().event("error").data("shadow_compare_failed"));return;};
                if last_report.as_ref()!=Some(&data){
                    last_report=Some(data.clone());
                    yield Ok(Event::default().event("diff").data(data));
                }
            }
            if ended{yield Ok(Event::default().event("complete").data("upstream_closed"));return;}
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
pub(super) fn routes() -> Router<PgPool> {
    Router::new().route("/api/contests/{id}/shadow-live", post(follow))
}
