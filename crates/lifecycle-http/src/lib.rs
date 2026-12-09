use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use futures::Stream;
use lifecycle_core::compile::CompileKind;
use lifecycle_core::groups::{new_id, validate, Group, GroupMember};
use lifecycle_core::workspace::Workspace;
use lifecycle_core::Error;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tower_http::cors::CorsLayer;

mod mcp_admin;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpHttpConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub remote_access: bool,
    pub allowed_hosts: Vec<String>,
    pub bearer_token: String,
}

impl Default for McpHttpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            host: "127.0.0.1".into(),
            port: 39517,
            path: "/mcp".into(),
            remote_access: false,
            allowed_hosts: Vec::new(),
            bearer_token: generate_token(),
        }
    }
}

pub fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !ok {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let mix = nanos ^ (pid << 64) ^ 0x9e37_79b9_7f4a_7c15;
        bytes = mix.to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Default)]
pub struct McpHttpRuntime {
    pub shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    pub running: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub editor_command: String,
    pub notifications: bool,
    pub log_lines: usize,
    pub ready_timeout_ms: u64,
    pub compile_timeout_ms: u64,
    /// "system" | "light" | "dark"
    pub theme: String,
    /// "zh" | "en"
    pub language: String,
    pub mcp_http: McpHttpConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            editor_command: "code -g {file}:{line}".into(),
            notifications: true,
            log_lines: 5000,
            ready_timeout_ms: 120_000,
            compile_timeout_ms: 300_000,
            theme: "system".into(),
            language: "zh".into(),
            mcp_http: McpHttpConfig::default(),
        }
    }
}

pub struct AppState {
    pub ws: Arc<Workspace>,
    pub settings: Mutex<Settings>,
    pub settings_path: PathBuf,
    pub port: u16,
    pub mcp_sessions: Arc<lifecycle_mcp::LocalSessionManager>,
    pub mcp_http_rt: Mutex<McpHttpRuntime>,
}

impl AppState {
    pub fn new(ws: Arc<Workspace>) -> Self {
        let settings_path = home_dir().join(".lifecycle").join("settings.json");
        let mut settings: Settings = std::fs::read_to_string(&settings_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if settings.mcp_http.bearer_token.trim().is_empty() {
            settings.mcp_http.bearer_token = generate_token();
        }
        Self {
            ws,
            settings: Mutex::new(settings),
            settings_path,
            port: 39517,
            mcp_sessions: Arc::new(lifecycle_mcp::LocalSessionManager::default()),
            mcp_http_rt: Mutex::new(McpHttpRuntime::default()),
        }
    }

    pub fn save_settings_file(&self, s: &Settings) -> lifecycle_core::Result<()> {
        if let Some(parent) = self.settings_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(s).map_err(|e| Error::Other(e.to_string()))?;
        std::fs::write(&self.settings_path, text)?;
        Ok(())
    }
}

fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

pub struct ApiError(Error);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let e = self.0;
        let status = match e.code() {
            "NOT_FOUND" => StatusCode::NOT_FOUND,
            "BUSY" => StatusCode::CONFLICT,
            "TIMEOUT" => StatusCode::GATEWAY_TIMEOUT,
            "CONFIG" => StatusCode::BAD_REQUEST,
            "BUILD_FAILED" => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (
            status,
            Json(json!({"error": {"code": e.code(), "message": e.to_string()}})),
        )
            .into_response()
    }
}

impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        ApiError(e)
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        ApiError(e.into())
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        ApiError(Error::Other(e.to_string()))
    }
}

type ApiResult = Result<Json<Value>, ApiError>;

async fn traced<T, Fut>(state: &AppState, tool: &str, input: Value, fut: Fut) -> ApiResult
where
    T: Serialize,
    Fut: Future<Output = lifecycle_core::Result<T>>,
{
    let started = Instant::now();
    let result = fut.await;
    let (exit, output) = match &result {
        Ok(v) => (0, serde_json::to_value(v).unwrap_or(Value::Null)),
        Err(e) => (1, json!({"error": {"code": e.code(), "message": e.to_string()}})),
    };
    state.ws.call_log().push(
        "ui",
        tool,
        started.elapsed().as_millis() as u64,
        exit,
        input,
        output,
    );
    match result {
        Ok(v) => Ok(Json(serde_json::to_value(v).map_err(|e| {
            Error::Other(e.to_string())
        })?)),
        Err(e) => Err(ApiError(e)),
    }
}

pub async fn mcp_http_guard(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let cfg = state.settings.lock().await.mcp_http.clone();
    if !cfg.enabled {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": {"code": "DISABLED", "message": "Streamable HTTP MCP service is disabled"}})),
        )
            .into_response();
    }
    if cfg.remote_access {
        if !cfg.bearer_token.trim().is_empty() {
            let expected = format!("Bearer {}", cfg.bearer_token.trim());
            let got = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if got != expected {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": {"code": "UNAUTHORIZED", "message": "Invalid or missing Bearer token"}})),
                )
                    .into_response();
            }
        }
        if !cfg.allowed_hosts.is_empty() {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let origin = req
                .headers()
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let allowed = cfg.allowed_hosts.iter().any(|h| {
                let h = h.trim();
                !h.is_empty() && (host.eq_ignore_ascii_case(h) || origin.contains(h))
            });
            if !allowed {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": {"code": "FORBIDDEN", "message": "Host or Origin not in allowed whitelist"}})),
                )
                    .into_response();
            }
        }
    }
    next.run(req).await
}

