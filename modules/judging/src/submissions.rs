use crate::{
    api::{actor, jury, jury_actor, App, Error, BAD, CONFLICT, FORBIDDEN, NOT_FOUND},
    case_options,
    included_files::{self, File, Included},
    logic::Verdict,
    reference_messages::{by_testcase, MessageExpectation},
    script_resources::ScriptLimits,
};
use axum::{
    body::Bytes,
    extract::{Multipart, Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use identity::{AuthContext, Role};
use object_store::{path::Path as ObjectPath, PutMode, PutOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use std::collections::HashSet;
use uuid::Uuid;

const MAX_SOURCE: usize = 256 * 1024;
const MAX_FILES: usize = 100;
fn key(hash: &str) -> ObjectPath {
    ObjectPath::from(format!("blobs/sha256/{hash}"))
}
pub fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn filename(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !matches!(s, "." | ".." | "-" | ".domjudge" | ".domjudge-compile")
        && !s.starts_with('-')
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct Source {
    name: String,
    sha256: String,
}
#[derive(Deserialize, utoipa::ToSchema)]
pub struct Submission {
    id: Option<Uuid>,
    contest_id: Uuid,
    problem_id: Uuid,
    language_id: Uuid,
    entry_point: Option<String>,
    files: Vec<Source>,
}
#[derive(Deserialize)]
pub struct Filter {
    contest_id: Option<Uuid>,
    team_id: Option<Uuid>,
    problem_id: Option<Uuid>,
    language_id: Option<Uuid>,
}
#[derive(FromRow, Deserialize)]
struct Context {
    #[serde(skip)]
    receipt_status: String,
    team_id: Uuid,
    version_id: Uuid,
    lazy: bool,
    testcases: Value,
    limits: Value,
    validation_mode: String,
    manifest_hash: String,
    compile_exec_hash: String,
    entry_point_required: bool,
    language_name: String,
    extensions: Vec<String>,
    time_factor: f64,
    memory_limit_mib: Option<i64>,
    output_limit_mib: Option<i64>,
}
#[derive(Clone, Serialize)]
struct TaskSpec {
    id: Uuid,
    kind: &'static str,
    testcase_id: Option<String>,
    ordinal: usize,
    status: &'static str,
    payload: Value,
}

fn work_for(
    data: &Context,
    files: &[Source],
    entry: Option<&str>,
    manifest: &Value,
) -> Result<Vec<TaskSpec>, Error> {
    let includes = included_files::resolve(manifest, &data.language_name, &data.extensions)?;
    build_work(data, files, entry, manifest, includes, None)
}

fn build_work(
    data: &Context,
    files: &[Source],
    entry: Option<&str>,
    manifest: &Value,
    includes: Included<'_>,
    reference_jvm_driver: Option<&str>,
) -> Result<Vec<TaskSpec>, Error> {
    let limit = &data.limits;
    let mut interpreter_files = false;
    let Included {
        files: mut included,
        driver,
        language,
    } = includes;
    let has_includes = !included.is_empty();
    let is_language_source = |name: &str| {
        name.rsplit_once('.')
            .is_some_and(|(_, ext)| included_files::language_file(ext, &data.extensions, language))
    };
    let mut compiler_files = Vec::new();
    let mut staged = Vec::new();
    for source in files {
        let name = source.name.as_str();
        if let Some(replacement) = included.remove(name) {
            staged.push(replacement);
            if is_language_source(name) {
                compiler_files.push(name);
            }
        } else {
            staged.push(File {
                name,
                sha256: &source.sha256,
                executable: false,
            });
            compiler_files.push(name);
        }
    }
    for file in included.into_values() {
        if is_language_source(file.name) {
            compiler_files.push(file.name);
        }
        staged.push(file);
    }
    let main = files.first().map(|f| f.name.as_str()).ok_or(BAD)?;
    if driver.is_none() && data.entry_point_required && entry.is_none_or(str::is_empty) {
        return Err(Error(StatusCode::BAD_REQUEST, "entry_point_required"));
    }
    let configured_archive = digest(&data.compile_exec_hash);
    // Language extensions come from the operator-managed catalog, not the submission filenames.
    let runtime_profile = data
        .extensions
        .iter()
        .any(|extension| matches!(extension.trim_start_matches('.'), "java" | "kt" | "kts"))
        .then_some("jvm");
    let jvm_entry = driver.and_then(|name| match language {
        Some("java" | "javaalgs4") => name.rsplit_once('.').map(|(stem, _)| stem.to_owned()),
        Some("kotlin") => Some("MainKt".into()),
        _ => None,
    });
    let entry_requested = reference_jvm_driver
        .or(jvm_entry.as_deref())
        .or(driver)
        .or(entry);
    let entry = driver.or(entry).unwrap_or(main);
    let c_or_cpp = data.extensions.iter().any(|x| {
        matches!(
            x.trim_start_matches('.'),
            "c" | "cc" | "cpp" | "cxx" | "c++" | "C"
        )
    });
    let (compile, run, artifact): (Vec<String>, Vec<String>, Option<&str>) = if configured_archive {
        let mut cmd = Vec::new();
        if let Some(value) = entry_requested {
            cmd.extend(["/usr/bin/env".into(), format!("ENTRY_POINT={value}")]);
        }
        let runtime_memory = data
            .memory_limit_mib
            .map(|x| x.saturating_mul(1024))
            .unwrap_or(
                (limit.get("memory").and_then(Value::as_f64).unwrap_or(256.0) * 1024.0) as i64,
            );
        cmd.extend([
            "./.domjudge-compile/run".into(),
            "program".into(),
            runtime_memory.to_string(),
        ]);
        cmd.extend(compiler_files.iter().map(|s| {
            if s.starts_with('-') {
                format!("./{s}")
            } else {
                (*s).to_owned()
            }
        }));
        (cmd, vec!["./program".into()], Some("program"))
    } else if c_or_cpp {
        let cpp = data.extensions.iter().any(|x| {
            matches!(
                x.trim_start_matches('.'),
                "cc" | "cpp" | "cxx" | "c++" | "C"
            )
        });
        let mut cmd = vec![
            if cpp { "/usr/bin/g++" } else { "/usr/bin/gcc" }.into(),
            "-O2".into(),
        ];
        cmd.extend(
            staged
                .iter()
                .filter(|file| {
                    let ext = file.name.rsplit_once('.').map(|(_, e)| e);
                    matches!(ext, Some("c" | "cpp" | "cc" | "cxx" | "c++" | "C"))
                })
                .map(|f| format!("./{}", f.name)),
        );
        cmd.extend(["-o".into(), "program".into()]);
        (cmd, vec!["./program".into()], Some("program"))
    } else if data
        .extensions
        .iter()
        .any(|x| x.trim_start_matches('.') == "py")
    {
        interpreter_files = true;
        (
            vec!["/bin/true".into()],
            vec!["/usr/bin/python3".into(), format!("./{entry}")],
            None,
        )
    } else {
        return Err(Error(
            StatusCode::NOT_IMPLEMENTED,
            "toolchain_not_configured",
        ));
    };
    let limit_f = |name: &str, d: f64| {
        limit
            .get(name)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(d)
    };
    let cpu = (limit_f("time_limit", 1.0) * data.time_factor * 1000.0)
        .ceil()
        .clamp(1.0, (i64::MAX / 4) as f64) as i64;
    let memory = data
        .memory_limit_mib
        .map(|x| x.saturating_mul(1024))
        .unwrap_or((limit_f("memory", 256.0) * 1024.0) as i64);
    let output = data
        .output_limit_mib
        .map(|x| x.saturating_mul(1024))
        .unwrap_or((limit_f("output", 64.0) * 1024.0) as i64);
    let testcase_files = staged
        .iter()
        .filter(|file| {
            interpreter_files || (!configured_archive && has_includes && file.name != "program")
        })
        .collect::<Vec<_>>();
    let compile_limits = ScriptLimits::compile(limit)?;
    let checker_limits = (data.validation_mode != "default")
        .then(|| ScriptLimits::checker(limit))
        .transpose()?;
    let comp = json!({"command":compile,"files":staged,"artifact_name":artifact,"compile_archive_sha256":configured_archive.then_some(&data.compile_exec_hash),
        "limits":compile_limits});
    let mut tasks = vec![TaskSpec {
        id: Uuid::now_v7(),
        kind: "compile",
        testcase_id: None,
        ordinal: 0,
        status: "pending",
        payload: comp,
    }];
    let rows = data.testcases.as_array().ok_or(Error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "invalid_problem_manifest",
    ))?;
    if rows.is_empty() {
        return Err(Error(StatusCode::BAD_REQUEST, "problem_has_no_testcases"));
    }
    for (i, test) in rows.iter().enumerate() {
        let id = test["id"]
            .as_str()
            .ok_or(Error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "invalid_problem_manifest",
            ))?
            .to_owned();
        let input = test["input"]["sha256"].as_str().ok_or(Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_problem_manifest",
        ))?;
        let output_hash = test["answer"]["sha256"].as_str().ok_or(Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_problem_manifest",
        ))?;
        let options = case_options::resolve(manifest, &id, test["group"].as_str())?;
        let own_flags = options.validator_args;
        let command = run
            .iter()
            .map(String::as_str)
            .chain(options.args)
            .collect::<Vec<_>>();
        let compare = compare_options(&own_flags);
        let checker = match checker_limits.as_ref() {
            None => Value::Null,
            Some(policy) => {
                checker_payload(&data.validation_mode, limit, policy, manifest, &own_flags)?
            }
        };
        let mut payload = json!({"command":command,"runtime_profile":runtime_profile,"files":testcase_files,"input_sha256":input,"answer_sha256":output_hash,"group":test["group"],"sample":test["sample"].as_bool().unwrap_or(false),"artifact_is_archive":configured_archive,"checker":checker,"compare":compare,
            "limits":{"cpu_ms":cpu,"wall_ms":(cpu*3).max(1000),"memory_kib":memory,"output_kib":output,"processes":32}});
        if !options.files.is_empty() {
            payload["testcase_files"] = json!(options.files);
        }
        tasks.push(TaskSpec {
            id: Uuid::now_v7(),
            kind: "testcase",
            testcase_id: Some(id),
            ordinal: i + 1,
            status: "blocked",
            payload,
        });
    }
    Ok(tasks)
}

