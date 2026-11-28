use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::middleware;
use axum::{Json, Router};
use lifecycle_core::Error;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tower_http::cors::CorsLayer;

use crate::{generate_token, mcp_http_guard, ApiError, ApiResult, AppState, McpHttpConfig};

fn home() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// MCP 客户端的工作目录不确定，配置路径必须绝对化。
fn absolute(path: &std::path::Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    /// `{"mcpServers": {...}}` — Claude Desktop / Cursor / Gemini CLI / Antigravity
    McpServers,
    /// `{"servers": {...}}` — VS Code Copilot
    Servers,
    /// `[mcp_servers.lifecycle]` — Codex CLI
    CodexToml,
    /// DeepSeek Harness YAML plugin insert
    DeepSeekYaml,
    /// Managed inside the app's own settings UI; copy/paste only.
    CopyOnly,
}

struct Client {
    id: &'static str,
    name: &'static str,
    path: Option<PathBuf>,
    format: Format,
    supports_http: bool,
    note: &'static str,
}

fn app_support() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home().join("Library").join("Application Support")
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home().join("AppData").join("Roaming"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home().join(".config"))
    }
}

fn clients() -> Vec<Client> {
    let support = app_support();
    vec![
        Client {
            id: "claude",
            name: "Claude Desktop",
            path: Some(support.join("Claude").join("claude_desktop_config.json")),
            format: Format::McpServers,
            supports_http: false,
            note: "仅支持 stdio。写入后需完全退出并重开 Claude Desktop。",
        },
        Client {
            id: "cursor",
            name: "Cursor",
            path: Some(home().join(".cursor").join("mcp.json")),
            format: Format::McpServers,
            supports_http: true,
            note: "全局生效；也可放到项目内 .cursor/mcp.json。",
        },
        Client {
            id: "vscode",
            name: "VS Code · Copilot",
            path: Some(support.join("Code").join("User").join("mcp.json")),
            format: Format::Servers,
            supports_http: true,
            note: "需要 GitHub Copilot 的 MCP 支持；顶层键为 servers。",
        },
        Client {
            id: "codex",
            name: "Codex CLI",
            path: Some(home().join(".codex").join("config.toml")),
            format: Format::CodexToml,
            supports_http: false,
            note: "写入 [mcp_servers.lifecycle]，保留其余配置。",
        },
        Client {
            id: "gemini",
            name: "Gemini CLI",
            path: Some(home().join(".gemini").join("settings.json")),
            format: Format::McpServers,
            supports_http: true,
            note: "HTTP 模式使用 httpUrl 字段。",
        },
        Client {
            id: "antigravity",
            name: "Antigravity",
            path: Some(home().join(".gemini").join("antigravity").join("mcp_config.json")),
            format: Format::McpServers,
            supports_http: true,
            note: "写入 ~/.gemini/antigravity/mcp_config.json；也可复制后在 Antigravity MCP 设置中粘贴。",
        },
        Client {
            id: "deepseek",
            name: "DeepSeek Harness",
            path: None,
            format: Format::DeepSeekYaml,
            supports_http: false,
            note: "复制以下 YAML 片段粘贴到 DeepSeek Harness 配置中。",
        },
        Client {
            id: "qoder",
            name: "Qoder",
            path: None,
            format: Format::CopyOnly,
            supports_http: true,
            note: "在 Qoder 设置 → MCP 中新增服务器并粘贴以下配置。",
        },
    ]
}

/// Resolve the executable an MCP client should spawn for stdio.
fn stdio_command() -> (PathBuf, Vec<String>, &'static str) {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lifecycle"));
    let sibling = exe
        .parent()
        .map(|dir| dir.join("lifecycle-mcp"))
        .filter(|p| p.is_file());
    match sibling {
        Some(path) => (path, Vec::new(), "standalone"),
        None => (exe, vec!["--mcp-stdio".into()], "bundled"),
    }
}

fn presets() -> Value {
    let names: Vec<&str> = lifecycle_mcp::ALL_TOOLS.to_vec();
    let without_reload: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| *n != "reload_config")
        .collect();
    let readonly = ["list_projects", "get_status", "get_logs", "watch_logs"];
    let mut build = readonly.to_vec();
    build.extend([
        "compile_quick",
        "compile_partial",
        "compile_full",
        "cancel_compile",
    ]);
    json!([
        {"id": "readonly", "name": "只读安全", "description": "只能查状态和日志，不能启停、不能编译", "expose": readonly},
        {"id": "recommended", "name": "推荐（默认）", "description": "启停 / 编译 / 日志全开，不含 reload_config", "expose": without_reload},
        {"id": "build", "name": "只读 + 编译", "description": "允许 AI 编译修错，但不允许动进程", "expose": build},
        {"id": "all", "name": "全部（含重载配置）", "description": "包含 reload_config，AI 可改变服务行为，请谨慎", "expose": names},
    ])
}