pub fn router(state: Arc<AppState>) -> Router {
    let mcp_service =
        lifecycle_mcp::streamable_http_service(state.ws.clone(), state.mcp_sessions.clone());
    let mcp_router = Router::new()
        .nest_service("/mcp", mcp_service)
        .layer(middleware::from_fn_with_state(state.clone(), mcp_http_guard));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/projects", get(list_projects))
        .route("/api/projects/register", post(register_project))
        .route("/api/projects/choose-directory", post(choose_directory))
        .route("/api/projects/detect", post(detect_project))
        .route("/api/projects/{project}", delete(unregister_project))
        .route("/api/projects/{project}/rename", post(rename_project_handler))
        .route("/api/projects/{project}/services/{service}/rename", post(rename_service_handler))
        .route("/api/projects/{project}/profiles", post(add_service))
        .route(
            "/api/projects/{project}/profiles/{profile}",
            put(update_service_profile).delete(delete_service_profile),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/rename",
            post(rename_profile_handler),
        )
        .route("/api/reveal-path", post(reveal_path))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/mcp", get(mcp_admin::info))
        .route("/api/mcp/connections", get(mcp_admin::connections))
        .route("/api/mcp/whitelist", put(mcp_admin::put_policy))
        .route("/api/mcp/http-config", put(mcp_admin::put_http_config))
        .route(
            "/api/mcp/http-config/rotate-token",
            post(mcp_admin::rotate_http_token),
        )
        .route("/api/mcp/client-config", post(mcp_admin::client_config))
        .route(
            "/api/diagnostics",
            get(get_diagnostics).delete(clear_diagnostics),
        )
        .route("/api/open-editor", post(open_editor))
        .route("/api/open-url", post(open_url))
        .route("/api/reveal-log", post(reveal_log))
        .route("/api/events", get(events_stream))
        .route("/api/groups", get(list_groups).post(create_group))
        .route(
            "/api/groups/{id}",
            put(upsert_group).delete(delete_group),
        )
        .route("/api/groups/{id}/start", post(start_group))
        .route("/api/groups/{id}/stop", post(stop_group))
        .route("/api/groups/{id}/restart", post(restart_group))
        .route("/api/projects/{project}/reload", post(reload_config))
        .route("/api/projects/{project}/migrate", post(migrate_project_config))
        .route("/api/projects/{project}/config", get(get_config).put(save_config))
        .route("/api/projects/{project}/modules", get(list_modules))
        .route(
            "/api/projects/{project}/profiles/{profile}/status",
            get(profile_status),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/start",
            post(start_profile),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/stop",
            post(stop_profile),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/restart",
            post(restart_profile),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/compile",
            post(compile_profile),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/compile/cancel",
            post(cancel_compile),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/actions/{action}",
            post(run_action_profile),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/open-output",
            post(open_profile_output),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/open-config",
            post(open_profile_config),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/logs",
            get(get_logs),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/logs/stream",
            get(logs_stream),
        )
        .route(
            "/api/projects/{project}/profiles/{profile}/logs/clear",
            post(clear_logs),
        )
        .route("/api/ports/release", post(release_port))
        .merge(mcp_router)
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn list_projects(State(state): State<Arc<AppState>>) -> ApiResult {
    traced(&state, "list_projects", json!({}), async {
        let mut out = Vec::new();
        for name in state.ws.names() {
            let engine = state.ws.engine(&name)?;
            let mut guard = engine.lock().await;
            let statuses = guard.list()?;
            let path = guard.config_path().to_path_buf();
            let root = guard.project_root().to_path_buf();
            out.push(json!({"project": name, "path": path, "root": root, "profiles": statuses}));
        }
        Ok(out)
    })
    .await
}

#[derive(Debug, Serialize, Deserialize)]
struct RegisterBody {
    path: String,
    name: Option<String>,
    port: Option<u16>,
    command: Option<String>,
}

async fn register_project(
    State(state): State<Arc<AppState>>,
    Json(body): Json<RegisterBody>,
) -> ApiResult {
    traced(&state, "register_project", json!(body), async {
        let root = std::fs::canonicalize(&body.path)
            .map_err(|_| Error::Config(format!("directory not found: {}", body.path)))?;
        if !root.is_dir() {
            return Err(Error::Config(format!("not a directory: {}", root.display())));
        }
        let existing = lifecycle_core::yaml_config::resolve_project_config(&root);
        let generated = existing.is_none();
        let config_path = if let Some(p) = existing {
            p
        } else {
            let detected = lifecycle_core::detect::detect(&root);
            let name = body.name.clone().unwrap_or_else(|| {
                root.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "project".into())
            });
            let has_command = body
                .command
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
                || !detected.start_command.is_empty();
            if !has_command {
                return Err(Error::Config(
                    "cannot detect a start command for this directory; fill in the start command".into(),
                ));
            }
            lifecycle_core::yaml_config::init_yaml_project(
                &root,
                &name,
                &detected,
                body.port,
                body.command.as_deref(),
            )?
        };
        let project = state.ws.register(&config_path)?;
        Ok(json!({"project": project, "path": config_path, "generated": generated}))
    })
    .await
}

#[derive(Debug, Serialize, Deserialize)]
struct AddServiceBody {
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    env_name: Option<String>,
    #[serde(default)]
    profile: Option<String>,
    start_command: String,
    #[serde(default)]
    fast_start_command: Option<String>,
    #[serde(default)]
    stop_command: Option<String>,
    #[serde(default)]
    restart_command: Option<String>,
    #[serde(default)]
    compile_quick: Option<String>,
    #[serde(default)]
    compile_partial: Option<String>,
    #[serde(default)]
    compile_full: Option<String>,
    #[serde(default)]
    compile_package: Option<String>,
    #[serde(default)]
    workdir: Option<String>,
    #[serde(default)]
    output_dir: Option<String>,
    #[serde(default)]
    ready_port: Option<u16>,
    #[serde(default)]
    ready_pattern: Option<String>,
    #[serde(default)]
    ready_timeout_ms: Option<u64>,
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    actions: Option<BTreeMap<String, lifecycle_core::config::ActionConfig>>,
}