fn compare_options(flags: &[&str]) -> Value {
    let tolerance = |arg: &str| {
        flags
            .windows(2)
            .find(|p| p[0] == arg)
            .and_then(|p| p[1].parse::<f64>().ok())
    };
    json!({"case_sensitive":flags.contains(&"case_sensitive"),"space_sensitive":flags.contains(&"space_change_sensitive"),
      "float_absolute":tolerance("float_absolute_tolerance").or_else(|| tolerance("float_tolerance")),
      "float_relative":tolerance("float_relative_tolerance").or_else(|| tolerance("float_tolerance"))})
}

fn checker_payload(
    mode: &str,
    limits: &Value,
    policy: &ScriptLimits,
    manifest: &Value,
    flags: &[&str],
) -> Result<Value, Error> {
    let mode = match mode {
        "interactive" => "interactive",
        "multi-pass" | "multi_pass" => "multi_pass",
        "custom" => "custom",
        _ => {
            return Err(Error(
                StatusCode::NOT_IMPLEMENTED,
                "problem_checker_not_configured",
            ))
        }
    };
    let blobs = manifest["output_validators"].as_array().ok_or(Error(
        StatusCode::NOT_IMPLEMENTED,
        "problem_checker_not_configured",
    ))?;
    let path = |i: usize| blobs[i]["path"].as_str().unwrap_or("");
    let executable = |i: usize| blobs[i]["executable"].as_bool().unwrap_or(false);
    let indices = 0..blobs.len();
    let picked = indices
        .clone()
        .find(|&i| path(i).ends_with("/build"))
        .or_else(|| indices.clone().find(|&i| path(i).ends_with("/run")))
        .or_else(|| indices.clone().find(|&i| path(i).ends_with(".py")))
        .or_else(|| {
            indices.clone().find(|&i| {
                [".cc", ".cpp", ".cxx", ".c"]
                    .iter()
                    .any(|ext| path(i).ends_with(ext))
            })
        })
        .or_else(|| indices.clone().find(|&i| executable(i)))
        .ok_or(Error(
            StatusCode::NOT_IMPLEMENTED,
            "problem_checker_build_required",
        ))?;
    let selected = path(picked);
    let (parent, name) = selected.rsplit_once('/').ok_or(BAD)?;
    let grouped = parent != "output_validators";
    let prefix = format!("{parent}/");
    let find_files = || {
        indices.clone().filter(|&i| {
            path(i)
                .strip_prefix(&prefix)
                .is_some_and(|rel| grouped || i == picked || !rel.contains('/'))
        })
    };
    let selected_file = format!("./.validator-assets/{name}");
    let build_cmd: Option<Vec<String>>;
    let command: Vec<String>;
    if name == "build" {
        build_cmd = Some(
            ["/bin/sh", "-c", "cd .validator-assets && exec ./build"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        );
        command = vec!["./.validator-assets/run".into()];
    } else if name.ends_with(".py") {
        build_cmd = None;
        command = vec!["/usr/bin/python3".into(), selected_file];
    } else if [".cc", ".cpp", ".cxx", ".c"]
        .iter()
        .any(|ext| name.ends_with(ext))
    {
        let mut compile = vec![
            if name.ends_with(".c") {
                "/usr/bin/gcc"
            } else {
                "/usr/bin/g++"
            }
            .into(),
            "-O2".into(),
        ];
        compile.extend(find_files().filter_map(|i| {
            let rel = path(i).strip_prefix(&prefix)?;
            [".cc", ".cpp", ".cxx", ".c"]
                .iter()
                .any(|ext| rel.ends_with(ext))
                .then(|| format!("./.validator-assets/{rel}"))
        }));
        compile.extend(["-o".into(), "./checker".into()]);
        build_cmd = Some(compile);
        command = vec!["./checker".into()];
    } else {
        build_cmd = None;
        command = vec![selected_file];
    }
    let files=find_files().map(|i|json!({"name":format!(".validator-assets/{}",path(i).strip_prefix(&prefix).unwrap_or_default()),
        "sha256":blobs[i]["sha256"],"executable":executable(i)||i==picked})).collect::<Vec<_>>();
    Ok(
        json!({"command":command,"files":files,"build_command":build_cmd,"mode":mode,"args":flags,
        "max_passes":limits.get("validation_passes").and_then(Value::as_u64).unwrap_or(2),
        "limits":policy}),
    )
}

#[utoipa::path(post, path = "/api/judging/source", request_body(content = String, content_type = "application/octet-stream"), responses((status = 201, description = "Judging request completed", body = Object)))]
pub async fn upload(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    bytes: Bytes,
) -> Result<Response, Error> {
    let user = actor(&auth)?;
    if !jury(&auth) && !auth.has(Role::Team) {
        return Err(FORBIDDEN);
    }
    let (hash, size) = store_source(&app, user, bytes).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"sha256":hash,"size_bytes":size})),
    )
        .into_response())
}