fn stdio_entry(command: &str, args: &[String]) -> Value {
    let mut entry = Map::new();
    entry.insert("command".into(), json!(command));
    entry.insert("args".into(), json!(args));
    // GUI 客户端启动时 PATH 很精简，注入当前 PATH 才能找到 node/npm/cargo。
    if let Ok(path) = std::env::var("PATH") {
        entry.insert("env".into(), json!({"PATH": path}));
    }
    Value::Object(entry)
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "/" {
        "/mcp".into()
    } else if trimmed.starts_with('/') {
        trimmed.trim_end_matches('/').into()
    } else {
        format!("/{}", trimmed.trim_end_matches('/'))
    }
}

pub fn endpoint_of(cfg: &McpHttpConfig) -> String {
    let host = cfg.host.trim();
    let display_host = if host.is_empty() || host == "0.0.0.0" || host == "::" {
        "127.0.0.1"
    } else {
        host
    };
    let path = normalize_path(&cfg.path);
    format!("http://{display_host}:{}{path}", cfg.port)
}

fn is_shared_main_listener(cfg: &McpHttpConfig, main_port: u16) -> bool {
    let host = cfg.host.trim();
    (host.is_empty() || host == "127.0.0.1" || host == "localhost")
        && cfg.port == main_port
        && normalize_path(&cfg.path) == "/mcp"
}

pub async fn apply_http_config(state: &Arc<AppState>) {
    let cfg = state.settings.lock().await.mcp_http.clone();
    let mut rt = state.mcp_http_rt.lock().await;
    if let Some(tx) = rt.shutdown_tx.take() {
        let _ = tx.send(());
    }
    rt.last_error = None;

    if !cfg.enabled {
        rt.running = false;
        return;
    }

    if is_shared_main_listener(&cfg, state.port) {
        rt.running = true;
        return;
    }

    let host = if cfg.host.trim().is_empty() {
        "127.0.0.1".to_string()
    } else {
        cfg.host.trim().to_string()
    };
    let port = cfg.port;
    let path = normalize_path(&cfg.path);

    match tokio::net::TcpListener::bind((host.as_str(), port)).await {
        Ok(listener) => {
            let (tx, rx) = tokio::sync::oneshot::channel::<()>();
            let mcp_service = lifecycle_mcp::streamable_http_service(
                state.ws.clone(),
                state.mcp_sessions.clone(),
            );
            let app = Router::new()
                .nest_service(&path, mcp_service)
                .layer(middleware::from_fn_with_state(state.clone(), mcp_http_guard))
                .layer(CorsLayer::permissive())
                .with_state(state.clone());
            tokio::spawn(async move {
                let server = axum::serve(listener, app).with_graceful_shutdown(async move {
                    let _ = rx.await;
                });
                if let Err(e) = server.await {
                    tracing::warn!("dedicated MCP HTTP server exited: {e}");
                }
            });
            tracing::info!("MCP Streamable HTTP listening on http://{host}:{port}{path}");
            rt.shutdown_tx = Some(tx);
            rt.running = true;
        }
        Err(e) => {
            rt.running = false;
            rt.last_error = Some(format!("无法监听 {host}:{port}: {e}"));
        }
    }
}

fn http_entry(client: &Client, url: &str, token: Option<&str>) -> Value {
    let mut map = match client.id {
        "gemini" => {
            let mut m = Map::new();
            m.insert("httpUrl".into(), json!(url));
            m
        }
        "vscode" => {
            let mut m = Map::new();
            m.insert("type".into(), json!("http"));
            m.insert("url".into(), json!(url));
            m
        }
        _ => {
            let mut m = Map::new();
            m.insert("url".into(), json!(url));
            m
        }
    };
    if let Some(tok) = token {
        if !tok.is_empty() {
            map.insert(
                "headers".into(),
                json!({ "Authorization": format!("Bearer {tok}") }),
            );
        }
    }
    Value::Object(map)
}

