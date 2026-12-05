//! Native ICPC Tools 2.5 presentation control; separate from the web presentation SSE API.
//! Live sockets are local to this CDS instance; native display preferences are stored in PostgreSQL.
mod diagnostics;
mod timed;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{
        ws::{close_code, CloseFrame, Message, WebSocket, WebSocketUpgrade},
        Query, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Extension, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::Utc;
use quick_xml::{events::Event, Reader};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{api::credential, Cds, Error, View};

pub const MAX_NATIVE_CATALOG_ZIP: usize = 2 * 1024 * 1024;
const PRESENTATION_MANIFEST: &str = "META-INF/presentations.xml";
const ACTIVE_UI: &str = "org.icpc.tools.presentation.contest.resolver.ui";
const MAX_FRAME: usize = 64 * 1024;
// The pinned Java CDS allows full-size requested JPEG snapshots, not just thumbnails.
const MAX_DISPLAY_FRAME: usize = 500 * 1024;
const PING_INTERVAL: Duration = Duration::from_secs(5);
type Mailbox = watch::Sender<Option<Value>>;

#[derive(Clone, Default)]
struct Sessions {
    clients: Arc<Mutex<BTreeMap<u32, Client>>>,
    timing: timed::Scheduler,
    diagnostics: diagnostics::Pending,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Permission {
    ResolverController,
    ResolverViewer,
    CatalogAdmin,
    Display,
}

impl Permission {
    fn viewers(self) -> Option<Self> {
        match self {
            Self::ResolverController => Some(Self::ResolverViewer),
            Self::CatalogAdmin => Some(Self::Display),
            _ => None,
        }
    }
}

/// A configured metadata ZIP, serialized once as the native Admin catalog reply.
#[derive(Clone)]
pub(crate) struct NativeCatalog {
    wire: Message,
    allowed_classes: BTreeSet<String>,
}

impl Cds {
    /// Configure a trusted native Admin metadata ZIP and the allowlisted plain presentation classes.
    pub fn with_native_catalog(
        mut self,
        admin_zip: &[u8],
        allowed_classes: &[&str],
    ) -> Result<Self, Error> {
        self.native_catalog = Some(NativeCatalog::load(admin_zip, allowed_classes)?);
        Ok(self)
    }
}

impl NativeCatalog {
    fn load(admin_zip: &[u8], allowed_classes: &[&str]) -> Result<Self, Error> {
        if admin_zip.len() > MAX_NATIVE_CATALOG_ZIP {
            return Err(Error::Bad("native_catalog_zip_too_large"));
        }
        let bad = || Error::Bad("invalid_native_catalog_zip");
        let mut archive = zip::ZipArchive::new(Cursor::new(admin_zip)).map_err(|_| bad())?;
        let entry = archive.by_name(PRESENTATION_MANIFEST).map_err(|_| bad())?;
        if entry.size() > MAX_FRAME as u64 {
            return Err(bad());
        }
        let mut xml = String::new();
        entry
            .take(MAX_FRAME as u64 + 1)
            .read_to_string(&mut xml)
            .map_err(|_| bad())?;
        if xml.len() > MAX_FRAME {
            return Err(bad());
        }
        let presentations = catalog_classes(&xml)?;
        let allowed_classes = allowed_classes
            .iter()
            .map(|class| {
                if !presentations.contains(*class) {
                    return Err(Error::Bad("native_presentation_class_not_in_catalog"));
                }
                Ok((*class).to_owned())
            })
            .collect::<Result<_, _>>()?;
        let response = json!({"type":"pres_list","file":STANDARD.encode(admin_zip)});
        Ok(Self {
            wire: Message::Text(response.to_string().into()),
            allowed_classes,
        })
    }