async fn store_source(app: &App, user: Uuid, bytes: Bytes) -> Result<(String, i32), Error> {
    if bytes.len() > MAX_SOURCE {
        return Err(Error(StatusCode::PAYLOAD_TOO_LARGE, "invalid_source_size"));
    }
    let size = bytes.len() as i32;
    let hash = hex::encode(Sha256::digest(&bytes));
    put_source_blob(app.store()?, &hash, bytes, app.oss_source_uploads).await?;
    sqlx::query("INSERT INTO submission_blobs(user_id,sha256,size_bytes) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
        .bind(user).bind(&hash).bind(size).execute(&app.pool).await?;
    Ok((hash, size))
}

pub(super) async fn put_source_blob(
    storage: &dyn object_store::ObjectStore,
    hash: &str,
    bytes: Bytes,
    oss: bool,
) -> Result<(), object_store::Error> {
    if oss {
        // OSS PutObject rejects If-None-Match. The caller computed this key from
        // exactly these bytes, so retries of the same digest write identical data.
        return storage.put(&key(hash), bytes.into()).await.map(|_| ());
    }
    match storage
        .put_opts(
            &key(hash),
            bytes.into(),
            PutOptions {
                mode: PutMode::Create,
                ..Default::default()
            },
        )
        .await
    {
        Ok(_)
        | Err(object_store::Error::AlreadyExists { .. })
        | Err(object_store::Error::Precondition { .. }) => Ok(()),
        Err(err) => Err(err),
    }
}

enum Receipt {
    Accepted(StatusCode, Value),
    Paused,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
struct SubmissionError {
    error: String,
}

#[utoipa::path(post, path = "/api/judging/submissions", request_body = Submission, responses((status = 201, description = "Judging request completed", body = Object), (status = 400, description = "Invalid submission, including entry_point_required if the problem has no driver and the language needs an entry point", body = inline(SubmissionError)), (status = 403, description = "Submission is forbidden or intake is temporarily paused (submissions_paused)", body = inline(SubmissionError)), (status = 429, description = "Team submission interval has not elapsed")))]
pub async fn accept(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Json(input): Json<Submission>,
) -> Result<Response, Error> {
    let user = actor(&auth)?;
    if !auth.has(Role::Team) && !jury(&auth) {
        return Err(FORBIDDEN);
    }
    match admit(&app, user, input).await? {
        Receipt::Accepted(status, row) => Ok((status, Json(row)).into_response()),
        Receipt::Paused => Err(Error(StatusCode::FORBIDDEN, "submissions_paused")),
    }
}

async fn admit(app: &App, user: Uuid, input: Submission) -> Result<Receipt, Error> {
    let mut names = HashSet::new();
    if input.files.is_empty()
        || input.files.len() > MAX_FILES
        || input
            .files
            .iter()
            .any(|x| !filename(&x.name) || !digest(&x.sha256) || !names.insert(&x.name))
    {
        return Err(BAD);
    }
    let files_json = serde_json::to_value(&input.files).map_err(|_| BAD)?;
    if let Some(id) = input.id {
        if let Some(old) = identical_submission(app, user, id, &input, &files_json).await? {
            return Ok(Receipt::Accepted(StatusCode::OK, old));
        }
    }
    let seen: (i64, i64) = sqlx::query_as(
        "SELECT count(b.sha256),COALESCE(sum(b.size_bytes),0) FROM unnest($2::text[]) x(hash) LEFT JOIN submission_blobs b ON b.sha256=x.hash AND b.user_id=$1")
        .bind(user).bind(input.files.iter().map(|f|f.sha256.as_str()).collect::<Vec<_>>()).fetch_one(&app.pool).await?;
    if seen.0 != input.files.len() as i64 || seen.1 > MAX_SOURCE as i64 {
        return Err(BAD);
    }
    let ctx:Context=sqlx::query_as(r#"
        SELECT contest_team_receipt_status(c, now()) AS receipt_status,
               t.id AS team_id,v.id AS version_id,COALESCE(cp.lazy_eval_override,false) AS lazy,
               v.testcases,v.limits,v.validation_mode,v.manifest_hash,l.compile_exec_hash,l.entry_point_required,l.name AS language_name,l.extensions,
               l.time_factor,l.memory_limit_mib,l.output_limit_mib
        FROM contest_problems cp JOIN contests c ON c.id=cp.contest_id
             JOIN teams t ON t.contest_id=c.id AND t.user_id=$4 JOIN problems p ON p.id=cp.problem_id
             JOIN problem_versions v ON v.id=p.active_version_id JOIN languages l ON l.id=$3
        WHERE c.id=$1 AND cp.problem_id=$2 AND l.allow_submit
        ORDER BY t.id LIMIT 1"#)
        .bind(input.contest_id).bind(input.problem_id).bind(input.language_id).bind(user).fetch_optional(&app.pool).await?.ok_or(FORBIDDEN)?;
    match ctx.receipt_status.as_str() {
        "open" => (),
        "paused" => return Ok(Receipt::Paused),
        _ => return Err(FORBIDDEN),
    }
    let mut manifest = Value::Null;
    if ctx.validation_mode != "default" || app.store.is_some() {
        let bytes = app
            .store()?
            .get(&key(&ctx.manifest_hash))
            .await?
            .bytes()
            .await?;
        manifest = serde_json::from_slice(&bytes).map_err(|_| {
            Error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "invalid_problem_manifest",
            )
        })?;
    }
    let specs = serde_json::to_value(work_for(
        &ctx,
        &input.files,
        input.entry_point.as_deref(),
        &manifest,
    )?)
    .map_err(|_| BAD)?;
    let id = input.id.unwrap_or_else(Uuid::now_v7);
    // The quota, submission and generated work all succeed or roll back together.
    let result: Result<Option<Value>, sqlx::Error> = sqlx::query_scalar(r#"
       WITH quota AS (
         INSERT INTO submission_rate(contest_id,team_id,accepted_at)
         SELECT $2,$5,clock_timestamp() WHERE $15::double precision > 0
         ON CONFLICT(contest_id,team_id) DO UPDATE SET accepted_at=clock_timestamp()
         WHERE submission_rate.accepted_at + make_interval(secs=>$15) <= clock_timestamp()
         RETURNING true
       ), accepted AS (
         INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,entry_point,files_manifest,active_judging_id)
         SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10 WHERE $15=0 OR EXISTS(SELECT FROM quota)
         RETURNING *
       ), judging AS (
         INSERT INTO judgings(id,submission_id,lazy,score_config) SELECT $10,id,$11,$14 FROM accepted RETURNING id
       ), tasks AS (
         INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload)
         SELECT t.id,j.id,t.kind,t.testcase_id,t.ordinal,t.status,t.payload FROM judging j
         CROSS JOIN jsonb_to_recordset($12::jsonb) AS t(id uuid,kind text,testcase_id text,ordinal integer,status text,payload jsonb)
       ), event AS (
         INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
         SELECT $13,contest_id,'submissions',id,'create',
                jsonb_build_object('id',id,'team_id',team_id,'problem_id',problem_id,'language_id',language_id,'created_at',created_at)
         FROM accepted
       )
       SELECT to_jsonb(a) FROM accepted a"#)
        .bind(id).bind(input.contest_id).bind(input.problem_id).bind(ctx.version_id).bind(ctx.team_id).bind(user)
        .bind(input.language_id).bind(&input.entry_point).bind(&files_json).bind(Uuid::now_v7()).bind(ctx.lazy)
        .bind(specs).bind(Uuid::now_v7()).bind(crate::scoring::config(&manifest))
        .bind(f64::from(app.submission_interval_seconds)).fetch_optional(&app.pool).await;
    let rejection = match result {
        Ok(Some(row)) => return Ok(Receipt::Accepted(StatusCode::CREATED, row)),
        Ok(None) => Error(StatusCode::TOO_MANY_REQUESTS, "submission_rate_limit"),
        Err(err)
            if err.as_database_error().is_some_and(|e| {
                e.is_unique_violation() && e.constraint() == Some("submissions_pkey")
            }) =>
        {
            CONFLICT
        }
        Err(err) => return Err(err.into()),
    };
    // A concurrent identical retry may have committed while this SQL was waiting.
    if let Some(id) = input.id {
        if let Some(old) = identical_submission(app, user, id, &input, &files_json).await? {
            return Ok(Receipt::Accepted(StatusCode::OK, old));
        }
    }
    Err(rejection)
}

async fn identical_submission(
    app: &App,
    user: Uuid,
    id: Uuid,
    input: &Submission,
    files: &Value,
) -> Result<Option<Value>, Error> {
    let old: Option<Value> =
        sqlx::query_scalar("SELECT to_jsonb(s) FROM submissions s WHERE s.id=$1")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?;
    if let Some(old) = &old {
        if old["user_id"] != json!(user)
            || old["contest_id"] != json!(input.contest_id)
            || old["problem_id"] != json!(input.problem_id)
            || old["language_id"] != json!(input.language_id)
            || old["entry_point"] != json!(input.entry_point)
            || &old["files_manifest"] != files
        {
            return Err(CONFLICT);
        }
    }
    Ok(old)
}

#[derive(Serialize, utoipa::ToSchema)]
#[allow(dead_code)]
struct CliForm {
    problem: String,
    language: String,
    entry_point: Option<String>,
    #[serde(rename = "code[]")]
    #[schema(value_type=Vec<String>, format=Binary)]
    code: Vec<Vec<u8>>,
}
#[utoipa::path(post, path="/api/contests/{id}/submissions", params(("id" = String, Path)),
 request_body(content=CliForm,content_type="multipart/form-data"),
 responses((status=200, description="Native DOMjudge submission receipt",body=Object),
           (status=400, description="Submissions for contest temporarily disabled",body=Object),
           (status=429, description="Team submission interval has not elapsed")))]