async fn add_service(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
    Json(body): Json<AddServiceBody>,
) -> ApiResult {
    traced(
        &state,
        "add_service",
        json!({"project": project, "body": body}),
        async {
            let engine = state.ws.engine(&project)?;
            let path = engine.lock().await.config_path().to_path_buf();
            let config = lifecycle_core::config::Config::load(&path)?;

            // Determine unique profile key
            let is_yaml = lifecycle_core::yaml_config::is_yaml_project(&path);
            let name = if let Some(p) = body.profile.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                p.to_string()
            } else if let Some(svc) = body.service.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let env = body.env_name.as_deref().unwrap_or("dev").trim();
                if is_yaml {
                    if env.is_empty() || env == "default" {
                        svc.to_string()
                    } else {
                        format!("{svc}:{env}")
                    }
                } else if (env == "dev" || env == "default") && !config.profiles.contains_key(svc) {
                    svc.to_string()
                } else {
                    format!("{svc}:{env}")
                }
            } else {
                return Err(Error::Config("service name or profile must not be empty".into()));
            };

            if body.start_command.trim().is_empty() {
                return Err(Error::Config("start command must not be empty".into()));
            }
            if let Some(w) = &body.workdir {
                let p = std::path::Path::new(w);
                if p.is_absolute()
                    || p.components().any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err(Error::Config(
                        "workdir must be a relative path inside the project root".into(),
                    ));
                }
            }
            if config.profiles.contains_key(&name) {
                return Err(Error::Config(format!(
                    "service '{name}' already exists in project '{project}'"
                )));
            }
            let patch = lifecycle_core::config::ProfilePatch {
                service: body.service.clone(),
                env_name: body.env_name.clone(),
                workdir: body.workdir.clone(),
                output_dir: body.output_dir.clone(),
                env: body.env.clone(),
                start_command: Some(body.start_command.trim().to_string()),
                fast_start_command: body.fast_start_command.filter(|s| !s.trim().is_empty()),
                stop_command: body.stop_command.filter(|s| !s.trim().is_empty()),
                restart_command: body.restart_command.filter(|s| !s.trim().is_empty()),
                ready_pattern: body.ready_pattern.clone(),
                ready_port: body.ready_port,
                ready_timeout_ms: body.ready_timeout_ms,
                compile_quick: body.compile_quick.filter(|s| !s.trim().is_empty()).map(plain_compile),
                compile_partial: body.compile_partial.filter(|s| !s.trim().is_empty()).map(plain_compile),
                compile_full: body.compile_full.filter(|s| !s.trim().is_empty()).map(plain_compile),
                compile_package: body.compile_package.filter(|s| !s.trim().is_empty()).map(plain_compile),
                actions: body.actions.clone(),
            };
            lifecycle_core::config::update_profile(&path, &name, &patch)?;
            engine.lock().await.reload_config()?;
            Ok(json!({"ok": true, "project": project, "profile": name}))
        },
    )
    .await
}