fn snippet(client: &Client, entry: &Value) -> String {
    match client.format {
        Format::CodexToml => {
            let mut doc = toml_edit::DocumentMut::new();
            let root = doc.as_table_mut();
            let servers = root
                .entry("mcp_servers")
                .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
            let servers = servers.as_table_mut().expect("mcp_servers table");
            servers.set_implicit(true);
            let mut table = toml_edit::Table::new();
            if let Some(obj) = entry.as_object() {
                for (k, v) in obj {
                    match v {
                        Value::String(s) => {
                            table[k] = toml_edit::value(s.as_str());
                        }
                        Value::Array(items) => {
                            let mut arr = toml_edit::Array::new();
                            for item in items {
                                if let Some(s) = item.as_str() {
                                    arr.push(s);
                                }
                            }
                            table[k] = toml_edit::value(arr);
                        }
                        Value::Object(env) => {
                            let mut env_table = toml_edit::Table::new();
                            for (ek, ev) in env {
                                if let Some(s) = ev.as_str() {
                                    env_table[ek] = toml_edit::value(s);
                                }
                            }
                            table[k] = toml_edit::Item::Table(env_table);
                        }
                        _ => {}
                    }
                }
            }
            servers["lifecycle"] = toml_edit::Item::Table(table);
            doc.to_string()
        }
        Format::DeepSeekYaml => {
            let cmd = entry
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("lifecycle-mcp");
            let mut out = format!(
                "- insert:\n    - id: mcp-lifecycle\n      name: '@deepseek-ai/dsh-mcp-client'\n      config:\n        serverName: lifecycle\n        transport: stdio\n        command: \"{cmd}\""
            );
            if let Some(args) = entry.get("args").and_then(|v| v.as_array()) {
                if !args.is_empty() {
                    out.push_str("\n        args:");
                    for a in args {
                        if let Some(s) = a.as_str() {
                            out.push_str(&format!("\n          - \"{s}\""));
                        }
                    }
                }
            }
            out
        }
        Format::Servers => serde_json::to_string_pretty(&json!({"servers": {"lifecycle": entry}}))
            .unwrap_or_default(),
        _ => serde_json::to_string_pretty(&json!({"mcpServers": {"lifecycle": entry}}))
            .unwrap_or_default(),
    }
}

fn configured(client: &Client) -> bool {
    let Some(path) = &client.path else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    match client.format {
        Format::CodexToml => text
            .parse::<toml_edit::DocumentMut>()
            .ok()
            .and_then(|d| d.get("mcp_servers")?.get("lifecycle").cloned())
            .is_some(),
        _ => {
            let key = if client.format == Format::Servers {
                "servers"
            } else {
                "mcpServers"
            };
            serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get(key)?.get("lifecycle").cloned())
                .is_some()
        }
    }
}

/// 真实连接数：HTTP 活跃会话 + 本机 stdio MCP server 进程。
pub async fn connections(State(state): State<Arc<AppState>>) -> ApiResult {
    let http = state.mcp_sessions.sessions.read().await.len();
    let stdio = lifecycle_core::process::stdio_mcp_count();
    Ok(Json(json!({ "http": http, "stdio": stdio, "total": http + stdio })))
}