pub async fn native_submit(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(contest): Path<String>,
    mut form: Multipart,
) -> Result<Response, Error> {
    let user = actor(&auth)?;
    if !auth.has(Role::Team) && !jury(&auth) {
        return Err(FORBIDDEN);
    }
    let mut files = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0usize;
    let (mut problem, mut language, mut entry) = (None, None, None);
    while let Some(field) = form.next_field().await.map_err(|_| BAD)? {
        match field.name() {
            Some("code[]") => {
                let name = field.file_name().ok_or(BAD)?.to_owned();
                if files.len() >= MAX_FILES || !filename(&name) || !names.insert(name.clone()) {
                    return Err(BAD);
                }
                let bytes = field.bytes().await.map_err(|_| BAD)?;
                total = total.saturating_add(bytes.len());
                if total > MAX_SOURCE {
                    return Err(Error(StatusCode::PAYLOAD_TOO_LARGE, "invalid_source_size"));
                }
                files.push((name, bytes));
            }
            Some("problem") => problem = Some(field.text().await.map_err(|_| BAD)?),
            Some("language") => language = Some(field.text().await.map_err(|_| BAD)?),
            Some("entry_point") => entry = Some(field.text().await.map_err(|_| BAD)?),
            _ => (),
        }
    }
    if files.is_empty() {
        return Err(BAD);
    }
    let ids: Option<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        r#"
      SELECT c.id,p.id,l.id FROM contests c JOIN contest_problems cp ON cp.contest_id=c.id
          JOIN problems p ON p.id=cp.problem_id CROSS JOIN languages l
      WHERE (c.external_id=$1 OR c.id::text=$1)
        AND (p.external_id=$2 OR p.id::text=$2 OR cp.short_name=$2)
        AND (l.id::text=$3 OR l.name=$3 OR $3=ANY(l.extensions))
      ORDER BY (c.id::text=$1) DESC,(p.id::text=$2) DESC,(l.id::text=$3) DESC LIMIT 1"#,
    )
    .bind(contest)
    .bind(problem.ok_or(BAD)?)
    .bind(language.ok_or(BAD)?)
    .fetch_optional(&app.pool)
    .await?;
    let (contest_id, problem_id, language_id) = ids.ok_or(NOT_FOUND)?;
    let mut sources = Vec::with_capacity(files.len());
    for (name, bytes) in files {
        let (sha256, _) = store_source(&app, user, bytes).await?;
        sources.push(Source { name, sha256 });
    }
    let result = admit(
        &app,
        user,
        Submission {
            id: None,
            contest_id,
            problem_id,
            language_id,
            entry_point: entry,
            files: sources,
        },
    )
    .await
    .map_err(|err| match err {
        Error(StatusCode::BAD_REQUEST, "entry_point_required") => BAD,
        err => err,
    })?;
    Ok(match result {
        Receipt::Accepted(_, row) => {
            Json(json!({"id":row["id"],"time":row["created_at"]})).into_response()
        }
        Receipt::Paused => (
            StatusCode::BAD_REQUEST,
            Json(json!({"code":400,"message":"Submissions for contest (temporarily) disabled"})),
        )
            .into_response(),
    })
}