/// HTTP 表单只传命令字符串；parser/timeout 保持配置中的现值。
fn plain_compile(command: String) -> lifecycle_core::config::CompilePatch {
    lifecycle_core::config::CompilePatch {
        command,
        parser: None,
        timeout_ms: None,
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct UpdateServiceBody {
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    env_name: Option<String>,
    #[serde(default)]
    start_command: Option<String>,
    #[serde(default)]
    fast_start_command: Option<String>,
    #[serde(default)]
    stop_command: Option<String>,
    #[serde(default)]
    restart_command: Option<String>,
    #[serde(default)]
    compile_quick: Option<String>,
    #[serde(default)]
    compile_partial: Option<String>,
    #[serde(default)]
    compile_full: Option<String>,
    #[serde(default)]
    compile_package: Option<String>,
    #[serde(default)]
    workdir: Option<String>,
    #[serde(default)]
    output_dir: Option<String>,
    #[serde(default)]
    ready_port: Option<u16>,
    #[serde(default)]
    ready_pattern: Option<String>,
    #[serde(default)]
    ready_timeout_ms: Option<u64>,
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    actions: Option<BTreeMap<String, lifecycle_core::config::ActionConfig>>,
}

async fn update_service_profile(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    Json(body): Json<UpdateServiceBody>,
) -> ApiResult {
    traced(
        &state,
        "update_service_profile",
        json!({"project": project, "profile": profile, "body": body}),
        async {
            let engine = state.ws.engine(&project)?;
            let path = engine.lock().await.config_path().to_path_buf();
            let config = lifecycle_core::config::Config::load(&path)?;
            if !config.profiles.contains_key(&profile) {
                return Err(Error::NotFound(format!(
                    "service profile '{profile}' not found in project '{project}'"
                )));
            }
            if let Some(w) = &body.workdir {
                let p = std::path::Path::new(w);
                if p.is_absolute()
                    || p.components().any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err(Error::Config(
                        "workdir must be a relative path inside the project root".into(),
                    ));
                }
            }
            let patch = lifecycle_core::config::ProfilePatch {
                service: body.service,
                env_name: body.env_name,
                workdir: body.workdir,
                output_dir: body.output_dir,
                env: body.env,
                start_command: body.start_command.map(|c| c.trim().to_string()),
                fast_start_command: body.fast_start_command.map(|c| c.trim().to_string()),
                stop_command: body.stop_command.map(|c| c.trim().to_string()),
                restart_command: body.restart_command.map(|c| c.trim().to_string()),
                ready_pattern: body.ready_pattern,
                ready_port: body.ready_port,
                ready_timeout_ms: body.ready_timeout_ms,
                compile_quick: body.compile_quick.map(plain_compile),
                compile_partial: body.compile_partial.map(plain_compile),
                compile_full: body.compile_full.map(plain_compile),
                compile_package: body.compile_package.map(plain_compile),
                actions: body.actions,
            };
            lifecycle_core::config::update_profile(&path, &profile, &patch)?;
            engine.lock().await.reload_config()?;
            Ok(json!({"ok": true, "project": project, "profile": profile}))
        },
    )
    .await
}

async fn rename_service_handler(
    State(state): State<Arc<AppState>>,
    Path((project, service)): Path<(String, String)>,
    Json(body): Json<RenameProjectBody>,
) -> ApiResult {
    traced(
        &state,
        "rename_service",
        json!({"project": project, "service": service, "new_name": body.name}),
        async {
            let new_name = body.name.trim().to_string();
            if new_name.is_empty() {
                return Err(Error::Config("service name must not be empty".into()));
            }
            let engine = state.ws.engine(&project)?;
            let path = engine.lock().await.config_path().to_path_buf();
            lifecycle_core::config::rename_service(&path, &service, &new_name)?;
            engine.lock().await.reload_config()?;
            Ok(json!({"ok": true, "old_service": service, "new_service": new_name}))
        },
    )
    .await
}

async fn rename_profile_handler(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    Json(body): Json<RenameProjectBody>,
) -> ApiResult {
    traced(
        &state,
        "rename_profile",
        json!({"project": project, "profile": profile, "new_name": body.name}),
        async {
            let new_name = body.name.trim().to_string();
            if new_name.is_empty() {
                return Err(Error::Config("profile name must not be empty".into()));
            }
            let engine = state.ws.engine(&project)?;
            let path = engine.lock().await.config_path().to_path_buf();
            lifecycle_core::config::rename_profile(&path, &profile, &new_name)?;
            engine.lock().await.reload_config()?;
            Ok(json!({"ok": true, "old_profile": profile, "new_profile": new_name}))
        },
    )
    .await
}

async fn delete_service_profile(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
) -> ApiResult {
    traced(
        &state,
        "delete_service_profile",
        json!({"project": project, "profile": profile}),
        async {
            let engine = state.ws.engine(&project)?;
            {
                let mut guard = engine.lock().await;
                if let Ok(status) = guard.status(&profile) {
                    if matches!(
                        status.state,
                        lifecycle_core::process::State::Running
                            | lifecycle_core::process::State::Starting
                    ) {
                        let _ = guard.stop(&profile).await;
                    }
                }
            }
            let path = engine.lock().await.config_path().to_path_buf();
            lifecycle_core::config::delete_profile(&path, &profile)?;
            engine.lock().await.reload_config()?;
            Ok(json!({"ok": true, "project": project, "profile": profile}))
        },
    )
    .await
}

#[derive(Debug, Deserialize)]
struct RenameProjectBody {
    name: String,
}

async fn rename_project_handler(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
    Json(body): Json<RenameProjectBody>,
) -> ApiResult {
    let new_name = body.name.trim().to_string();
    if new_name.is_empty() {
        return Err(ApiError(Error::Config("project name must not be empty".into())));
    }
    traced(
        &state,
        "rename_project",
        json!({"project": project, "new_name": new_name}),
        async {
            let engine = state.ws.engine(&project)?;
            let path = engine.lock().await.config_path().to_path_buf();
            lifecycle_core::config::rename_project(&path, &new_name)?;
            state.ws.remove(&project)?;
            let reg_name = state.ws.register(&path)?;
            Ok(json!({"ok": true, "old_name": project, "new_name": reg_name, "path": path}))
        },
    )
    .await
}

#[derive(Debug, Deserialize)]
struct RevealPathBody {
    path: String,
}

async fn reveal_path(Json(body): Json<RevealPathBody>) -> ApiResult {
    let path = std::path::Path::new(&body.path);
    if !path.exists() {
        return Err(ApiError(Error::NotFound(format!("path not found: {}", body.path))));
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if path.is_file() {
            cmd.arg("-R").arg(&body.path);
        } else {
            cmd.arg(&body.path);
        }
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("explorer");
        if path.is_file() {
            cmd.arg(format!("/select,{}", body.path));
        } else {
            cmd.arg(&body.path);
        }
        let _ = cmd.spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    Ok(Json(json!({"ok": true})))
}

#[derive(Debug, Deserialize)]
struct DetectBody {
    path: String,
}

async fn detect_project(Json(body): Json<DetectBody>) -> ApiResult {
    let Ok(root) = std::fs::canonicalize(&body.path) else {
        return Ok(Json(json!({ "exists": false })));
    };
    if !root.is_dir() {
        return Ok(Json(json!({ "exists": false, "is_dir": false })));
    }
    let existing = lifecycle_core::yaml_config::resolve_project_config(&root);
    let has_toml = existing.is_some();
    let format = existing
        .as_deref()
        .map(|p| if lifecycle_core::yaml_config::is_yaml_project(p) { "yaml" } else { "toml" });
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".into());
    let detected = lifecycle_core::detect::detect(&root);
    Ok(Json(json!({
        "exists": true,
        "name": name,
        "has_lifecycle_toml": has_toml,
        "config_format": format,
        "kind": detected.kind,
        "start_command": detected.start_command,
        "port": detected.ready_port,
    })))
}

async fn choose_directory() -> ApiResult {
    let chosen = tokio::task::spawn_blocking(|| -> Result<Option<String>, String> {
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("osascript")
                .arg("-e")
                .arg("POSIX path of (choose folder with prompt \"选择项目目录\")")
                .output()
                .map_err(|e| e.to_string())?;
            if output.status.success() {
                let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let clean = s.trim_end_matches('/').to_string();
                if !clean.is_empty() {
                    return Ok(Some(clean));
                }
            }
            Ok(None)
        }
        #[cfg(target_os = "windows")]
        {
            let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$dialog = New-Object System.Windows.Forms.FolderBrowserDialog
$dialog.Description = "选择项目目录"
if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    Write-Output $dialog.SelectedPath
}
"#;
            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", script])
                .output()
                .map_err(|e| e.to_string())?;
            if output.status.success() {
                let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let clean = s.trim_end_matches('\\').to_string();
                if !clean.is_empty() {
                    return Ok(Some(clean));
                }
            }
            Ok(None)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Ok(output) = std::process::Command::new("zenity")
                .args(["--file-selection", "--directory", "--title=选择项目目录"])
                .output()
            {
                if output.status.success() {
                    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let clean = s.trim_end_matches('/').to_string();
                    if !clean.is_empty() {
                        return Ok(Some(clean));
                    }
                }
            }
            if let Ok(output) = std::process::Command::new("kdialog")
                .args(["--getexistingdirectory"])
                .output()
            {
                if output.status.success() {
                    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let clean = s.trim_end_matches('/').to_string();
                    if !clean.is_empty() {
                        return Ok(Some(clean));
                    }
                }
            }
            Ok(None)
        }
    })
    .await
    .map_err(|e| ApiError(Error::Other(e.to_string())))?
    .map_err(|e| ApiError(Error::Other(e)))?;

    Ok(Json(json!({ "path": chosen })))
}

async fn unregister_project(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
) -> ApiResult {
    traced(&state, "unregister_project", json!({"project": project}), async {
        let engine = state.ws.engine(&project)?;
        {
            let mut guard = engine.lock().await;
            let statuses = guard.list()?;
            for s in statuses {
                if matches!(
                    s.state,
                    lifecycle_core::process::State::Running
                        | lifecycle_core::process::State::Starting
                ) {
                    let _ = guard.stop(&s.profile).await;
                }
            }
        }
        state.ws.remove(&project)?;
        Ok(json!({"ok": true}))
    })
    .await
}