    fn approved(&self, value: Option<&str>, prefix: &str) -> Option<String> {
        let value = value?;
        self.allowed_classes
            .contains(value.strip_prefix(prefix)?)
            .then(|| value.to_owned())
    }
}

fn java_presentation_class(class: &str) -> bool {
    class.starts_with("org.icpc.tools.presentation.")
        && class.split('.').all(|part| {
            part.as_bytes()
                .first()
                .is_some_and(|x| x.is_ascii_alphabetic() || *x == b'_')
                && part.bytes().all(|x| x.is_ascii_alphanumeric() || x == b'_')
        })
}

fn catalog_classes(source: &str) -> Result<BTreeSet<String>, Error> {
    let bad = || Error::Bad("invalid_native_catalog_manifest");
    let mut reader = Reader::from_str(source);
    let mut depth = 0usize;
    let mut root = false;
    let mut classes = BTreeSet::new();
    loop {
        let event = reader.read_event().map_err(|_| bad())?;
        match event {
            Event::Start(ref node) | Event::Empty(ref node) => {
                if depth == 0 {
                    if root || node.name().as_ref() != b"presentations" {
                        return Err(bad());
                    }
                    root = true;
                } else if depth == 1 && node.name().as_ref() == b"presentation" {
                    for attribute in node.attributes() {
                        let attr = attribute.map_err(|_| bad())?;
                        if attr.key.as_ref() == b"class" {
                            let value = attr.unescape_value().map_err(|_| bad())?;
                            if java_presentation_class(&value) {
                                classes.insert(value.into_owned());
                            }
                        }
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or_else(bad)?,
            Event::DocType(_) => return Err(bad()),
            Event::Eof => break,
            _ => (),
        }
    }
    if !root || depth != 0 || classes.is_empty() {
        return Err(bad());
    }
    Ok(classes)
}

struct Client {
    name: String,
    permission: Permission,
    details: Map<String, Value>,
    inbox: Mailbox,
    // Pinned clients receive one terminal frame, followed by closing this socket.
    lifecycle: Option<oneshot::Sender<Value>>,
    diagnostics: mpsc::UnboundedSender<Value>,
}

#[derive(Deserialize)]
struct Request {
    name: String,
    uid: String,
    role: String,
    version: String,
}

pub(crate) fn routes() -> Router<Cds> {
    Router::new()
        .route("/presentation/ws", get(upgrade))
        .layer(Extension(Sessions::default()))
}

fn uid(text: &str) -> Option<u32> {
    (text.len() <= 8 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(text, 16).ok())
        .flatten()
        .filter(|id| *id != 0)
}

async fn upgrade(
    State(cds): State<Cds>,
    Extension(sessions): Extension<Sessions>,
    Query(query): Query<Request>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Error> {
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .is_some_and(|(method, _)| method.eq_ignore_ascii_case("basic"));
    let grant = if basic {
        credential(&headers).and_then(|x| cds.view(x.as_deref()))
    } else {
        Err(Error::Unauthorized)
    };
    let grant = match grant {
        Ok(view) => view,
        Err(Error::Unauthorized) => {
            return Ok((
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Basic realm=\"DOMjudge CDS\"")],
            )
                .into_response())
        }
        Err(err) => return Err(err),
    };
    let permission = match (query.role.as_str(), grant) {
        ("presAdmin", View::Admin) => Permission::ResolverController,
        ("staff", View::Admin | View::Presentation) => Permission::ResolverViewer,
        ("admin", View::Admin) if cds.native_catalog.is_some() => Permission::CatalogAdmin,
        ("!admin", View::Presentation) if cds.native_catalog.is_some() => Permission::Display,
        _ => return Err(Error::Forbidden),
    };
    if query.version != "1.0" {
        return Err(Error::Bad("unsupported_presentation_version"));
    }
    let id = uid(&query.uid).ok_or(Error::Bad("invalid_presentation_uid"))?;
    if query.name.is_empty() || query.name.len() > 256 {
        return Err(Error::Bad("invalid_presentation_name"));
    }
    let max_frame = if permission == Permission::Display {
        MAX_DISPLAY_FRAME
    } else {
        MAX_FRAME
    };
    Ok(ws
        .max_frame_size(max_frame)
        .max_message_size(max_frame)
        .on_upgrade(move |socket| serve(socket, cds, sessions, id, query.name, permission)))
}

impl Sessions {
    fn add(&self, id: u32, client: Client) -> bool {
        let mut active = self.clients.lock().unwrap();
        if active.contains_key(&id) {
            return false;
        }
        let viewers = client.permission.viewers();
        active.insert(id, client);
        if let Some(viewers) = viewers {
            active[&id]
                .inbox
                .send_replace(Some(client_list(&active, viewers)));
        } else {
            notify_controllers(&active);
        }
        true
    }

    fn remove(&self, id: u32) {
        let mut active = self.clients.lock().unwrap();
        self.diagnostics.disconnect(id);
        if active
            .remove(&id)
            .is_some_and(|c| c.permission.viewers().is_none())
        {
            notify_controllers(&active);
        }
    }

    fn details(&self, id: u32, value: &Value) {
        if value["source"].as_str().and_then(uid) != Some(id) {
            return;
        }
        let mut active = self.clients.lock().unwrap();
        let Some(client) = active.get_mut(&id) else {
            return;
        };
        if client.permission.viewers().is_some() {
            return;
        }
        let mut changed = false;
        // Only the native membership fields are republished; thumbnail and arbitrary keys stay local.
        for key in [
            "width",
            "height",
            "version",
            "client.type",
            "contest.ids",
            "displays",
        ] {
            if let Some(new) = value.get(key).and_then(|v| base_client_field(key, v)) {
                if client.details.get(key) != Some(&new) {
                    client.details.insert(key.into(), new);
                    changed = true;
                }
            }
        }
        if changed {
            notify_controllers(&active);
        }
    }

    async fn properties(&self, cds: &Cds, value: &Value) -> Result<(), Error> {
        let targets = targets(value);
        if targets.is_empty() {
            return Ok(());
        }
        let Some(contest) = value["props"][ACTIVE_UI].as_str().filter(|v| !v.is_empty()) else {
            return Ok(());
        };
        // Both native Resolver grants use the restricted contest projection in the REST adapter.
        // Do not select a contest that those clients cannot load there.
        let exists:bool=sqlx::query_scalar(r#"
            SELECT EXISTS(SELECT FROM cds_entities WHERE contest_id=$1 AND kind='contest' AND surface='restricted')"#)
            .bind(contest).fetch_one(&cds.db).await?;
        if !exists {
            return Ok(());
        }
        // Resolver already ignores server updates for contests it did not load.
        self.deliver(
            &targets,
            Permission::ResolverViewer,
            json!({"type":"properties","props":{ACTIVE_UI:contest}}),
        );
        Ok(())
    }

    async fn display_properties(
        &self,
        cds: &Cds,
        catalog: &NativeCatalog,
        value: &Value,
    ) -> Result<(), Error> {
        let targets = targets(value);
        let ids = targets.iter().map(|id| i64::from(*id)).collect::<Vec<_>>();
        let props = &value["props"];
        if props.is_null() || props.as_object().is_some_and(Map::is_empty) {
            if !ids.is_empty() {
                sqlx::query("DELETE FROM cds_native_screen_preferences WHERE uid = ANY($1)")
                    .bind(&ids)
                    .execute(&cds.db)
                    .await?;
            }
            return Ok(());
        }
        if let Some(selector) = catalog.approved(props["default:presentation"].as_str(), "1000|") {
            sqlx::query(
                "INSERT INTO cds_native_screen_preferences (uid, selector) VALUES (0, $1)
                 ON CONFLICT (uid) DO UPDATE SET selector = excluded.selector",
            )
            .bind(selector)
            .execute(&cds.db)
            .await?;
        }

        if let Some(props) = props.as_object() {
            self.timing
                .register(self, cds, catalog, &value["clients"], props)
                .await?;
        }
        let props = live_display_properties(catalog, props);
        if !ids.is_empty() && !props.is_empty() {
            let selector = props.get("presentation").and_then(Value::as_str);
            let hidden = props
                .get("hidden")
                .and_then(Value::as_str)
                .map(|hidden| hidden == "true");
            sqlx::query(
                "INSERT INTO cds_native_screen_preferences (uid, selector, hidden)
                 SELECT unnest($1::bigint[]), $2, NULLIF($3, false)
                 ON CONFLICT (uid) DO UPDATE SET
                    selector = COALESCE(excluded.selector, cds_native_screen_preferences.selector),
                    hidden = CASE WHEN $3 IS NULL THEN cds_native_screen_preferences.hidden
                                 ELSE excluded.hidden END",
            )
            .bind(ids)
            .bind(selector)
            .bind(hidden)
            .execute(&cds.db)
            .await?;
            self.deliver(
                &targets,
                Permission::Display,
                json!({"type":"properties","props":props}),
            );
        }
        Ok(())
    }

    fn display_lifecycle(&self, admin_id: u32, value: &Value) {
        let Some(action @ ("stop" | "restart")) = value["action"].as_str() else {
            return;
        };
        let mut active = self.clients.lock().unwrap();
        let payload = json!({"type":"command","source":format!("{admin_id:x}"),"action":action});
        for id in targets(value) {
            if let Some(client) = active
                .get_mut(&id)
                .filter(|client| client.permission == Permission::Display)
            {
                if let Some(lifecycle) = client.lifecycle.take() {
                    let _ = lifecycle.send(payload.clone());
                }
            }
        }
    }

    fn deliver(&self, targets: &BTreeSet<u32>, required: Permission, payload: Value) {
        Self::deliver_to(&self.clients, targets, required, payload, true);
    }

    fn deliver_to(
        clients: &Mutex<BTreeMap<u32, Client>>,
        targets: &BTreeSet<u32>,
        required: Permission,
        payload: Value,
        dedup: bool,
    ) {
        let active = clients.lock().unwrap();
        for id in targets {
            if let Some(client) = active.get(id).filter(|c| c.permission == required) {
                client.inbox.send_if_modified(|slot| {
                    if dedup && slot.as_ref() == Some(&payload) {
                        false
                    } else {
                        *slot = Some(payload.clone());
                        true
                    }
                });
            }
        }
    }
}

fn live_display_properties(catalog: &NativeCatalog, props: &Value) -> Map<String, Value> {
    let mut result = Map::new();
    if let Some(selector) = catalog.approved(props["presentation"].as_str(), "1100|") {
        result.insert("presentation".into(), json!(selector));
    }
    if let Some(hidden @ ("" | "true")) = props["hidden"].as_str() {
        result.insert("hidden".into(), json!(hidden));
    }
    result
}

async fn initial_display_properties(
    cds: &Cds,
    catalog: &NativeCatalog,
    id: u32,
) -> Result<(Option<String>, bool), Error> {
    let (local, default, hidden): (Option<String>, Option<String>, bool) = sqlx::query_as(
        "SELECT local.selector, defaults.selector, COALESCE(local.hidden, false)
         FROM (SELECT $1::bigint AS uid) conn
         LEFT JOIN cds_native_screen_preferences local ON local.uid = conn.uid
         LEFT JOIN cds_native_screen_preferences defaults ON defaults.uid = 0",
    )
    .bind(i64::from(id))
    .fetch_one(&cds.db)
    .await?;
    Ok((
        catalog
            .approved(local.as_deref(), "1100|")
            .or_else(|| catalog.approved(default.as_deref(), "1000|")),
        hidden,
    ))
}

fn targets(value: &Value) -> BTreeSet<u32> {
    value["clients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|client| client.as_str().and_then(uid))
        .collect()
}

fn base_client_field(key: &str, value: &Value) -> Option<Value> {
    match key {
        "width" | "height" => value
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .map(|n| json!(n)),
        "version" | "client.type" => value.as_str().map(|s| json!(s)),
        "contest.ids" => value
            .as_array()
            .map(|ids| json!(ids.iter().filter_map(Value::as_str).collect::<Vec<_>>())),
        "displays" => value.as_array().map(|modes| {
            json!(modes
                .iter()
                .filter_map(|m| Some(json!({
                   "width":i32::try_from(m["width"].as_i64()?).ok()?,
                   "height":i32::try_from(m["height"].as_i64()?).ok()?,
                   "refresh":i32::try_from(m["refresh"].as_i64()?).ok()?,
                })))
                .collect::<Vec<_>>())
        }),
        _ => None,
    }
}

fn client_list(active: &BTreeMap<u32, Client>, viewers: Permission) -> Value {
    let clients = active
        .iter()
        .filter(|(_, c)| c.permission == viewers)
        .map(|(id, c)| {
            let mut row = c.details.clone();
            row.insert("uid".into(), json!(format!("{id:x}")));
            row.insert("name".into(), json!(c.name));
            Value::Object(row)
        })
        .collect::<Vec<_>>();
    json!({"type":"clients","clients":clients})
}

fn notify_controllers(active: &BTreeMap<u32, Client>) {
    for viewers in [Permission::ResolverViewer, Permission::Display] {
        let message = client_list(active, viewers);
        for admin in active
            .values()
            .filter(|c| c.permission.viewers() == Some(viewers))
        {
            admin.inbox.send_replace(Some(message.clone()));
        }
    }
}

async fn serve(
    mut socket: WebSocket,
    cds: Cds,
    sessions: Sessions,
    id: u32,
    name: String,
    permission: Permission,
) {
    let (inbox, mut outgoing) = watch::channel(None);
    let (lifecycle, mut shutdown) = oneshot::channel();
    let (diagnostics, mut reports) = mpsc::unbounded_channel();
    if !sessions.add(
        id,
        Client {
            name,
            permission,
            details: Map::new(),
            inbox,
            lifecycle: (permission == Permission::Display).then_some(lifecycle),
            diagnostics,
        },
    ) {
        let _ = socket
            .send(Message::Close(Some(CloseFrame {
                code: close_code::ERROR,
                reason: "Client is already logged in".into(),
            })))
            .await;
        return;
    }
    if permission == Permission::Display {
        let catalog = cds
            .native_catalog
            .as_ref()
            .expect("display requires catalog");
        let replay = async {
            let (presentation, hidden) = initial_display_properties(&cds, catalog, id)
                .await
                .map_err(|_| ())?;
            if let Some(presentation) = presentation {
                send_json(
                    &mut socket,
                    json!({"type":"properties","props":{"presentation":presentation}}),
                )
                .await?;
            }
            if hidden {
                send_json(
                    &mut socket,
                    json!({"type":"properties","props":{"hidden":"true"}}),
                )
                .await?;
            }
            Ok::<_, ()>(())
        };
        if replay.await.is_err() {
            sessions.remove(id);
            return;
        }
    }
    let mut scheduled = tokio::time::interval(PING_INTERVAL);
    scheduled.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut sent = None::<Instant>;
    let mut delta = None::<i64>;
    loop {
        let next = tokio::select! {
            _=scheduled.tick()=>{
                sent=Some(Instant::now());
                Some(match delta {
                    Some(delta)=>json!({"type":"ping","time_delta":delta}),
                    None=>json!({"type":"ping"}),
                })
            },
            modified=outgoing.changed()=>{
                if modified.is_err(){break;}
                outgoing.borrow_and_update().clone()
            },
            report=reports.recv()=>{
                if report.is_none(){break;}
                report
            },
            command=&mut shutdown, if permission==Permission::Display=>{
                if let Ok(command)=command {
                    if send_json(&mut socket,command).await.is_ok() {
                        let _=socket.send(Message::Close(Some(CloseFrame{
                            code: close_code::NORMAL,
                            reason: "Good-bye!".into(),
                        }))).await;
                    }
                }
                break;
            },
            msg=socket.recv()=>{
                match msg {
                    Some(Ok(Message::Text(text)))=> {
                        if let Ok(v)=serde_json::from_str::<Value>(text.as_str()) {
                            match v["type"].as_str() {
                                Some("info")=>sessions.details(id,&v),
                                Some("properties") if permission==Permission::ResolverController=>{
                                    if sessions.properties(&cds,&v).await.is_err(){break;}
                                },
                                Some("properties") if permission==Permission::CatalogAdmin=>{
                                    if let Some(catalog)=cds.native_catalog.as_ref() {
                                       if sessions.display_properties(&cds,catalog,&v).await.is_err(){break;}
                                    }
                                },
                                Some("command") if permission==Permission::CatalogAdmin=>{
                                    sessions.display_lifecycle(id,&v);
                                    sessions.request_diagnostic(id,&v);
                                },
                                Some("log" | "snapshot") if permission==Permission::Display=>{
                                    sessions.accept_diagnostic(id,&v);
                                },
                                Some("pres_list") if permission==Permission::CatalogAdmin=>{
                                    if let Some(catalog)=cds.native_catalog.as_ref() {
                                        if socket.send(catalog.wire.clone()).await.is_err(){break;}
                                    }
                                },
                                Some("ping")=>{
                                    if let (Some(sent),Some(t))=(sent.take(),v["time"].as_i64()) {
                                        delta=Some(Utc::now().timestamp_millis().saturating_sub((sent.elapsed().as_millis()/2) as i64).saturating_sub(t));
                                    }
                                },
                                _=>(),
                            }
                        }
                        None
                    },
                    Some(Ok(Message::Close(_)))|Some(Err(_))|None=>break,
                    Some(Ok(_))=>None,
                }
            },
        };
        if let Some(msg) = next {
            if send_json(&mut socket, msg).await.is_err() {
                break;
            }
        }
    }
    sessions.remove(id);
}

async fn send_json(socket: &mut WebSocket, message: Value) -> Result<(), ()> {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn approved_catalog_classes_switch_only_the_targeted_displays() {
        let logo =
            "org.icpc.tools.presentation.contest.internal.presentations.StaticLogoPresentation";
        let summary =
            "org.icpc.tools.presentation.contest.internal.presentations.ProblemSummaryPresentation";
        let omitted =
            "org.icpc.tools.presentation.contest.internal.presentations.TimerPresentation";
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(
            PRESENTATION_MANIFEST,
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        write!(
            zip,
            r#"<presentations><presentation class="{logo}"/><presentation class="{summary}"/><presentation class="{omitted}"/></presentations>"#
        )
        .unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let catalog = NativeCatalog::load(&bytes, &[logo, summary]).unwrap();
        assert!(matches!(
            NativeCatalog::load(&bytes, &["org.icpc.tools.presentation.NotInCatalog"]),
            Err(Error::Bad("native_presentation_class_not_in_catalog"))
        ));

        let sessions = Sessions::default();
        let display = |id| {
            let (inbox, rx) = watch::channel(None);
            assert!(sessions.add(
                id,
                Client {
                    name: format!("Display {id}"),
                    permission: Permission::Display,
                    details: Map::new(),
                    inbox,
                    lifecycle: None,
                    diagnostics: mpsc::unbounded_channel().0,
                }
            ));
            rx
        };
        let mut first = display(0xa1);
        let mut second = display(0xa2);
        let select = |client, class| {
            let selector = format!("1100|{class}");
            let props = live_display_properties(
                &catalog,
                &json!({"presentation":selector,"unrelated":"true"}),
            );
            if props.get("presentation").is_some() {
                sessions.deliver(
                    &BTreeSet::from([uid(client).unwrap()]),
                    Permission::Display,
                    json!({"type":"properties","props":props}),
                );
            }
            json!({"type":"properties","props":{"presentation":selector}})
        };

        select("a2", omitted);
        assert!(!second.has_changed().unwrap());
        let expected = select("a1", logo);
        assert_eq!(first.borrow_and_update().as_ref(), Some(&expected));
        assert!(!second.has_changed().unwrap());
        let expected = select("a2", summary);
        assert_eq!(second.borrow_and_update().as_ref(), Some(&expected));
        assert!(!first.has_changed().unwrap());
    }
}