// Receipt time and the contest's scoring deadline determine the Team verdict view.
pub(crate) const LATE_SQL: &str =
    "(s.scope_type='contest' AND COALESCE(s.created_at >= c.end_time, false))";
pub(crate) const SHOW_LATE_SQL: &str = "COALESCE(pref.team_show_late_result,false)";
pub(crate) const JUDGING_STATUS_SQL: &str =
    "CASE WHEN j.status='pending' AND compile.first_claim_at IS NOT NULL THEN 'running' ELSE j.status END";

#[utoipa::path(get, path = "/api/judging/submissions", params(("contest_id" = Option<Uuid>, Query), ("team_id" = Option<Uuid>, Query), ("problem_id" = Option<Uuid>, Query), ("language_id" = Option<Uuid>, Query)), responses((status = 200, description = "Judging request completed", body = [Object])))]
pub async fn list(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Query(f): Query<Filter>,
) -> Result<Json<Vec<Value>>, Error> {
    let user = actor(&auth)?;
    let sql = format!(
        r#"
        SELECT to_jsonb(s) || jsonb_build_object('late',{LATE_SQL},'verdict',j.verdict,'score',j.score,'status',{JUDGING_STATUS_SQL})
        FROM submissions s LEFT JOIN contests c ON c.id=s.contest_id
        LEFT JOIN judging_contest_settings pref ON pref.contest_id=s.contest_id
        LEFT JOIN judgings j ON j.id=s.active_judging_id AND ($1 OR NOT {LATE_SQL} OR {SHOW_LATE_SQL})
        LEFT JOIN judge_tasks compile ON compile.judging_id=j.id AND compile.testcase_id IS NULL
        WHERE ($1 OR (s.user_id=$2 AND s.scope_type<>'reference'))
          AND ($3::uuid IS NULL OR s.contest_id=$3) AND ($4::uuid IS NULL OR s.team_id=$4)
          AND ($5::uuid IS NULL OR s.problem_id=$5) AND ($6::uuid IS NULL OR s.language_id=$6)
        ORDER BY s.created_at DESC,s.id DESC LIMIT 250"#,
    );
    let rows = sqlx::query_scalar(&sql)
        .bind(jury(&auth))
        .bind(user)
        .bind(f.contest_id)
        .bind(f.team_id)
        .bind(f.problem_id)
        .bind(f.language_id)
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(rows))
}