async fn profile_status(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
) -> ApiResult {
    traced(&state, "get_status", json!({"project": project, "profile": profile}), async {
        let engine = state.ws.engine(&project)?;
        let status = engine.lock().await.status(&profile)?;
        Ok(status)
    })
    .await
}

#[derive(Debug, Deserialize)]
struct StartBody {
    #[serde(default = "default_true")]
    wait: bool,
    #[serde(rename = "timeoutMs")]
    timeout_ms: Option<u64>,
}

fn default_true() -> bool {
    true
}

async fn profile_display_meta(
    state: &AppState,
    project: &str,
    profile: &str,
) -> (Option<String>, Option<String>) {
    let Ok(engine) = state.ws.engine(project) else {
        return (None, None);
    };
    let mut guard = engine.lock().await;
    match guard.status(profile) {
        Ok(st) => (Some(st.service), Some(st.env_name)),
        Err(_) => (None, None),
    }
}

async fn start_profile(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    body: Option<Json<StartBody>>,
) -> ApiResult {
    let body = body.map(|b| b.0).unwrap_or(StartBody {
        wait: true,
        timeout_ms: None,
    });
    let (service, env_name) = profile_display_meta(&state, &project, &profile).await;
    traced(&state, "start_project", json!({"project": project, "service": service, "env_name": env_name, "profile": profile, "wait": body.wait, "timeout_ms": body.timeout_ms}), async {
        let engine = state.ws.engine(&project)?;
        let outcome = lifecycle_core::engine::Engine::start_unlocked(
            &engine,
            &profile,
            body.wait,
            body.timeout_ms,
        )
        .await?;
        Ok(outcome)
    })
    .await
}

#[derive(Debug, Deserialize)]
struct StopBody {
    signal: Option<String>,
    #[serde(rename = "timeoutMs")]
    timeout_ms: Option<u64>,
}

async fn stop_profile(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    body: Option<Json<StopBody>>,
) -> ApiResult {
    let timeout = body.and_then(|b| {
        if b.0.signal.as_deref() == Some("kill") {
            Some(0)
        } else {
            b.0.timeout_ms
        }
    });
    let (service, env_name) = profile_display_meta(&state, &project, &profile).await;
    traced(&state, "stop_project", json!({"project": project, "service": service, "env_name": env_name, "profile": profile, "timeout_ms": timeout}), async {
        let engine = state.ws.engine(&project)?;
        let outcome =
            lifecycle_core::engine::Engine::stop_unlocked(&engine, &profile, timeout).await?;
        Ok(outcome)
    })
    .await
}

#[derive(Debug, Deserialize)]
struct RestartBody {
    #[serde(default)]
    recompile: bool,
    #[serde(default = "default_true")]
    wait: bool,
}

async fn restart_profile(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    body: Option<Json<RestartBody>>,
) -> ApiResult {
    let body = body.map(|b| b.0).unwrap_or(RestartBody {
        recompile: false,
        wait: true,
    });
    let (service, env_name) = profile_display_meta(&state, &project, &profile).await;
    traced(&state, "restart_project", json!({"project": project, "service": service, "env_name": env_name, "profile": profile, "recompile": body.recompile, "wait": body.wait}), async {
        let engine = state.ws.engine(&project)?;
        if body.recompile {
            let result = lifecycle_core::engine::Engine::compile_unlocked(
                &engine,
                &profile,
                CompileKind::Quick,
                &[],
            )
            .await?;
            if !result.success {
                return Err(Error::BuildFailed(format!(
                    "{} compile errors",
                    result.errors.len()
                )));
            }
        }
        let outcome =
            lifecycle_core::engine::Engine::restart_unlocked(&engine, &profile, body.wait).await?;
        Ok(outcome)
    })
    .await
}

#[derive(Debug, Deserialize)]
struct CompileBody {
    kind: String,
    #[serde(default)]
    targets: Vec<String>,
}

async fn compile_profile(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    Json(body): Json<CompileBody>,
) -> ApiResult {
    let (service, env_name) = profile_display_meta(&state, &project, &profile).await;
    traced(&state, "compile", json!({"project": project, "service": service, "env_name": env_name, "profile": profile, "kind": body.kind, "targets": body.targets}), async {
        let kind = CompileKind::parse(&body.kind)?;
        let engine = state.ws.engine(&project)?;
        let mut run = {
            let mut guard = engine.lock().await;
            guard.compile_begin(&profile, kind, &body.targets, Arc::new(tokio::sync::Notify::new()))?
        };
        let output = match lifecycle_core::engine::Engine::compile_wait(&mut run).await {
            Ok(o) => o,
            Err(e) => {
                engine.lock().await.compile_abort(run);
                return Err(e);
            }
        };
        let result = engine.lock().await.compile_end(run, output)?;
        Ok(result)
    })
    .await
}

async fn cancel_compile(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
) -> ApiResult {
    let (service, env_name) = profile_display_meta(&state, &project, &profile).await;
    traced(&state, "cancel_compile", json!({"project": project, "service": service, "env_name": env_name, "profile": profile}), async {
        let engine = state.ws.engine(&project)?;
        let cancelled = engine.lock().await.cancel_compile(&profile)?;
        Ok(json!({"cancelled": cancelled}))
    })
    .await
}

async fn run_action_profile(
    State(state): State<Arc<AppState>>,
    Path((project, profile, action)): Path<(String, String, String)>,
) -> ApiResult {
    let (service, env_name) = profile_display_meta(&state, &project, &profile).await;
    traced(
        &state,
        "run_action",
        json!({"project": project, "service": service, "env_name": env_name, "profile": profile, "action": action}),
        async {
            let engine = state.ws.engine(&project)?;
            let mut run = {
                let mut guard = engine.lock().await;
                guard.action_begin(&profile, &action, Arc::new(tokio::sync::Notify::new()))?
            };
            let output = match lifecycle_core::engine::Engine::compile_wait(&mut run).await {
                Ok(o) => o,
                Err(e) => {
                    engine.lock().await.compile_abort(run);
                    return Err(e);
                }
            };
            let result = engine.lock().await.compile_end(run, output)?;
            Ok(result)
        },
    )
    .await
}