pub async fn info(State(state): State<Arc<AppState>>) -> ApiResult {
    let (exe, base_args, kind) = stdio_command();
    let mut config_args = base_args.clone();
    for (_, engine) in state.ws.snapshot() {
        let path = engine.lock().await.config_path().to_path_buf();
        config_args.push("--config".into());
        config_args.push(absolute(&path));
    }

    let http_cfg = state.settings.lock().await.mcp_http.clone();
    let (http_running, http_last_error) = {
        let rt = state.mcp_http_rt.lock().await;
        (rt.running, rt.last_error.clone())
    };
    let url = endpoint_of(&http_cfg);
    let active_token = if http_cfg.remote_access && !http_cfg.bearer_token.trim().is_empty() {
        Some(http_cfg.bearer_token.trim().to_string())
    } else {
        None
    };
    let command = exe.to_string_lossy().into_owned();
    let stdio = stdio_entry(&command, &config_args);
    let policy = state.ws.mcp_policy();

    let client_list: Vec<Value> = clients()
        .iter()
        .map(|c| {
            let (exists, installed) = match &c.path {
                Some(p) => (p.is_file(), p.parent().map(|d| d.is_dir()).unwrap_or(false)),
                None => (false, false),
            };
            let entry_http = if c.supports_http {
                Some(http_entry(c, &url, active_token.as_deref()))
            } else {
                None
            };
            json!({
                "id": c.id,
                "name": c.name,
                "path": c.path,
                "exists": exists,
                "installed": installed,
                "configured": configured(c),
                "can_write": c.path.is_some(),
                "supports_http": c.supports_http,
                "note": c.note,
                "entry_stdio": stdio,
                "entry_http": entry_http,
                "snippet_stdio": snippet(c, &stdio),
                "snippet_http": entry_http.as_ref().map(|e| snippet(c, e)),
            })
        })
        .collect();

    Ok(Json(json!({
        "endpoint": url,
        "port": http_cfg.port,
        "main_port": state.port,
        "http_config": http_cfg,
        "http_runtime": {
            "running": http_running,
            "last_error": http_last_error,
        },
        "stdio": {
            "command": command,
            "args": config_args,
            "kind": kind,
            "available": exe.is_file(),
        },
        "tools": lifecycle_mcp::tool_catalog(),
        "presets": presets(),
        "policy": {
            "transport": policy.transport,
            "expose": policy.expose,
            "effective": lifecycle_mcp::effective_tools(&policy.expose),
            "is_default": policy.expose.is_empty(),
        },
        "policy_path": state.ws.mcp_policy_path(),
        "clients": client_list,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ExposeBody {
    transport: String,
    expose: Vec<String>,
}

pub async fn put_policy(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ExposeBody>,
) -> ApiResult {
    if !matches!(body.transport.as_str(), "stdio" | "http" | "both") {
        return Err(ApiError(Error::Config(format!(
            "mcp.transport must be stdio, http or both (got '{}')",
            body.transport
        ))));
    }
    for pattern in &body.expose {
        let known = match pattern.strip_suffix('*') {
            Some(prefix) => lifecycle_mcp::ALL_TOOLS
                .iter()
                .any(|t| t.starts_with(prefix)),
            None => lifecycle_mcp::ALL_TOOLS.contains(&pattern.as_str()),
        };
        if !known {
            return Err(ApiError(Error::Config(format!(
                "unknown MCP tool '{pattern}'"
            ))));
        }
    }
    let policy = lifecycle_core::workspace::McpPolicy {
        transport: body.transport,
        expose: body.expose,
    };
    state.ws.set_mcp_policy(policy.clone())?;
    Ok(Json(json!({
        "ok": true,
        "transport": policy.transport,
        "expose": policy.expose,
        "effective": lifecycle_mcp::effective_tools(&policy.expose),
        "path": state.ws.mcp_policy_path(),
    })))
}

#[derive(Debug, Deserialize)]
pub struct HttpConfigBody {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub remote_access: bool,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
}

pub async fn put_http_config(
    State(state): State<Arc<AppState>>,
    Json(body): Json<HttpConfigBody>,
) -> ApiResult {
    let host = if body.host.trim().is_empty() {
        "127.0.0.1".to_string()
    } else {
        body.host.trim().to_string()
    };
    let path = normalize_path(&body.path);
    if body.port == 0 {
        return Err(ApiError(Error::Config("端口号不能为 0".into())));
    }
    let is_local = host == "127.0.0.1" || host == "localhost" || host == "::1";
    if !is_local && !body.remote_access {
        return Err(ApiError(Error::Config(
            "监听非本机地址时请先开启「远程访问」开关".into(),
        )));
    }
    if body.enabled && !is_local && body.port == state.port {
        return Err(ApiError(Error::Config(format!(
            "端口 {} 已被本地控制台服务占用，远程监听请使用其他端口（如 {}）",
            state.port,
            state.port + 1
        ))));
    }

    let saved_cfg = {
        let mut s = state.settings.lock().await;
        s.mcp_http.enabled = body.enabled;
        s.mcp_http.host = host;
        s.mcp_http.port = body.port;
        s.mcp_http.path = path;
        s.mcp_http.remote_access = body.remote_access;
        s.mcp_http.allowed_hosts = body
            .allowed_hosts
            .into_iter()
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
        if s.mcp_http.bearer_token.trim().is_empty() {
            s.mcp_http.bearer_token = generate_token();
        }
        state.save_settings_file(&s)?;
        s.mcp_http.clone()
    };

    apply_http_config(&state).await;
    let (running, last_error) = {
        let rt = state.mcp_http_rt.lock().await;
        (rt.running, rt.last_error.clone())
    };
    Ok(Json(json!({
        "ok": true,
        "endpoint": endpoint_of(&saved_cfg),
        "http_config": saved_cfg,
        "http_runtime": {
            "running": running,
            "last_error": last_error,
        }
    })))
}

pub async fn rotate_http_token(State(state): State<Arc<AppState>>) -> ApiResult {
    let token = generate_token();
    {
        let mut s = state.settings.lock().await;
        s.mcp_http.bearer_token = token.clone();
        state.save_settings_file(&s)?;
    }
    Ok(Json(json!({ "ok": true, "bearer_token": token })))
}

#[derive(Debug, Deserialize)]
pub struct ClientConfigBody {
    client: String,
    #[serde(default = "default_mode")]
    mode: String,
    /// "write" (default) or "remove" — remove is the undo of write.
    #[serde(default = "default_action")]
    action: String,
}

fn default_mode() -> String {
    "stdio".into()
}

fn default_action() -> String {
    "write".into()
}

pub async fn client_config(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ClientConfigBody>,
) -> ApiResult {
    let all = clients();
    let client = all
        .iter()
        .find(|c| c.id == body.client)
        .ok_or_else(|| ApiError(Error::NotFound(format!("client '{}'", body.client))))?;
    let path = client.path.as_ref().ok_or_else(|| {
        ApiError(Error::Config(format!(
            "{} 的配置由应用自身管理，请复制配置后在其设置界面粘贴",
            client.name
        )))
    })?;

    let http_cfg = state.settings.lock().await.mcp_http.clone();
    let url = endpoint_of(&http_cfg);
    let active_token = if http_cfg.remote_access && !http_cfg.bearer_token.trim().is_empty() {
        Some(http_cfg.bearer_token.trim().to_string())
    } else {
        None
    };
    let use_http = body.mode == "http" && client.supports_http;
    let entry = if use_http {
        http_entry(client, &url, active_token.as_deref())
    } else {
        let (exe, mut args, _) = stdio_command();
        for (_, engine) in state.ws.snapshot() {
            let p = engine.lock().await.config_path().to_path_buf();
            args.push("--config".into());
            args.push(absolute(&p));
        }
        stdio_entry(&exe.to_string_lossy(), &args)
    };

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let backup = path.with_extension(format!(
        "{}.lifecycle-bak",
        path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()
    ));
    let original = std::fs::read_to_string(path).ok();
    if let Some(text) = &original {
        std::fs::write(&backup, text)?;
    }

    let remove = body.action == "remove";
    let updated = match client.format {
        Format::CodexToml => {
            let mut doc = original
                .as_deref()
                .unwrap_or("")
                .parse::<toml_edit::DocumentMut>()
                .map_err(|e| Error::Config(format!("cannot parse {}: {e}", path.display())))?;
            if remove {
                if let Some(servers) = doc.get_mut("mcp_servers").and_then(|i| i.as_table_mut()) {
                    servers.remove("lifecycle");
                }
            } else {
                let text = snippet(client, &entry);
                let patch = text
                    .parse::<toml_edit::DocumentMut>()
                    .map_err(|e| Error::Other(e.to_string()))?;
                let table = patch
                    .get("mcp_servers")
                    .and_then(|s| s.get("lifecycle"))
                    .ok_or_else(|| Error::Other("generated snippet missing table".into()))?
                    .clone();
                let servers = doc
                    .entry("mcp_servers")
                    .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
                let servers = servers
                    .as_table_mut()
                    .ok_or_else(|| Error::Config("mcp_servers is not a table".into()))?;
                servers.set_implicit(true);
                servers["lifecycle"] = table;
            }
            doc.to_string()
        }
        _ => {
            let key = if client.format == Format::Servers {
                "servers"
            } else {
                "mcpServers"
            };
            let mut root: Value = match original.as_deref() {
                Some(text) if !text.trim().is_empty() => serde_json::from_str(text)
                    .map_err(|e| Error::Config(format!("cannot parse {}: {e}", path.display())))?,
                _ => json!({}),
            };
            let obj = root
                .as_object_mut()
                .ok_or_else(|| Error::Config(format!("{} 顶层不是对象", path.display())))?;
            let servers = obj
                .entry(key.to_string())
                .or_insert_with(|| json!({}));
            let servers = servers
                .as_object_mut()
                .ok_or_else(|| Error::Config(format!("{key} 不是对象")))?;
            if remove {
                servers.remove("lifecycle");
            } else {
                servers.insert("lifecycle".into(), entry.clone());
            }
            serde_json::to_string_pretty(&root)? + "\n"
        }
    };

    let tmp = path.with_extension("lifecycle-tmp");
    std::fs::write(&tmp, updated)?;
    std::fs::rename(&tmp, path)?;

    Ok(Json(json!({
        "ok": true,
        "client": client.id,
        "name": client.name,
        "action": if remove { "remove" } else { "write" },
        "mode": if use_http { "http" } else { "stdio" },
        "path": path,
        "backup": if original.is_some() { Some(backup) } else { None::<PathBuf> },
        "note": client.note,
    })))
}