#[utoipa::path(get, path = "/api/judging/submissions/{id}/source/{sha256}", params(("id" = Uuid, Path), ("sha256" = String, Path)), responses((status = 200, description = "Judging request completed", body = String)))]
pub async fn source(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path((id, hash)): Path<(Uuid, String)>,
) -> Result<Response, Error> {
    let user = actor(&auth)?;
    if !digest(&hash) {
        return Err(NOT_FOUND);
    }
    let yes:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM submissions s CROSS JOIN jsonb_array_elements(s.files_manifest) f WHERE s.id=$1 AND ($2 OR (s.user_id=$3 AND s.scope_type<>'reference')) AND f->>'sha256'=$4)")
        .bind(id).bind(jury(&auth)).bind(user).bind(&hash).fetch_one(&app.pool).await?;
    if !yes {
        return Err(NOT_FOUND);
    }
    let bytes = app.store()?.get(&key(&hash)).await?.bytes().await?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct Validity {
    valid: bool,
}
#[derive(Deserialize, utoipa::ToSchema)]
pub struct Override {
    verdict: Verdict,
}
#[utoipa::path(patch, path = "/api/judging/submissions/{id}/validity", request_body = Validity, params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
pub async fn validity(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<Validity>,
) -> Result<StatusCode, Error> {
    jury_actor(&auth)?;
    let updated:bool=sqlx::query_scalar(r#"WITH change AS (UPDATE submissions SET valid=$2 WHERE id=$1 RETURNING *)
      INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
      SELECT $3,contest_id,'submissions',id,'update',jsonb_build_object('id',id,'valid',valid) FROM change RETURNING true"#)
      .bind(id).bind(body.valid).bind(Uuid::now_v7()).fetch_optional(&app.pool).await?.unwrap_or(false);
    if updated {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(NOT_FOUND)
    }
}
#[utoipa::path(patch, path = "/api/judging/submissions/{id}/verdict", request_body = Override, params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
pub async fn override_verdict(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(body): Json<Override>,
) -> Result<StatusCode, Error> {
    let user = jury_actor(&auth)?;
    let ok:Option<bool>=sqlx::query_scalar(r#"
      WITH change AS (
        UPDATE judgings j SET verdict=$2 FROM submissions s WHERE s.id=$1 AND j.id=s.active_judging_id AND j.status='done'
        RETURNING j.id,s.id AS submission_id,s.contest_id
      ), audit AS (
        INSERT INTO audit_logs(id,actor_id,action,target_id,payload)
        SELECT $3,$4,'override_verdict',submission_id,jsonb_build_object('verdict',$2::text) FROM change
      )
      INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
      SELECT $5,contest_id,'judgings',id,'update',jsonb_build_object('id',id,'submission_id',submission_id,'verdict',$2::text)
      FROM change RETURNING true"#).bind(id).bind(body.verdict.code()).bind(Uuid::now_v7()).bind(user)
      .bind(Uuid::now_v7()).fetch_optional(&app.pool).await?;
    if ok.is_some() {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(CONFLICT)
    }
}
#[utoipa::path(post, path = "/api/judging/submissions/{id}/full", params(("id" = Uuid, Path)), responses((status = 204, description = "Judging request completed")))]
pub async fn full(
    State(app): State<App>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Error> {
    jury_actor(&auth)?;
    let ok: bool = sqlx::query_scalar("SELECT expand_full_judging($1)")
        .bind(id)
        .fetch_one(&app.pool)
        .await?;
    if ok {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(CONFLICT)
    }
}

/// Schedule the reference submissions bundled with an immutable problem version.
/// The caller is the problems module, after it publishes the package and its blobs.
pub async fn schedule_reference_submissions(
    pool: &sqlx::PgPool,
    store: &dyn object_store::ObjectStore,
    actor: Uuid,
    problem: Uuid,
    version: Uuid,
    manifest: &Value,
) -> Result<usize, String> {
    schedule_refs(pool, store, actor, problem, version, manifest)
        .await
        .map_err(|e| e.1.to_owned())
}

async fn schedule_refs(
    pool: &sqlx::PgPool,
    store: &dyn object_store::ObjectStore,
    actor: Uuid,
    problem: Uuid,
    version: Uuid,
    manifest: &Value,
) -> Result<usize, Error> {
    let refs = manifest
        .get("reference_submissions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut staged = Vec::new();
    let portable = manifest["version"].as_str() == Some("2025-09");
    for reference in refs {
        let Some(path) = reference.get("path").and_then(Value::as_str) else {
            return Err(BAD);
        };
        let prefix = format!("{path}/");
        let mut files = Vec::new();
        for file in reference["files"].as_array().ok_or(BAD)? {
            let raw = file["path"].as_str().ok_or(BAD)?;
            let name = if portable {
                raw.strip_prefix(&prefix)
                    .or_else(|| (raw == path).then(|| raw.rsplit('/').next()).flatten())
                    .ok_or(BAD)?
            } else {
                raw.rsplit('/').next().ok_or(BAD)?
            };
            let hash = file["sha256"].as_str().ok_or(BAD)?;
            if !name.split('/').all(filename) || !digest(hash) {
                return Err(BAD);
            }
            files.push(Source {
                name: name.to_owned(),
                sha256: hash.to_owned(),
            });
        }
        let Some(first) = files.first() else {
            continue;
        };
        let requested_language = portable.then(|| reference["language"].as_str()).flatten();
        let requested_file = portable.then(|| reference["main_file"].as_str()).flatten();
        let extensions = files
            .iter()
            .filter_map(|f| f.name.rsplit_once('.').map(|(_, s)| s))
            .collect::<Vec<_>>();
        let candidates: Vec<(Uuid, Value)> = sqlx::query_as(r#"
          SELECT l.id,jsonb_build_object('team_id',$4::uuid,'version_id',v.id,'lazy',false,
            'testcases',v.testcases,'limits',v.limits,'validation_mode',v.validation_mode,'manifest_hash',v.manifest_hash,
            'compile_exec_hash',l.compile_exec_hash,'entry_point_required',l.entry_point_required,'language_name',l.name,
            'extensions',l.extensions,'time_factor',l.time_factor,'memory_limit_mib',l.memory_limit_mib,
            'output_limit_mib',l.output_limit_mib)
          FROM languages l CROSS JOIN problem_versions v WHERE v.id=$2 AND v.problem_id=$1
            AND ($5::text IS NOT NULL OR EXISTS(SELECT FROM unnest(l.extensions) x(ext) WHERE trim(leading '.' from x.ext)=ANY($3::text[])))
          ORDER BY l.allow_submit DESC,l.id LIMIT CASE WHEN $5 IS NULL THEN 1 ELSE NULL END"#)
            .bind(problem).bind(version).bind(extensions).bind(actor).bind(requested_language)
            .fetch_all(pool).await?;
        let mut found = None;
        for (language, data) in candidates {
            let ctx: Context = serde_json::from_value(data).map_err(|_| BAD)?;
            let canonical = included_files::language_code(&ctx.language_name, &ctx.extensions);
            if requested_language.is_none_or(|name| {
                Some(name) == canonical || name.eq_ignore_ascii_case(&ctx.language_name)
            }) {
                found = Some((language, ctx, canonical));
                break;
            }
        }
        let Some((language, ctx, code)) = found else {
            continue;
        };
        let includes = included_files::resolve(manifest, &ctx.language_name, &ctx.extensions)?;
        let mut jvm_driver = None;
        let entry = if portable {
            match (includes.driver, requested_file) {
                (Some(_), Some(_)) => {
                    return Err(Error(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "reference_main_file_conflicts_with_driver",
                    ))
                }
                (Some(driver), None) => {
                    if let Some(file) = includes.files.get(driver) {
                        jvm_driver = reference_jvm_class(store, driver, file.sha256, code).await?;
                    }
                    None
                }
                (None, requested) => {
                    let file = match requested {
                        Some(name) => files.iter().find(|file| file.name == name).ok_or(BAD)?,
                        None => inferred_reference_file(&files, &ctx.extensions, code)?,
                    };
                    Some(
                        match reference_jvm_class(store, &file.name, &file.sha256, code).await? {
                            Some(class) => class,
                            None => file.name.clone(),
                        },
                    )
                }
            }
        } else {
            Some(first.name.clone())
        };
        let mut specs = match build_work(
            &ctx,
            &files,
            entry.as_deref(),
            manifest,
            includes,
            jvm_driver.as_deref(),
        ) {
            Ok(specs) => specs,
            Err(Error(StatusCode::NOT_IMPLEMENTED, _)) => continue,
            Err(err) => return Err(err),
        };
        if let Some(values) = reference.get("message_expectations") {
            let rules = Vec::<MessageExpectation>::deserialize(values).map_err(|_| BAD)?;
            let by_case = by_testcase(&rules);
            for spec in &mut specs {
                if let Some(probes) = spec
                    .testcase_id
                    .as_deref()
                    .and_then(|case| by_case.get(case))
                {
                    spec.payload["judge_message_probes"] =
                        json!(probes.iter().map(|(_, needle)| *needle).collect::<Vec<_>>());
                }
            }
        }
        staged.push(json!({"id":Uuid::now_v7(),"judging_id":Uuid::now_v7(),"language_id":language,
            "files_manifest":files,"entry_point":entry,"reference_path":path,"expected_verdicts":reference["expected_verdicts"],"tasks":specs}));
    }
    let count:i64=sqlx::query_scalar(r#"
      WITH recipe AS MATERIALIZED(
        SELECT * FROM jsonb_to_recordset($1::jsonb) x(id uuid,judging_id uuid,language_id uuid,files_manifest jsonb,
          entry_point text,reference_path text,expected_verdicts jsonb,tasks jsonb)
      ), accepted AS (
        INSERT INTO submissions(id,scope_type,problem_id,problem_version_id,user_id,language_id,
           entry_point,files_manifest,active_judging_id,reference_path,expected_verdicts)
        SELECT id,'reference',$2,$3,$4,language_id,entry_point,files_manifest,judging_id,reference_path,expected_verdicts
        FROM recipe ON CONFLICT (problem_version_id,reference_path) WHERE reference_path IS NOT NULL DO NOTHING
        RETURNING id,active_judging_id
      ), judging AS (
        INSERT INTO judgings(id,submission_id,priority,score_config) SELECT active_judging_id,id,10,$5 FROM accepted RETURNING id
      ), inserted_tasks AS (
        INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload)
        SELECT t.id,j.id,t.kind,t.testcase_id,t.ordinal,t.status,t.payload FROM recipe r
        JOIN judging j ON j.id=r.judging_id
        CROSS JOIN LATERAL jsonb_to_recordset(r.tasks) t(id uuid,kind text,testcase_id text,ordinal integer,status text,payload jsonb)
      )
      SELECT count(*) FROM accepted"#).bind(json!(staged)).bind(problem).bind(version).bind(actor).bind(crate::scoring::config(manifest)).fetch_one(pool).await?;
    Ok(count as usize)
}

fn inferred_reference_file<'a>(
    files: &'a [Source],
    extensions: &[String],
    code: Option<&str>,
) -> Result<&'a Source, Error> {
    let mut candidates = files.iter().filter(|file| {
        file.name
            .rsplit('/')
            .next()
            .and_then(|base| base.rsplit_once('.'))
            .is_some_and(|(stem, ext)| {
                stem.eq_ignore_ascii_case("main")
                    && included_files::language_file(ext, extensions, code)
            })
    });
    match (candidates.next(), candidates.next()) {
        (Some(_), Some(_)) => Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "multiple_reference_main_files",
        )),
        (Some(file), None) => Ok(file),
        _ => files.iter().min_by(|a, b| a.name.cmp(&b.name)).ok_or(BAD),
    }
}

async fn reference_jvm_class(
    store: &dyn object_store::ObjectStore,
    filename: &str,
    digest: &str,
    code: Option<&str>,
) -> Result<Option<String>, Error> {
    if !matches!(code, Some("java" | "javaalgs4" | "kotlin")) {
        return Ok(None);
    }
    let class = reference_entry_point(filename, code);
    let source = store.get(&key(digest)).await?.bytes().await?;
    Ok(Some(jvm_reference_entry(
        &class,
        &source,
        code == Some("kotlin"),
    )))
}

fn reference_entry_point(file: &str, code: Option<&str>) -> String {
    let base = file.rsplit('/').next().unwrap_or(file);
    match code {
        Some("java" | "javaalgs4") => base.strip_suffix(".java").unwrap_or(base).to_owned(),
        Some("kotlin") => {
            let Some(stem) = base.strip_suffix(".kt") else {
                return file.to_owned();
            };
            let mut chars = stem.chars();
            let Some(first) = chars.next() else {
                return file.to_owned();
            };
            format!("{}{}Kt", first.to_uppercase(), chars.as_str())
        }
        _ => file.to_owned(),
    }
}

// Runtime class names follow the declaration, not the archive's directories.
fn jvm_reference_entry(default_class: &str, source: &[u8], kotlin: bool) -> String {
    let Ok(mut heading) = std::str::from_utf8(source) else {
        return default_class.to_owned();
    };
    let mut class = default_class;
    loop {
        heading = heading.trim_start_matches('\u{feff}').trim_start();
        if let Some(comment) = heading.strip_prefix("//") {
            heading = comment.split_once('\n').map_or("", |(_, rest)| rest);
        } else if let Some(comment) = heading.strip_prefix("/*") {
            heading = comment.split_once("*/").map_or("", |(_, rest)| rest);
        } else if kotlin && heading.starts_with("@file:") {
            let (annotation, rest) = heading.split_once('\n').unwrap_or((heading, ""));
            if let Some(name) = annotation
                .strip_prefix("@file:JvmName(")
                .and_then(|value| value.trim().strip_prefix('"'))
                .and_then(|value| value.split_once('"').map(|(name, _)| name))
                .filter(|name| !name.is_empty() && name.chars().all(jvm_identifier_char))
            {
                class = name;
            }
            heading = rest;
        } else {
            break;
        }
    }
    let Some(declaration) = heading
        .strip_prefix("package")
        .filter(|rest| rest.chars().next().is_some_and(char::is_whitespace))
    else {
        return class.to_owned();
    };
    let package = if kotlin {
        declaration
            .trim_start()
            .lines()
            .next()
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
    } else {
        declaration
            .split_once(';')
            .map_or("", |(package, _)| package)
    };
    let package: String = package.split_whitespace().collect();
    if package
        .split('.')
        .any(|name| name.is_empty() || !name.chars().all(jvm_identifier_char))
    {
        class.to_owned()
    } else {
        format!("{package}.{class}")
    }
}

fn jvm_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '$')
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_jvm_reference_uses_the_declared_package_and_file_class() {
        assert_eq!(
            jvm_reference_entry(
                "Main",
                b"/* source header */\npackage org.example;\npublic class Main {}",
                false
            ),
            "org.example.Main"
        );
        assert_eq!(
            jvm_reference_entry(
                "ScriptKt",
                b"// source header\n@file:JvmName(\"Portal\")\npackage fixture.demo\nfun main() {}",
                true
            ),
            "fixture.demo.Portal"
        );
        assert_eq!(
            jvm_reference_entry(
                "Main",
                b"public class Main { String s = \"package fake;\"; }",
                false
            ),
            "Main"
        );
    }

    #[test]
    fn legacy_comparator_payload_passes_the_resolved_entry_and_flags() {
        let manifest = json!({
            "legacy_compare_archive": "archive",
            "output_validators": [
                {"path":"output_validators/legacy_compare/data.txt","sha256":"auxiliary","executable":true},
                {"path":"output_validators/legacy_compare/run","sha256":"script","executable":true}
            ]
        });
        let checker = checker_payload(
            "custom",
            &json!({}),
            &ScriptLimits::checker(&json!({})).ok().unwrap(),
            &manifest,
            &["--flag"],
        )
        .unwrap_or_else(|err| panic!("{}: {}", err.0, err.1));
        assert_eq!(checker["command"], json!(["./.validator-assets/run"]));
        assert!(checker["build_command"].is_null());
        assert_eq!(checker["files"][0]["name"], ".validator-assets/data.txt");
        assert_eq!(checker["files"][1]["sha256"], "script");
        assert_eq!(checker["args"], json!(["--flag"]));
    }

    #[test]
    fn legacy_runjury_payload_is_interactive() {
        let manifest = json!({
            "output_validators": [
                {"path":"output_validators/legacy_run/run","sha256":"script","executable":true}
            ]
        });
        let checker = checker_payload(
            "interactive",
            &json!({}),
            &ScriptLimits::checker(&json!({})).ok().unwrap(),
            &manifest,
            &["--fixture"],
        )
        .unwrap_or_else(|err| panic!("{}: {}", err.0, err.1));
        assert_eq!(checker["mode"], "interactive");
        assert_eq!(checker["command"], json!(["./.validator-assets/run"]));
        assert!(checker["build_command"].is_null());
        assert_eq!(
            checker["files"][0],
            json!({"name":".validator-assets/run","sha256":"script","executable":true})
        );
        assert_eq!(checker["args"], json!(["--fixture"]));
    }

    #[test]
    fn compilers_and_verifiers_materialize_from_versioned_blobs() {
        let mut ctx = Context {
            receipt_status: "open".into(),
            team_id: Uuid::nil(),
            version_id: Uuid::nil(),
            lazy: false,
            testcases: json!([{"id":"test-1","group":"data/secret","input":{"sha256":"a"},"answer":{"sha256":"b"}}]),
            limits: json!({"validation_passes":3}),
            validation_mode: "multi-pass".into(),
            manifest_hash: "1".repeat(64),
            compile_exec_hash: "2".repeat(64),
            entry_point_required: true,
            language_name: "Java".into(),
            extensions: vec!["java".into()],
            time_factor: 1.0,
            memory_limit_mib: Some(512),
            output_limit_mib: None,
        };
        let manifest = json!({"output_validators":[
            {"path":"output_validators/checker/check.cpp","sha256":"3".repeat(64)},
            {"path":"output_validators/checker/testlib.h","sha256":"4".repeat(64)}
        ],"validator_flags":["strict"]});
        let files = [Source {
            name: "Main.java".into(),
            sha256: "5".repeat(64),
        }];
        let tasks = work_for(&ctx, &files, Some("Main"), &manifest)
            .ok()
            .unwrap();
        assert_eq!(
            tasks[0].payload["compile_archive_sha256"],
            ctx.compile_exec_hash
        );
        assert_eq!(
            tasks[0].payload["command"],
            json!([
                "/usr/bin/env",
                "ENTRY_POINT=Main",
                "./.domjudge-compile/run",
                "program",
                "524288",
                "Main.java"
            ])
        );
        assert_eq!(tasks[1].payload["artifact_is_archive"], true);
        assert!(tasks[0].payload.get("runtime_profile").is_none());
        assert_eq!(tasks[1].payload["runtime_profile"], "jvm");
        assert_eq!(
            tasks[1].payload["checker"]["build_command"][0],
            "/usr/bin/g++"
        );
        assert_eq!(
            tasks[1].payload["checker"]["files"][1]["name"],
            ".validator-assets/testlib.h"
        );
        assert_eq!(tasks[1].payload["checker"]["max_passes"], 3);
        assert_eq!(tasks[1].payload["checker"]["mode"], "multi_pass");
        ctx.validation_mode = "interactive".into();
        let mut with_driver = manifest.clone();
        with_driver["files"] = json!([{"path":"include/java/Main.java","sha256":"driver"}]);
        let tasks = work_for(&ctx, &files, None, &with_driver).ok().unwrap();
        assert_eq!(tasks[0].payload["command"][1], "ENTRY_POINT=Main");
        assert_eq!(tasks[0].payload["files"][0]["sha256"], "driver");
        ctx.entry_point_required = false;
        let tasks = work_for(&ctx, &files, None, &manifest).ok().unwrap();
        assert_eq!(tasks[1].payload["checker"]["mode"], "interactive");
        ctx.extensions = vec![".kt".into()];
        let tasks = work_for(&ctx, &files, None, &manifest).ok().unwrap();
        assert_eq!(tasks[1].payload["runtime_profile"], "jvm");
        ctx.extensions = vec!["cpp".into()];
        let tasks = work_for(&ctx, &files, None, &manifest).ok().unwrap();
        assert!(tasks[1].payload["runtime_profile"].is_null());
    }
}