fn open_in_file_manager(path: &std::path::Path) -> Result<(), Error> {
    if !path.exists() {
        return Err(Error::NotFound(format!("path not found: {}", path.display())));
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if path.is_file() {
            cmd.arg("-R").arg(path);
        } else {
            cmd.arg(path);
        }
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("explorer");
        if path.is_file() {
            cmd.arg(format!("/select,{}", path.display()));
        } else {
            cmd.arg(path);
        }
        let _ = cmd.spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    Ok(())
}

async fn open_profile_output(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
) -> ApiResult {
    let engine = state.ws.engine(&project)?;
    let dir = engine.lock().await.resolve_output_dir(&profile)?;
    open_in_file_manager(&dir)?;
    Ok(Json(json!({"ok": true, "path": dir})))
}

async fn open_profile_config(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
) -> ApiResult {
    let engine = state.ws.engine(&project)?;
    let cfg_file = engine.lock().await.profile_config_path(&profile);
    open_in_file_manager(&cfg_file)?;
    Ok(Json(json!({"ok": true, "path": cfg_file})))
}

#[derive(Debug, Deserialize)]
struct LogsQuery {
    #[serde(default = "default_source")]
    source: String,
    #[serde(default = "default_lines")]
    lines: usize,
    filter: Option<String>,
    since: Option<u64>,
    epoch: Option<u64>,
}

fn default_source() -> String {
    "run".into()
}

fn default_lines() -> usize {
    500
}

#[derive(Debug, Serialize, Deserialize)]
struct ClearLogsBody {
    #[serde(default = "default_log_scope")]
    source: String,
}

fn default_log_scope() -> String {
    "all".into()
}

async fn clear_logs(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    body: Option<Json<ClearLogsBody>>,
) -> ApiResult {
    let source = body.map(|b| b.0.source).unwrap_or_else(default_log_scope);
    traced(
        &state,
        "clear_logs",
        json!({"project": project, "profile": profile, "source": source}),
        async {
            let engine = state.ws.engine(&project)?;
            let guard = engine.lock().await;
            let cleared = guard.clear_logs(&profile, &source)?;
            Ok(json!({
                "ok": true,
                "cleared": cleared
                    .iter()
                    .map(|(s, b)| json!({"source": s, "bytes": b}))
                    .collect::<Vec<_>>()
            }))
        },
    )
    .await
}

async fn get_logs(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    Query(q): Query<LogsQuery>,
) -> ApiResult {
    traced(&state, "get_logs", json!({"project": project, "profile": profile, "source": q.source, "lines": q.lines, "filter": q.filter, "since": q.since}), async {
        let hub = state.ws.hub(&project)?;
        let re = lifecycle_core::logs::compile_filter(q.filter.as_deref())?;
        let epoch = hub.epoch(&profile, &q.source);
        let page = match q.since {
            Some(cursor) => hub.read_since(&profile, &q.source, cursor, re.as_ref())?,
            None => hub.tail(&profile, &q.source, q.lines, re.as_ref())?,
        };
        Ok(json!({"lines": page.lines, "nextCursor": page.next_cursor, "epoch": epoch}))
    })
    .await
}

async fn logs_stream(
    State(state): State<Arc<AppState>>,
    Path((project, profile)): Path<(String, String)>,
    Query(q): Query<LogsQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let hub = state.ws.hub(&project)?;
    let initial_cursor = q.since.unwrap_or(0);
    let initial_epoch = q.epoch.unwrap_or_else(|| hub.epoch(&profile, &q.source));
    let stream = async_stream::stream! {
        let mut cursor = initial_cursor;
        let mut last_epoch = initial_epoch;
        let mut first = true;
        loop {
            if !first {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            first = false;
            let cur_epoch = hub.epoch(&profile, &q.source);
            let mut reset = false;
            if cur_epoch != last_epoch {
                last_epoch = cur_epoch;
                cursor = 0;
                reset = true;
            }
            let page = hub.read_since(&profile, &q.source, cursor, None);
            match page {
                Ok(mut page) => {
                    if !reset && page.next_cursor < cursor {
                        reset = true;
                        if let Ok(reloaded) = hub.read_since(&profile, &q.source, 0, None) {
                            page = reloaded;
                        }
                    }
                    cursor = page.next_cursor;
                    if reset || !page.lines.is_empty() {
                        let data = json!({
                            "lines": page.lines,
                            "nextCursor": cursor,
                            "epoch": last_epoch,
                            "reset": reset,
                        });
                        yield Ok(Event::default().data(data.to_string()));
                    }
                }
                Err(e) => {
                    yield Ok(Event::default().event("error").data(e.to_string()));
                    break;
                }
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn events_stream(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let ws = state.ws.clone();
    let stream = async_stream::stream! {
        let mut last_fp = String::new();
        loop {
            let mut snapshot = Vec::new();
            let mut fp_snapshot = Vec::new();
            for name in ws.names() {
                if let Ok(engine) = ws.engine(&name) {
                    let mut guard = engine.lock().await;
                    if let Ok(statuses) = guard.list() {
                        let path = guard.config_path().to_path_buf();
                        let root = guard.project_root().to_path_buf();
                        let mut stable_statuses = statuses.clone();
                        for s in &mut stable_statuses {
                            s.uptime_ms = None;
                        }
                        fp_snapshot.push(json!({
                            "project": name,
                            "path": path,
                            "root": root,
                            "profiles": stable_statuses
                        }));
                        snapshot.push(json!({
                            "project": name,
                            "path": path,
                            "root": root,
                            "profiles": statuses
                        }));
                    }
                }
            }
            let fp = serde_json::to_string(&fp_snapshot).unwrap_or_default();
            if fp != last_fp {
                last_fp = fp;
                let serialized = serde_json::to_string(&snapshot).unwrap_or_default();
                yield Ok(Event::default().event("status").data(serialized));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn list_modules(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
) -> ApiResult {
    traced(&state, "list_modules", json!({"project": project}), async {
        let engine = state.ws.engine(&project)?;
        let mut guard = engine.lock().await;
        let mut all = Vec::new();
        for status in guard.list()? {
            let modules = guard.modules(&status.profile)?;
            all.push(json!({"profile": status.profile, "modules": modules}));
        }
        Ok(all)
    })
    .await
}

#[derive(Debug, Deserialize)]
struct GetConfigQuery {
    file: Option<String>,
}

async fn get_config(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
    Query(q): Query<GetConfigQuery>,
) -> ApiResult {
    let engine = state.ws.engine(&project)?;
    let cfg_path = engine.lock().await.config_path().to_path_buf();
    let is_yaml = lifecycle_core::yaml_config::is_yaml_project(&cfg_path);
    let files = lifecycle_core::yaml_config::list_config_files(&cfg_path)?;

    let (active_rel, active_path) = if is_yaml {
        if let Some(rel) = q.file.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let resolved = lifecycle_core::yaml_config::resolve_yaml_rel(&cfg_path, rel)?;
            (rel.to_string(), resolved)
        } else {
            let rel = cfg_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("project.yaml")
                .to_string();
            (rel, cfg_path.clone())
        }
    } else {
        let rel = cfg_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("lifecycle.toml")
            .to_string();
        (rel, cfg_path.clone())
    };

    let content = std::fs::read_to_string(&active_path)?;
    let is_central = lifecycle_core::yaml_config::is_central_yaml(&cfg_path);
    Ok(Json(json!({
        "path": active_path,
        "project_path": cfg_path,
        "file": active_rel,
        "format": if is_yaml { "yaml" } else { "toml" },
        "is_central": is_central,
        "can_migrate": !is_central,
        "files": files,
        "content": content,
    })))
}

#[derive(Debug, Serialize, Deserialize)]
struct SaveConfigBody {
    content: String,
    #[serde(default)]
    file: Option<String>,
}

async fn save_config(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
    Json(body): Json<SaveConfigBody>,
) -> ApiResult {
    traced(
        &state,
        "save_config",
        json!({"project": project, "file": body.file, "bytes": body.content.len()}),
        async {
            let engine = state.ws.engine(&project)?;
            let path = engine.lock().await.config_path().to_path_buf();
            let saved_path = if lifecycle_core::yaml_config::is_yaml_project(&path) {
                let rel = body
                    .file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("project.yaml");
                lifecycle_core::yaml_config::save_yaml_file(&path, rel, &body.content)?
            } else {
                // 先整份解析+校验（含 workdir confinement），失败则不落盘
                lifecycle_core::config::parse_config(&body.content)?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let tmp = path.with_extension("toml.tmp");
                std::fs::write(&tmp, &body.content)?;
                std::fs::rename(&tmp, &path)?;
                path
            };
            engine.lock().await.reload_config()?;
            state.ws.forget_hub(&project);
            Ok(json!({"ok": true, "path": saved_path}))
        },
    )
    .await
}

async fn migrate_project_config(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
) -> ApiResult {
    traced(
        &state,
        "migrate_project_config",
        json!({"project": project}),
        async {
            let engine = state.ws.engine(&project)?;
            let old_path = engine.lock().await.config_path().to_path_buf();
            if lifecycle_core::yaml_config::is_central_yaml(&old_path) {
                return Ok(json!({"ok": true, "already_central": true, "path": old_path}));
            }
            let yaml_path = lifecycle_core::yaml_config::migrate_toml_to_yaml(&old_path)?;
            state.ws.remove(&project)?;
            let reg_name = state.ws.register(&yaml_path)?;
            Ok(json!({"ok": true, "project": reg_name, "path": yaml_path}))
        },
    )
    .await
}

async fn reload_config(
    State(state): State<Arc<AppState>>,
    Path(project): Path<String>,
) -> ApiResult {
    traced(&state, "reload_config", json!({"project": project}), async {
        let engine = state.ws.engine(&project)?;
        engine.lock().await.reload_config()?;
        state.ws.forget_hub(&project);
        Ok(json!({"ok": true}))
    })
    .await
}

async fn get_settings(State(state): State<Arc<AppState>>) -> Json<Settings> {
    Json(state.settings.lock().await.clone())
}

async fn put_settings(
    State(state): State<Arc<AppState>>,
    Json(settings): Json<Settings>,
) -> ApiResult {
    let mut guard = state.settings.lock().await;
    *guard = settings.clone();
    if let Some(parent) = state.settings_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(
        &state.settings_path,
        serde_json::to_vec_pretty(&settings).map_err(|e| Error::Other(e.to_string()))?,
    )?;
    Ok(Json(json!({"ok": true})))
}

async fn get_diagnostics(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(state.ws.call_log().list()))
}

async fn clear_diagnostics(State(state): State<Arc<AppState>>) -> Json<Value> {
    state.ws.call_log().clear();
    Json(json!({"ok": true}))
}

#[derive(Debug, Deserialize)]
struct EditorRequest {
    file: String,
    #[serde(default)]
    line: u32,
    #[serde(default)]
    col: u32,
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

async fn open_editor(
    State(state): State<Arc<AppState>>,
    Json(req): Json<EditorRequest>,
) -> ApiResult {
    let template = state.settings.lock().await.editor_command.clone();
    let command = template
        .replace("{file}", &shell_quote(&req.file))
        .replace("{line}", &req.line.to_string())
        .replace("{col}", &req.col.to_string());
    #[cfg(unix)]
    let mut cmd = {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(&command);
        c
    };
    #[cfg(not(unix))]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg(&command);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("failed to launch editor '{command}': {e}")))?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Debug, Deserialize)]
struct OpenUrlRequest {
    url: String,
}

/// Open an http(s) link from a log line in the default browser.
/// The URL is passed as a single argv entry (never through a shell) and is
/// restricted to http/https without whitespace or quote characters.
async fn open_url(Json(req): Json<OpenUrlRequest>) -> ApiResult {
    let url = req.url.trim();
    let ok_scheme = url.starts_with("http://") || url.starts_with("https://");
    let clean = url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control() || "\"'`<>\\".contains(c));
    let host = url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
        .unwrap_or("");
    if !ok_scheme || !clean || host.is_empty() {
        return Err(ApiError(Error::Config(format!("refusing to open URL: {url}"))));
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        c.arg(url);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("failed to open URL: {e}")))?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Debug, Deserialize)]
struct RevealRequest {
    project: String,
    profile: String,
    #[serde(default = "default_source")]
    source: String,
}

async fn reveal_log(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RevealRequest>,
) -> ApiResult {
    let path = state.ws.hub(&req.project)?.path(&req.profile, &req.source);
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(&path);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        c.arg(format!("/select,{}", path.display()));
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path.parent().unwrap_or(&path));
        c
    };
    cmd.spawn()
        .map_err(|e| Error::Other(format!("failed to reveal log: {e}")))?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Debug, Deserialize)]
struct GroupBody {
    name: String,
    members: Vec<GroupMember>,
}

async fn list_groups(State(state): State<Arc<AppState>>) -> ApiResult {
    Ok(Json(serde_json::to_value(state.ws.groups().load()?)?))
}

async fn create_group(
    State(state): State<Arc<AppState>>,
    Json(body): Json<GroupBody>,
) -> ApiResult {
    validate(&body.name, &body.members)?;
    let mut groups = state.ws.groups().load()?;
    let group = Group {
        id: new_id(),
        name: body.name,
        members: body.members,
        created_at_ms: lifecycle_core::process::now_ms(),
    };
    groups.push(group.clone());
    state.ws.groups().save(&groups)?;
    Ok(Json(serde_json::to_value(group)?))
}

async fn upsert_group(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<GroupBody>,
) -> ApiResult {
    validate(&body.name, &body.members)?;
    let mut groups = state.ws.groups().load()?;
    let group = Group {
        id: id.clone(),
        name: body.name,
        members: body.members,
        created_at_ms: lifecycle_core::process::now_ms(),
    };
    match groups.iter_mut().find(|g| g.id == id) {
        Some(g) => *g = group.clone(),
        None => groups.push(group.clone()),
    }
    state.ws.groups().save(&groups)?;
    Ok(Json(serde_json::to_value(group)?))
}

async fn delete_group(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult {
    let mut groups = state.ws.groups().load()?;
    let pos = groups
        .iter()
        .position(|g| g.id == id)
        .ok_or_else(|| Error::NotFound(format!("group '{id}'")))?;
    let removed = groups.remove(pos);
    state.ws.groups().save(&groups)?;
    Ok(Json(serde_json::to_value(removed)?))
}

fn find_group(state: &AppState, id: &str) -> lifecycle_core::Result<Group> {
    state
        .ws
        .groups()
        .load()?
        .into_iter()
        .find(|g| g.id == id)
        .ok_or_else(|| Error::NotFound(format!("group '{id}'")))
}

#[derive(Debug, Serialize)]
struct MemberResult {
    project: String,
    profile: String,
    ok: bool,
    state: String,
    pid: Option<u32>,
    error: Option<String>,
}

async fn run_group(
    state: &AppState,
    id: &str,
    op: &'static str,
    wait: bool,
) -> lifecycle_core::Result<Vec<MemberResult>> {
    let group = find_group(state, id)?;
    let futs = group.members.iter().map(|m| {
        let engine = state.ws.engine(&m.project);
        let (project, profile) = (m.project.clone(), m.profile.clone());
        async move {
            let engine = match engine {
                Ok(e) => e,
                Err(e) => {
                    return MemberResult {
                        project,
                        profile,
                        ok: false,
                        state: "error".into(),
                        pid: None,
                        error: Some(e.to_string()),
                    }
                }
            };
            let result = match op {
                "start" => lifecycle_core::engine::Engine::start_unlocked(&engine, &profile, wait, None)
                    .await
                    .map(|o| (o.state, Some(o.pid))),
                "stop" => lifecycle_core::engine::Engine::stop_unlocked(&engine, &profile, None)
                    .await
                    .map(|o| (o.state, None)),
                _ => lifecycle_core::engine::Engine::restart_unlocked(&engine, &profile, wait)
                    .await
                    .map(|o| (o.state, Some(o.pid))),
            };
            match result {
                Ok((state, pid)) => MemberResult {
                    project,
                    profile,
                    ok: true,
                    state: format!("{state:?}").to_lowercase(),
                    pid,
                    error: None,
                },
                Err(e) => MemberResult {
                    project,
                    profile,
                    ok: false,
                    state: "error".into(),
                    pid: None,
                    error: Some(e.to_string()),
                },
            }
        }
    });
    Ok(futures::future::join_all(futs).await)
}

#[derive(Debug, Deserialize)]
struct GroupOpBody {
    #[serde(default = "default_true")]
    wait: bool,
}

async fn start_group(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<GroupOpBody>>,
) -> ApiResult {
    let wait = body.map(|b| b.0.wait).unwrap_or(true);
    traced(&state, "group_start", json!({"id": id, "wait": wait}), async {
        let results = run_group(&state, &id, "start", wait).await?;
        Ok(json!({"results": results}))
    })
    .await
}

async fn stop_group(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult {
    traced(&state, "group_stop", json!({"id": id}), async {
        let results = run_group(&state, &id, "stop", false).await?;
        Ok(json!({"results": results}))
    })
    .await
}

async fn restart_group(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<GroupOpBody>>,
) -> ApiResult {
    let wait = body.map(|b| b.0.wait).unwrap_or(true);
    traced(&state, "group_restart", json!({"id": id, "wait": wait}), async {
        let results = run_group(&state, &id, "restart", wait).await?;
        Ok(json!({"results": results}))
    })
    .await
}

#[derive(Deserialize)]
struct ReleasePortReq {
    port: u16,
}

async fn release_port(
    State(_state): State<Arc<AppState>>,
    Json(body): Json<ReleasePortReq>,
) -> ApiResult {
    let killed = lifecycle_core::process::kill_port(body.port)
        .map_err(|e| Error::Other(format!("释放端口 {} 失败: {}", body.port, e)))?;
    Ok(Json(json!({
        "success": true,
        "port": body.port,
        "killed_processes": killed,
    })))
}

pub async fn serve(ws: Arc<Workspace>, port: u16) -> anyhow::Result<()> {
    tokio::spawn(lifecycle_core::workspace::watch_external(ws.clone()));
    let mut state = AppState::new(ws);
    state.port = port;
    let state = Arc::new(state);
    mcp_admin::apply_http_config(&state).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    tracing::info!("lifecycle-http listening on 127.0.0.1:{port}");
    axum::serve(listener, router(state)).await?;
    Ok(())
}