#[cfg(test)]
mod oss_tests {
    use super::*;
    use axum::{extract::OriginalUri, http::HeaderMap, routing::put, Router};
    use object_store::aws::{AmazonS3Builder, S3ConditionalPut};

    #[tokio::test]
    async fn oss_digest_put_omits_condition_while_s3_preserves_it() {
        let body = Bytes::from_static(b"int main() {}");
        let hash = hex::encode(Sha256::digest(&body));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mock = Router::new().fallback(put(
            move |uri: OriginalUri, headers: HeaderMap, bytes: Bytes| {
                let tx = tx.clone();
                async move {
                    let conditional = headers.get(header::IF_NONE_MATCH).cloned();
                    tx.send((uri.path().to_owned(), conditional, bytes))
                        .unwrap();
                    ([("etag", "\"fixture\"")], "")
                }
            },
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let store = AmazonS3Builder::new()
            .with_access_key_id("fixture")
            .with_secret_access_key("fixture")
            .with_region("fixture")
            .with_bucket_name("fixture")
            .with_endpoint(endpoint)
            .with_allow_http(true)
            .with_conditional_put(S3ConditionalPut::ETagMatch)
            .build()
            .unwrap();
        for (oss, condition) in [(true, None), (true, None), (false, Some("*"))] {
            put_source_blob(&store, &hash, body.clone(), oss)
                .await
                .unwrap();
            let (path, header, received) = rx.recv().await.unwrap();
            assert_eq!(path, format!("/fixture/blobs/sha256/{hash}"));
            assert_eq!(received, body);
            assert_eq!(header.as_ref().map(|h| h.to_str().unwrap()), condition);
        }
        server.abort();
    }
}
