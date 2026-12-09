use std::collections::HashMap;
use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use lifecycle_core::compile::CompileKind;
use lifecycle_core::logs::LogPage;
use lifecycle_core::Error;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{
    ErrorCode, GetPromptRequestParams, GetPromptResponse, GetPromptResult, ListPromptsResult,
    ListResourcesResult, PaginatedRequestParams, Prompt, PromptArgument, PromptMessage,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, Role, ServerCapabilities, ServerConfig,
};
use rmcp::{tool, tool_handler, tool_router, ErrorData, ServerHandler, ServiceExt};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

pub const ALL_TOOLS: &[&str] = &[
    "list_projects",
    "get_status",
    "start_project",
    "stop_project",
    "restart_project",
    "compile_quick",
    "compile_partial",
    "compile_full",
    "compile_package",
    "run_action",
    "cancel_compile",
    "get_logs",
    "watch_logs",
    "reload_config",
    "register_project",
    "configure_service",
    "list_groups",
    "create_group",
    "update_group",
    "delete_group",
    "start_group",
    "stop_group",
    "restart_group",
];

/// Whether a tool is allowed by an expose whitelist. An empty whitelist means
/// "everything except reload_config"; `prefix*` patterns are supported.
pub fn tool_matches(expose: &[String], tool: &str) -> bool {
    if expose.is_empty() {
        return tool != "reload_config";
    }
    expose.iter().any(|pattern| match pattern.strip_suffix('*') {
        Some(prefix) => tool.starts_with(prefix),
        None => pattern == tool,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolInfo {
    pub name: &'static str,
    /// Chinese summary shown in the console.
    pub summary: &'static str,
    pub group: &'static str,
    /// "read" | "control" | "build" | "danger"
    pub risk: &'static str,
    pub default_exposed: bool,
}

pub fn tool_catalog() -> Vec<ToolInfo> {
    let t = |name, summary, group, risk| ToolInfo {
        name,
        summary,
        group,
        risk,
        default_exposed: name != "reload_config",
    };
    vec![
        t("list_projects", "列出全部项目与 profile 状态", "查询", "read"),
        t("get_status", "读取状态、PID、运行时长、最近编译", "查询", "read"),
        t("get_logs", "按正则/游标增量读取运行或编译日志", "查询", "read"),
        t("watch_logs", "标记日志游标，后续只返回增量", "查询", "read"),
        t("start_project", "启动服务并等待就绪", "进程", "control"),
        t("stop_project", "停止服务（进程组 SIGTERM→SIGKILL）", "进程", "control"),
        t("restart_project", "重启服务，可选先快速编译", "进程", "control"),
        t("compile_quick", "增量编译，返回结构化错误", "编译", "build"),
        t("compile_partial", "只编译指定模块/目录", "编译", "build"),
        t("compile_full", "清理后完整编译", "编译", "build"),
        t("compile_package", "打包产物（app/bundle/dist 等，按 compile.package 配置）", "编译", "build"),
        t("run_action", "执行服务的任意自定义构建/生命周期任务（如 Maven clean/test/verify/install/deploy）", "编译", "build"),
        t("cancel_compile", "取消进行中的编译", "编译", "build"),
        t("reload_config", "重载 lifecycle.toml（默认不暴露给 AI）", "配置", "danger"),
        t("register_project", "注册/导入项目：探测工程并生成 lifecycle.toml", "配置", "danger"),
        t("configure_service", "配置服务全部按钮命令（不存在则创建，空串清空可选字段）：启动/快速启动/停止/重启/三档编译/端口/正则", "配置", "danger"),
        t("list_groups", "列出服务分组与成员", "分组", "read"),
        t("create_group", "新建服务分组", "分组", "control"),
        t("update_group", "更新分组名称或成员", "分组", "control"),
        t("delete_group", "删除服务分组", "分组", "control"),
        t("start_group", "一键启动分组内全部服务", "分组", "control"),
        t("stop_group", "一键停止分组内全部服务", "分组", "control"),
        t("restart_group", "一键重启分组内全部服务", "分组", "control"),
    ]
}

/// Tool names an AI client actually sees for a given whitelist.
pub fn effective_tools(expose: &[String]) -> Vec<String> {
    ALL_TOOLS
        .iter()
        .filter(|name| tool_matches(expose, name))
        .map(|s| s.to_string())
        .collect()
}

pub struct Workspace {
    core: Arc<lifecycle_core::workspace::Workspace>,
    watches: Mutex<HashMap<String, u64>>,
}

impl Workspace {
    pub fn load(config_paths: &[PathBuf]) -> lifecycle_core::Result<Self> {
        Ok(Self {
            core: Arc::new(lifecycle_core::workspace::Workspace::load(config_paths)?),
            watches: Mutex::new(HashMap::new()),
        })
    }

    pub fn load_console(config_paths: &[PathBuf]) -> lifecycle_core::Result<Self> {
        Ok(Self {
            core: Arc::new(lifecycle_core::workspace::Workspace::load_console(config_paths)?),
            watches: Mutex::new(HashMap::new()),
        })
    }

    pub fn from_core(core: Arc<lifecycle_core::workspace::Workspace>) -> Self {
        Self {
            core,
            watches: Mutex::new(HashMap::new()),
        }
    }

    fn allows(&self, tool: &str) -> bool {
        tool_matches(&self.core.mcp_policy().expose, tool)
    }
}

#[derive(Clone)]
pub struct LifeCycleServer {
    tool_router: ToolRouter<Self>,
    ws: Arc<Workspace>,
}

fn default_profile() -> String {
    "default".into()
}

fn default_source() -> String {
    "run".into()
}

fn default_lines() -> usize {
    200
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProjectProfileReq {
    /// Project name; optional when only one project is loaded.
    pub project: Option<String>,
    /// Profile name, defaults to "default".
    #[serde(default = "default_profile")]
    pub profile: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct StartReq {
    pub project: Option<String>,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Skip compile and start directly in dev mode (start never compiles).
    #[serde(default)]
    pub fast: bool,
    /// Wait until ready_pattern/ready_port is satisfied.
    #[serde(default = "default_true", rename = "waitForReady")]
    pub wait_for_ready: bool,
    /// Override ready timeout in milliseconds.
    #[serde(rename = "timeoutMs")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct StopReq {
    pub project: Option<String>,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// "term" (default, graceful) or "kill" (immediate).
    pub signal: Option<String>,
    #[serde(rename = "timeoutMs")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RestartReq {
    pub project: Option<String>,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Run compile_quick before restarting.
    #[serde(default)]
    pub recompile: bool,
    #[serde(default = "default_true", rename = "waitForReady")]
    pub wait_for_ready: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CompilePartialReq {
    pub project: Option<String>,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Modules/files/directories to compile.
    pub targets: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct LogsReq {
    pub project: Option<String>,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// "run" or "build".
    #[serde(default = "default_source")]
    pub source: String,
    /// Max lines when no cursor is given.
    #[serde(default = "default_lines")]
    pub lines: usize,
    /// Regex filter.
    pub filter: Option<String>,
    /// Byte cursor from a previous nextCursor / watch_logs.
    pub since: Option<u64>,
}

impl LifeCycleServer {
    pub fn new(ws: Arc<Workspace>) -> Self {
        let mut tool_router = Self::tool_router();
        for tool in ALL_TOOLS {
            if !ws.allows(tool) {
                tool_router.remove_route(tool);
            }
        }
        Self { tool_router, ws }
    }

    fn check_expose(&self, tool: &str) -> lifecycle_core::Result<()> {
        if self.ws.allows(tool) {
            Ok(())
        } else {
            Err(Error::NotFound(format!("tool '{tool}' is not exposed")))
        }
    }

    async fn traced<T, Fut>(
        &self,
        tool: &str,
        input: Value,
        fut: Fut,
    ) -> Result<Json<T>, ErrorData>
    where
        T: Serialize,
        Fut: Future<Output = lifecycle_core::Result<T>>,
    {
        let started = Instant::now();
        let mut hasher = DefaultHasher::new();
        input.to_string().hash(&mut hasher);
        let input_hash = format!("{:016x}", hasher.finish());
        let result = fut.await;
        let exit_code = if result.is_ok() { 0 } else { 1 };
        let trace = json!({
            "tool": tool,
            "input_hash": input_hash,
            "duration_ms": started.elapsed().as_millis() as u64,
            "exit_code": exit_code,
            "ts": lifecycle_core::process::now_ms(),
        });
        eprintln!("{trace}");
        let (exit, output) = match &result {
            Ok(v) => (0, serde_json::to_value(v).unwrap_or(Value::Null)),
            Err(e) => (
                1,
                json!({"error": {"code": e.code(), "message": e.to_string()}}),
            ),
        };
        self.ws.core.call_log().push(
            "mcp",
            tool,
            started.elapsed().as_millis() as u64,
            exit,
            input,
            output,
        );
        match result {
            Ok(v) => Ok(Json(v)),
            Err(e) => Err(to_error_data(e)),
        }
    }
}

fn to_error_data(e: Error) -> ErrorData {
    let code = e.code();
    let hint = match code {
        "BUSY" => Some("another operation is in progress; wait for it or cancel_compile"),
        "NOT_FOUND" => Some("check list_projects for valid project/profile names"),
        "TIMEOUT" => Some("increase timeoutMs or inspect logs for startup progress"),
        "NOT_READY" => Some("process exited or never became ready; inspect the returned logs"),
        "BUILD_FAILED" => Some("fix the reported compile errors, then retry"),
        _ => None,
    };
    ErrorData::new(
        ErrorCode::INTERNAL_ERROR,
        e.to_string(),
        Some(json!({"error": {"code": code, "message": e.to_string(), "hint": hint}})),
    )
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RegisterProjectReq {
    /// Absolute path of the project directory.
    pub path: String,
    /// Optional project name; defaults to the directory name.
    pub name: Option<String>,
    /// Optional readiness port override.
    pub port: Option<u16>,
    /// Optional start command override.
    pub command: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct CompileSpec {
    pub command: String,
    /// maven|gradle|typescript|cargo|go|generic
    pub parser: Option<String>,
    /// Compile timeout in milliseconds (0 restores the 300000 default; omit to keep the current value).
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(untagged)]
pub enum CompileInput {
    Simple(String),
    Detailed(CompileSpec),
}

impl CompileInput {
    pub fn into_parts(self) -> lifecycle_core::config::CompilePatch {
        match self {
            Self::Simple(command) => lifecycle_core::config::CompilePatch {
                command,
                parser: None,
                timeout_ms: None,
            },
            Self::Detailed(spec) => lifecycle_core::config::CompilePatch {
                command: spec.command,
                parser: spec.parser,
                timeout_ms: spec.timeout_ms,
            },
        }
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ActionInput {
    Command(String),
    Full {
        command: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        parser: Option<String>,
        #[serde(default)]
        timeout_ms: Option<u64>,
        #[serde(default)]
        description: Option<String>,
    },
}

impl ActionInput {
    fn into_config(self) -> lifecycle_core::config::ActionConfig {
        match self {
            ActionInput::Command(command) => lifecycle_core::config::ActionConfig {
                command,
                label: None,
                group: None,
                parser: None,
                timeout_ms: 300_000,
                description: None,
            },
            ActionInput::Full {
                command,
                label,
                group,
                parser,
                timeout_ms,
                description,
            } => lifecycle_core::config::ActionConfig {
                command,
                label,
                group,
                parser,
                timeout_ms: timeout_ms.unwrap_or(300_000),
                description,
            },
        }
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RunActionReq {
    pub project: Option<String>,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Action key configured under `actions.<action>` (e.g. 'clean', 'test', 'verify', 'install', 'deploy').
    pub action: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ConfigureServiceReq {
    /// Target project name or directory path. If omitted and only one project is loaded, defaults to it.
    pub project: Option<String>,
    /// Profile identifier (e.g. 'default', 'dev', 'web:dev'). Defaults to 'default'.
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Service name (e.g. 'web', 'desktop', 'api', 'LifeCycle').
    pub service: Option<String>,
    /// Environment name (e.g. 'dev', 'test', 'prod'). Defaults to 'dev'.
    pub env_name: Option<String>,
    /// Working directory relative to project root.
    pub workdir: Option<String>,
    /// Packaged artifact / installer output folder relative to project root (e.g. 'target/release/bundle/dmg', 'dist', 'target').
    pub output_dir: Option<String>,
    /// Environment variables.
    pub env: Option<std::collections::BTreeMap<String, String>>,
    /// [启动] Main start command (e.g. 'cargo run -p lifecycle-app', 'npm run dev').
    pub start_command: Option<String>,
    /// [快速] Fast start command (optional override for fast start button, e.g. skipping checks/rebuilds).
    pub fast_start_command: Option<String>,
    /// [停止] Stop command (optional graceful shutdown command/script, e.g. 'pkill -f lifecycle-app').
    pub stop_command: Option<String>,
    /// [重启] Restart command (optional custom restart command/script).
    pub restart_command: Option<String>,
    /// Readiness regex pattern in logs (e.g. 'Listening on', 'Ready in').
    pub ready_pattern: Option<String>,
    /// Readiness port to probe via TCP/HTTP (e.g. 3000, 8080).
    pub ready_port: Option<u16>,
    /// Readiness probe timeout in milliseconds (defaults to 120000).
    pub ready_timeout_ms: Option<u64>,
    /// [快速编译] Quick incremental compile command (e.g. 'cargo check' or { "command": "cargo check", "parser": "cargo" }).
    pub compile_quick: Option<CompileInput>,
    /// [部分编译] Partial compile command (e.g. 'cargo check -p {targets}' or { "command": "cargo check -p {targets}", "parser": "cargo" }).
    pub compile_partial: Option<CompileInput>,
    /// [全量编译] Full clean compile command (e.g. 'cargo build' or { "command": "cargo build", "parser": "cargo" }).
    pub compile_full: Option<CompileInput>,
    /// [打包] Package/artifact build command (e.g. 'cargo tauri build', 'npm run build').
    pub compile_package: Option<CompileInput>,
    /// Unlimited extensible lifecycle/plugin/script tasks (e.g. Maven clean/validate/test/verify/install/deploy, npm scripts, cargo clippy/test). Value can be a command string or { command, label?, group?, parser?, timeout_ms?, description? }. Empty command deletes that action.
    pub actions: Option<std::collections::BTreeMap<String, ActionInput>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct GroupMemberReq {
    pub project: String,
    #[serde(default = "default_profile")]
    pub profile: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CreateGroupReq {
    pub name: String,
    pub members: Vec<GroupMemberReq>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct UpdateGroupReq {
    pub id: String,
    pub name: Option<String>,
    pub members: Option<Vec<GroupMemberReq>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct GroupIdReq {
    pub id: String,
    #[serde(default = "default_true", rename = "waitForReady")]
    pub wait_for_ready: bool,
}

#[tool_router(router = tool_router)]
impl LifeCycleServer {
    #[tool(description = "【查询全部项目状态】列出所有已注册项目及其全部 profile/环境（如 dev/prod）的运行状态、PID、端口、运行时长及最新编译概要。Agent 连接后的探查首选工具。")]
    async fn list_projects(&self) -> Result<Json<Value>, ErrorData> {
        self.traced("list_projects", json!({}), async {
            let mut out = Vec::new();
            for (name, engine) in self.ws.core.snapshot() {
                let statuses = engine.lock().await.list()?;
                out.push(json!({"project": name, "profiles": statuses}));
            }
            Ok(Value::Array(out))
        })
        .await
    }

    #[tool(description = "【读取服务详细状态】获取指定服务/profile 的实时运行态（running/idle/crashed/starting/stopping）、系统 PID、已运行时长、就绪端口及最近编译结果（耗时/错误数）。用于状态确认与健康检查。")]
    async fn get_status(
        &self,
        Parameters(req): Parameters<ProjectProfileReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("get_status", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("get_status")?;
            let engine = self.ws.core.engine(&project)?;
            let mut guard = engine.lock().await;
            Ok(serde_json::to_value(guard.status(&req.profile)?)?)
        })
        .await
    }

    #[tool(description = "Start a profile; by default waits until ready_pattern or ready_port is satisfied. Returns state, pid, ready and logsTail on failure.")]
    async fn start_project(
        &self,
        Parameters(req): Parameters<StartReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("start_project", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("start_project")?;
            let engine = self.ws.core.engine(&project)?;
            let outcome = lifecycle_core::engine::Engine::start_unlocked(
                &engine,
                &req.profile,
                req.wait_for_ready,
                req.timeout_ms,
            )
            .await?;
            Ok(serde_json::to_value(outcome)?)
        })
        .await
    }

    #[tool(description = "Stop a profile: SIGTERM to the whole process group, grace period, then SIGKILL.")]
    async fn stop_project(
        &self,
        Parameters(req): Parameters<StopReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("stop_project", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("stop_project")?;
            let engine = self.ws.core.engine(&project)?;
            let timeout = if req.signal.as_deref() == Some("kill") {
                Some(0)
            } else {
                req.timeout_ms
            };
            let outcome =
                lifecycle_core::engine::Engine::stop_unlocked(&engine, &req.profile, timeout)
                    .await?;
            Ok(serde_json::to_value(outcome)?)
        })
        .await
    }

    #[tool(description = "Restart a profile (stop then start); optionally recompile with compile_quick first.")]
    async fn restart_project(
        &self,
        Parameters(req): Parameters<RestartReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("restart_project", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("restart_project")?;
            let engine = self.ws.core.engine(&project)?;
            if req.recompile {
                let result = lifecycle_core::engine::Engine::compile_unlocked(
                    &engine,
                    &req.profile,
                    CompileKind::Quick,
                    &[],
                )
                .await?;
                if !result.success {
                    return Err(Error::BuildFailed(format!(
                        "{} errors; first: {}",
                        result.errors.len(),
                        result
                            .errors
                            .first()
                            .map(|d| format!("{}:{}: {}", d.file, d.line, d.message))
                            .unwrap_or_else(|| result.raw.unwrap_or_default())
                    )));
                }
            }
            let outcome = lifecycle_core::engine::Engine::restart_unlocked(
                &engine,
                &req.profile,
                req.wait_for_ready,
            )
            .await?;
            Ok(serde_json::to_value(outcome)?)
        })
        .await
    }

    #[tool(description = "Incremental compile (build cache reused). Returns structured BuildResult with errors/warnings.")]
    async fn compile_quick(
        &self,
        Parameters(req): Parameters<ProjectProfileReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("compile_quick", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("compile_quick")?;
            let engine = self.ws.core.engine(&project)?;
            let mut run = {
                let mut guard = engine.lock().await;
                guard.compile_begin(
                    &req.profile,
                    CompileKind::Quick,
                    &[],
                    std::sync::Arc::new(tokio::sync::Notify::new()),
                )?
            };
            let output = match lifecycle_core::engine::Engine::compile_wait(&mut run).await {
                Ok(o) => o,
                Err(e) => {
                    engine.lock().await.compile_abort(run);
                    return Err(e);
                }
            };
            let result = engine.lock().await.compile_end(run, output)?;
            Ok(serde_json::to_value(result)?)
        })
        .await
    }

    #[tool(description = "Compile only the given modules/files/directories. Returns structured BuildResult.")]
    async fn compile_partial(
        &self,
        Parameters(req): Parameters<CompilePartialReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("compile_partial", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("compile_partial")?;
            let engine = self.ws.core.engine(&project)?;
            let mut run = {
                let mut guard = engine.lock().await;
                guard.compile_begin(
                    &req.profile,
                    CompileKind::Partial,
                    &req.targets,
                    std::sync::Arc::new(tokio::sync::Notify::new()),
                )?
            };
            let output = match lifecycle_core::engine::Engine::compile_wait(&mut run).await {
                Ok(o) => o,
                Err(e) => {
                    engine.lock().await.compile_abort(run);
                    return Err(e);
                }
            };
            let result = engine.lock().await.compile_end(run, output)?;
            Ok(serde_json::to_value(result)?)
        })
        .await
    }

    #[tool(description = "Clean full build. Returns structured BuildResult.")]
    async fn compile_full(
        &self,
        Parameters(req): Parameters<ProjectProfileReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("compile_full", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("compile_full")?;
            let engine = self.ws.core.engine(&project)?;
            let mut run = {
                let mut guard = engine.lock().await;
                guard.compile_begin(
                    &req.profile,
                    CompileKind::Full,
                    &[],
                    std::sync::Arc::new(tokio::sync::Notify::new()),
                )?
            };
            let output = match lifecycle_core::engine::Engine::compile_wait(&mut run).await {
                Ok(o) => o,
                Err(e) => {
                    engine.lock().await.compile_abort(run);
                    return Err(e);
                }
            };
            let result = engine.lock().await.compile_end(run, output)?;
            Ok(serde_json::to_value(result)?)
        })
        .await
    }

    #[tool(description = "Package/build distributable artifacts (app bundle, dist, release binary) using the profile's compile.package command. Returns structured BuildResult.")]
    async fn compile_package(
        &self,
        Parameters(req): Parameters<ProjectProfileReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("compile_package", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("compile_package")?;
            let engine = self.ws.core.engine(&project)?;
            let mut run = {
                let mut guard = engine.lock().await;
                guard.compile_begin(
                    &req.profile,
                    CompileKind::Package,
                    &[],
                    std::sync::Arc::new(tokio::sync::Notify::new()),
                )?
            };
            let output = match lifecycle_core::engine::Engine::compile_wait(&mut run).await {
                Ok(o) => o,
                Err(e) => {
                    engine.lock().await.compile_abort(run);
                    return Err(e);
                }
            };
            let result = engine.lock().await.compile_end(run, output)?;
            Ok(serde_json::to_value(result)?)
        })
        .await
    }

    #[tool(description = "Cancel an in-progress compile of a profile.")]
    async fn cancel_compile(
        &self,
        Parameters(req): Parameters<ProjectProfileReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("cancel_compile", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("cancel_compile")?;
            let engine = self.ws.core.engine(&project)?;
            let cancelled = engine.lock().await.cancel_compile(&req.profile)?;
            Ok(json!({"cancelled": cancelled}))
        })
        .await
    }

    #[tool(description = "【增量读取运行或编译日志】支持按 regex 正则过滤和游标增量读取运行日志 (source='run') 或构建编译日志 (source='build')。服务异常崩溃或编译失败时，首选此工具提取最新报错进行分析与自愈。")]
    async fn get_logs(
        &self,
        Parameters(req): Parameters<LogsReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("get_logs", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("get_logs")?;
            let engine = self.ws.core.engine(&project)?;
            let watch_key = format!("{}/{}/{}", project, req.profile, req.source);
            let since = match req.since {
                Some(c) => Some(c),
                None => self.ws.watches.lock().await.get(&watch_key).copied(),
            };
            let page: LogPage = engine.lock().await.logs(
                &req.profile,
                &req.source,
                req.lines,
                req.filter.as_deref(),
                since,
            )?;
            self.ws
                .watches
                .lock()
                .await
                .insert(watch_key, page.next_cursor);
            Ok(json!({"lines": page.lines, "nextCursor": page.next_cursor}))
        })
        .await
    }

    #[tool(description = "Mark the current end of a log stream; subsequent get_logs calls return only increments.")]
    async fn watch_logs(
        &self,
        Parameters(req): Parameters<LogsReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("watch_logs", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("watch_logs")?;
            let engine = self.ws.core.engine(&project)?;
            let cursor = engine.lock().await.log_len(&req.profile, &req.source)?;
            let watch_key = format!("{}/{}/{}", project, req.profile, req.source);
            self.ws.watches.lock().await.insert(watch_key, cursor);
            Ok(json!({"cursor": cursor}))
        })
        .await
    }

    #[tool(description = "Reload lifecycle.toml without restarting. Not exposed to AI by default.")]
    async fn reload_config(
        &self,
        Parameters(req): Parameters<ProjectProfileReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("reload_config", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("reload_config")?;
            self.ws.core.engine(&project)?.lock().await.reload_config()?;
            Ok(json!({"ok": true}))
        })
        .await
    }

    #[tool(description = "【注册/导入工程】通过绝对目录路径将本地项目导入 LifeCycle。自动探查工程技术栈（Rust/Node/Java/Go/Python 等），若工程缺少 lifecycle.toml 则自动生成初始配置并实时热加载接入。当用户要求配置新项目时必须首先执行的第一步。")]
    async fn register_project(
        &self,
        Parameters(req): Parameters<RegisterProjectReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("register_project", input, async {
            if !self.ws.allows("register_project") {
                return Err(Error::NotFound("tool 'register_project' is not exposed".into()));
            }
            let root = std::fs::canonicalize(&req.path)
                .map_err(|_| Error::Config(format!("directory not found: {}", req.path)))?;
            if !root.is_dir() {
                return Err(Error::Config(format!("not a directory: {}", root.display())));
            }
            let existing = lifecycle_core::yaml_config::resolve_project_config(&root);
            let generated = existing.is_none();
            let config_path = if let Some(p) = existing {
                p
            } else {
                let detected = lifecycle_core::detect::detect(&root);
                let name = req.name.clone().unwrap_or_else(|| {
                    root.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "project".into())
                });
                let has_command = req
                    .command
                    .as_deref()
                    .is_some_and(|c| !c.trim().is_empty())
                    || !detected.start_command.is_empty();
                if !has_command {
                    return Err(Error::Config(
                        "cannot detect a start command for this directory; provide 'command'".into(),
                    ));
                }
                lifecycle_core::yaml_config::init_yaml_project(
                    &root,
                    &name,
                    &detected,
                    req.port,
                    req.command.as_deref(),
                )?
            };
            let project = self.ws.core.register(&config_path)?;
            Ok(json!({"project": project, "path": config_path, "generated": generated}))
        })
        .await
    }

    #[tool(description = "【执行自定义构建/生命周期任务】执行在服务 actions 中配置的任意命名任务（例如 Maven 的 clean/validate/test/verify/install/deploy、Plugins 目标或 Cargo/npm 脚本），实时流式输出日志并返回结构化结果。")]
    async fn run_action(
        &self,
        Parameters(req): Parameters<RunActionReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("run_action", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("run_action")?;
            let engine = self.ws.core.engine(&project)?;
            let mut run = {
                let mut guard = engine.lock().await;
                guard.action_begin(&req.profile, &req.action, Arc::new(tokio::sync::Notify::new()))?
            };
            let output = match lifecycle_core::engine::Engine::compile_wait(&mut run).await {
                Ok(o) => o,
                Err(e) => {
                    engine.lock().await.compile_abort(run);
                    return Err(e);
                }
            };
            let result = engine.lock().await.compile_end(run, output)?;
            Ok(serde_json::to_value(result)?)
        })
        .await
    }

    #[tool(description = "【配置服务与可扩展任务】核心配置工具！在 ~/.lifecycle/projects/<project>/services/<svc>/service[-<env>].yaml（集中托管，不污染项目目录）中配置服务的完整生命周期（热重载生效）。\n固定高频控制：\n- start_command / fast_start_command / stop_command / restart_command\n- compile_quick / compile_partial / compile_full / compile_package\n- output_dir: 打包产物/安装包输出目录（供界面一键打开文件夹）\n无限扩展构建/插件任务：\n- actions: 任意数量的自定义任务映射（如 Maven Lifecycle 的 clean/validate/test/verify/install/deploy、Plugins 目标、npm scripts、cargo test/clippy），每项可传命令字符串或 { command, label?, group?, parser?, timeout_ms?, description? }，空命令删除对应任务。")]
    async fn configure_service(
        &self,
        Parameters(req): Parameters<ConfigureServiceReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("configure_service", input, async {
            let project = self.ws.core.resolve_project(&req.project)?;
            self.check_expose("configure_service")?;
            let engine = self.ws.core.engine(&project)?;
            let path = engine.lock().await.config_path().to_path_buf();
            let actions = req.actions.map(|m| {
                m.into_iter()
                    .map(|(k, v)| (k, v.into_config()))
                    .collect()
            });
            let patch = lifecycle_core::config::ProfilePatch {
                service: req.service.clone(),
                env_name: req.env_name.clone(),
                workdir: req.workdir.clone(),
                output_dir: req.output_dir.clone(),
                env: req.env.clone(),
                start_command: req.start_command.clone(),
                fast_start_command: req.fast_start_command.clone(),
                stop_command: req.stop_command.clone(),
                restart_command: req.restart_command.clone(),
                ready_pattern: req.ready_pattern.clone(),
                ready_port: req.ready_port,
                ready_timeout_ms: req.ready_timeout_ms,
                compile_quick: req.compile_quick.map(|s| s.into_parts()),
                compile_partial: req.compile_partial.map(|s| s.into_parts()),
                compile_full: req.compile_full.map(|s| s.into_parts()),
                compile_package: req.compile_package.map(|s| s.into_parts()),
                actions,
            };
            lifecycle_core::config::update_profile(&path, &req.profile, &patch)?;
            engine.lock().await.reload_config()?;
            Ok(json!({"ok": true, "project": project, "profile": req.profile, "config_path": path}))
        })
        .await
    }

    #[tool(description = "List service groups with their members.")]
    async fn list_groups(&self) -> Result<Json<Value>, ErrorData> {
        self.traced("list_groups", json!({}), async {
            if !self.ws.allows("list_groups") {
                return Err(Error::NotFound("tool 'list_groups' is not exposed".into()));
            }
            Ok(serde_json::to_value(self.ws.core.groups().load()?)?)
        })
        .await
    }

    #[tool(description = "Create a service group from project/profile members.")]
    async fn create_group(
        &self,
        Parameters(req): Parameters<CreateGroupReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("create_group", input, async {
            if !self.ws.allows("create_group") {
                return Err(Error::NotFound("tool 'create_group' is not exposed".into()));
            }
            let members: Vec<lifecycle_core::groups::GroupMember> = req
                .members
                .iter()
                .map(|m| lifecycle_core::groups::GroupMember { project: m.project.clone(), profile: m.profile.clone() })
                .collect();
            lifecycle_core::groups::validate(&req.name, &members)?;
            let group = lifecycle_core::groups::Group {
                id: lifecycle_core::groups::new_id(),
                name: req.name.clone(),
                members,
                created_at_ms: lifecycle_core::process::now_ms(),
            };
            let mut groups = self.ws.core.groups().load()?;
            groups.push(group.clone());
            self.ws.core.groups().save(&groups)?;
            Ok(serde_json::to_value(group)?)
        })
        .await
    }

    #[tool(description = "Update a group's name and/or members.")]
    async fn update_group(
        &self,
        Parameters(req): Parameters<UpdateGroupReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("update_group", input, async {
            if !self.ws.allows("update_group") {
                return Err(Error::NotFound("tool 'update_group' is not exposed".into()));
            }
            let mut groups = self.ws.core.groups().load()?;
            let group = groups
                .iter_mut()
                .find(|g| g.id == req.id)
                .ok_or_else(|| Error::NotFound(format!("group '{}'", req.id)))?;
            if let Some(name) = &req.name {
                group.name = name.clone();
            }
            if let Some(members) = &req.members {
                group.members = members
                    .iter()
                    .map(|m| lifecycle_core::groups::GroupMember { project: m.project.clone(), profile: m.profile.clone() })
                    .collect();
            }
            lifecycle_core::groups::validate(&group.name, &group.members)?;
            let updated = group.clone();
            self.ws.core.groups().save(&groups)?;
            Ok(serde_json::to_value(updated)?)
        })
        .await
    }

    #[tool(description = "Delete a service group (does not stop its services).")]
    async fn delete_group(
        &self,
        Parameters(req): Parameters<GroupIdReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("delete_group", input, async {
            if !self.ws.allows("delete_group") {
                return Err(Error::NotFound("tool 'delete_group' is not exposed".into()));
            }
            let mut groups = self.ws.core.groups().load()?;
            let pos = groups
                .iter()
                .position(|g| g.id == req.id)
                .ok_or_else(|| Error::NotFound(format!("group '{}'", req.id)))?;
            let removed = groups.remove(pos);
            self.ws.core.groups().save(&groups)?;
            Ok(serde_json::to_value(removed)?)
        })
        .await
    }

    #[tool(description = "Start every service in a group; returns per-member results.")]
    async fn start_group(
        &self,
        Parameters(req): Parameters<GroupIdReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("start_group", input, async {
            self.run_group(&req.id, "start", req.wait_for_ready).await
        })
        .await
    }

    #[tool(description = "Stop every service in a group; returns per-member results.")]
    async fn stop_group(
        &self,
        Parameters(req): Parameters<GroupIdReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("stop_group", input, async {
            self.run_group(&req.id, "stop", false).await
        })
        .await
    }

    #[tool(description = "Restart every service in a group; returns per-member results.")]
    async fn restart_group(
        &self,
        Parameters(req): Parameters<GroupIdReq>,
    ) -> Result<Json<Value>, ErrorData> {
        let input = serde_json::to_value(&req).unwrap_or_default();
        self.traced("restart_group", input, async {
            self.run_group(&req.id, "restart", req.wait_for_ready).await
        })
        .await
    }
}

impl LifeCycleServer {
    async fn run_group(&self, id: &str, op: &str, wait: bool) -> lifecycle_core::Result<Value> {
        if !self.ws.allows(&format!("{op}_group")) {
            return Err(Error::NotFound(format!("tool '{op}_group' is not exposed")));
        }
        let groups = self.ws.core.groups().load()?;
        let group = groups
            .iter()
            .find(|g| g.id == id)
            .ok_or_else(|| Error::NotFound(format!("group '{id}'")))?;
        let mut results = Vec::new();
        for m in &group.members {
            let outcome: lifecycle_core::Result<String> = async {
                let engine = self.ws.core.engine(&m.project)?;
                match op {
                    "start" => Ok(format!(
                        "{:?}",
                        lifecycle_core::engine::Engine::start_unlocked(&engine, &m.profile, wait, None)
                            .await?
                            .state
                    )),
                    "stop" => Ok(format!(
                        "{:?}",
                        lifecycle_core::engine::Engine::stop_unlocked(&engine, &m.profile, None)
                            .await?
                            .state
                    )),
                    _ => Ok(format!(
                        "{:?}",
                        lifecycle_core::engine::Engine::restart_unlocked(&engine, &m.profile, wait)
                            .await?
                            .state
                    )),
                }
            }
            .await;
            match outcome {
                Ok(state) => results.push(json!({"project": m.project, "profile": m.profile, "ok": true, "state": state})),
                Err(e) => results.push(json!({"project": m.project, "profile": m.profile, "ok": false, "error": e.to_string()})),
            }
        }
        Ok(json!({"group": group.name, "results": results}))
    }
}

const SERVER_INSTRUCTIONS: &str = r#"# LifeCycle MCP Server Instructions for AI Harnesses & Agents

## 1. 核心定位 (Role & Purpose)
LifeCycle 是开发者的本地微服务与项目生命周期管理中枢，替代传统 IDE 繁杂的 Run/Debug 配置与进程控制台。
它负责托管本地服务运行、健康检查、执行三档编译（增量快速 / 指定模块部分 / 全量完整 / 打包）、实时捕获控制台日志，并驱动前端 UI 的 7 大高频控制按钮。

## 2. Agent 接入后该做什么 (Standard Operating Procedures)

### 场景一：用户要求“配置项目” (e.g. "给 lifeCycle 配置一下 /Users/arbor/IdeaProjects/LifeCycle")
当收到配置项目的需求时，请严格按以下 4 步执行：
1. 【注册项目】：调用 `register_project(path="/path/to/project")`。
   - LifeCycle 自动探查目录并在工程根目录下创建或验证 `lifecycle.toml`，将其接入管理。
2. 【分析工程架构与技术栈】：
   - 检查代码库核心文件（如 Cargo.toml, package.json, pom.xml, go.mod, tauri.conf.json 等）。
   - 确定服务的启动方式、工作目录 `workdir`、服务端口 `ready_port`、以及就绪日志特征 `ready_pattern`。
3. 【全面配置 7 大核心动作按钮】：调用 `configure_service`，尽量把以下 7 个按钮对应的命令全部配置完整：
   - `start_command`: 【启动按钮】正常启动服务命令（如 `cargo run -p app --bin app` 或 `npm run dev`）。
   - `fast_start_command`: 【快速启动按钮】轻量/跳过检查的快速启动命令（如跳过冗余校验或热重载拉起）。
   - `stop_command`: 【停止按钮】优雅停机命令或脚本（可选，LifeCycle 默认自动向进程组发 SIGTERM）。
   - `restart_command`: 【重启按钮】自定义重启脚本（可选）。
   - `compile_quick`: 【快速编译按钮】最常用增量检查命令（如 `cargo check` 或 `npm run typecheck`）。
   - `compile_partial`: 【部分编译按钮】指定子模块或文件编译模板，支持 `{targets}` 占位符（如 `cargo check -p {targets}`）。
   - `compile_full`: 【全量编译按钮】完整打包前构建（如 `cargo build` 或 `npm run build`）。
   - `ready_port`: 服务监听端口（如 3000, 5173, 8080），用于就绪检测和端口占用自愈。
   - `ready_pattern`: 服务启动成功在控制台打印的日志关键字正则（如 `Local:|ready in|Started`）。
4. 【验证与汇报】：
   - 调用 `compile_quick` 验证编译命令是否正常工作；
   - 汇报配置结果，列出服务名、环境名（dev/test/prod）以及 7 个按钮的具体命令。

### 场景二：服务崩溃或编译报错 (Diagnose & Fix)
1. 调用 `get_status` 查询目标服务的当前状态（running, idle, crashed）、PID 和最近编译结果；
2. 若服务异常，调用 `get_logs(source="run", lines=100)` 查看运行控制台最近报错；
3. 若编译报错，调用 `get_logs(source="build", lines=100)` 查看构建报错详情；
4. 修复代码或配置后，调用 `compile_quick` 重新验证，并调用 `restart_project` 重启服务。

### 场景三：同一个项目下的多个服务与多环境 (Multi-Service & Multi-Environment)
- 一个项目可包含多个服务（如 Web 前端 + Tauri 桌面端），通过多次调用 `configure_service(service="web")` 和 `configure_service(service="desktop")` 分别管理。
- 区分环境时，通过 `env_name`（如 "dev", "test", "prod"）和对应 `profile` 区分配置。
"#;

#[tool_handler(router = self.tool_router)]
impl ServerHandler for LifeCycleServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::default();
        info.capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_prompts()
            .enable_resources()
            .build();
        info.server_info = rmcp::model::Implementation::new("lifecycle", env!("CARGO_PKG_VERSION"))
            .with_title("LifeCycle")
            .with_description("本地项目生命周期管理中枢：启停 / 7按钮命令配置 / 三档编译 / 日志诊断");
        info.instructions = Some(SERVER_INSTRUCTIONS.into());
        info
    }

    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> impl Future<Output = Result<ListPromptsResult, ErrorData>> + rmcp::service::MaybeSendFuture + '_ {
        let prompts = vec![
            Prompt::new(
                "onboard_project",
                Some("引导 AI 将一个本地项目注册并一键配置到 LifeCycle 中（全自动探测、补全 7 大控制按钮命令、并验证）"),
                Some(vec![
                    PromptArgument::new("path")
                        .with_description("项目根目录绝对路径 (如 /Users/arbor/IdeaProjects/LifeCycle)")
                        .with_required(true),
                    PromptArgument::new("service_name")
                        .with_description("服务名称 (可选，默认使用目录名或项目名)")
                        .with_required(false),
                    PromptArgument::new("env_name")
                        .with_description("环境名称 (dev/test/prod，默认为 dev)")
                        .with_required(false),
                ]),
            ).with_title("一键配置新项目到 LifeCycle"),
            Prompt::new(
                "configure_service_commands",
                Some("为目标服务配置 7 大核心动作按钮命令：启动/快速/停止/重启/快速编译/部分编译/全量编译"),
                Some(vec![
                    PromptArgument::new("project")
                        .with_description("目标项目名称 (如 LifeCycle)")
                        .with_required(true),
                    PromptArgument::new("service")
                        .with_description("服务名称 (如 web, api, app)")
                        .with_required(true),
                    PromptArgument::new("profile")
                        .with_description("Profile 名称 (默认 default)")
                        .with_required(false),
                ]),
            ).with_title("配置服务 7 大动作按钮命令"),
            Prompt::new(
                "diagnose_service",
                Some("排查服务的启动崩溃 (crashed) 或编译报错，提取控制台日志并定位原因"),
                Some(vec![
                    PromptArgument::new("project")
                        .with_description("目标项目名称 (可选)")
                        .with_required(false),
                    PromptArgument::new("profile")
                        .with_description("Profile 名称 (默认 default)")
                        .with_required(false),
                ]),
            ).with_title("诊断服务异常与编译错误"),
        ];
        std::future::ready(Ok(ListPromptsResult::with_all_items(prompts)))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> impl Future<Output = Result<GetPromptResponse, ErrorData>> + rmcp::service::MaybeSendFuture + '_ {
        let name = request.name.clone();
        let args = request.arguments.unwrap_or_default();
        let prompt_text = match name.as_str() {
            "onboard_project" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let svc = args.get("service_name").and_then(|v| v.as_str()).unwrap_or("default");
                let env = args.get("env_name").and_then(|v| v.as_str()).unwrap_or("dev");
                format!(
                    "请帮我将项目配置到 LifeCycle 中：\n1. 项目路径: {path}\n2. 服务名称: {svc}\n3. 环境: {env}\n\n执行要求：\n第一步：调用 register_project(path=\"{path}\")；\n第二步：分析该工程代码结构，确定启动命令、端口号和编译工具；\n第三步：调用 configure_service 完整配置 UI 界面的 7 大核心动作按钮：启动 (start_command)、快速启动 (fast_start_command)、停止 (stop_command)、重启 (restart_command)、快速编译 (compile_quick)、部分编译 (compile_partial)、全量编译 (compile_full) 以及 ready_port；\n第四步：调用 compile_quick 验证编译是否通过，并向我汇报。"
                )
            }
            "configure_service_commands" => {
                let proj = args.get("project").and_then(|v| v.as_str()).unwrap_or("");
                let svc = args.get("service").and_then(|v| v.as_str()).unwrap_or("default");
                let prof = args.get("profile").and_then(|v| v.as_str()).unwrap_or("default");
                format!(
                    "请为项目 [{proj}] 的服务 [{svc}] (profile: {prof}) 检查并补齐 7 大动作按钮命令：\n- 启动 (start_command)\n- 快速启动 (fast_start_command)\n- 停止 (stop_command)\n- 重启 (restart_command)\n- 快速编译 (compile_quick)\n- 部分编译 (compile_partial)\n- 全量编译 (compile_full)\n- 就绪端口 (ready_port)\n调用 configure_service 进行更新。"
                )
            }
            "diagnose_service" => {
                let proj = args.get("project").and_then(|v| v.as_str()).unwrap_or("");
                let prof = args.get("profile").and_then(|v| v.as_str()).unwrap_or("default");
                format!(
                    "请诊断服务状态与异常：\n1. 调用 get_status(project=\"{proj}\", profile=\"{prof}\") 检查服务运行状态和 PID；\n2. 若服务异常退出或崩溃，调用 get_logs(project=\"{proj}\", profile=\"{prof}\", source=\"run\", lines=100) 提取控制台运行日志；\n3. 若最近编译失败，调用 get_logs(project=\"{proj}\", profile=\"{prof}\", source=\"build\", lines=100) 提取编译报错；\n4. 针对性分析问题根因，给出修复方案。"
                )
            }
            _ => format!("未知 Prompt: {name}"),
        };

        let message = PromptMessage::new_text(Role::User, prompt_text);
        std::future::ready(Ok(GetPromptResult::new(vec![message]).into()))
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> impl Future<Output = Result<ListResourcesResult, ErrorData>> + rmcp::service::MaybeSendFuture + '_ {
        let resources = vec![
            Resource::new("lifecycle://status", "lifecycle_status")
                .with_title("所有项目与服务的实时运行状态快照")
                .with_description("包含所有已加载项目的服务名、环境、PID、端口、运行时长及最新编译状态 (JSON)")
                .with_mime_type("application/json"),
            Resource::new("lifecycle://docs/workflow", "lifecycle_workflow_docs")
                .with_title("LifeCycle 配置规范与 7 大按钮设计指南")
                .with_description("详细解释 lifecycle.toml 各配置项、7 大按钮映射关系、多环境配置最佳实践 (Markdown)")
                .with_mime_type("text/markdown"),
        ];
        std::future::ready(Ok(ListResourcesResult::with_all_items(resources)))
    }

    fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> impl Future<Output = Result<ReadResourceResponse, ErrorData>> + rmcp::service::MaybeSendFuture + '_ {
        let uri = request.uri.clone();
        let ws = self.ws.clone();
        async move {
            match uri.as_str() {
                "lifecycle://status" => {
                    let mut list = Vec::new();
                    for (name, engine) in ws.core.snapshot() {
                        let statuses = engine.lock().await.list().map_err(to_error_data)?;
                        list.push(json!({
                            "project": name,
                            "profiles": statuses,
                        }));
                    }
                    let content = serde_json::to_string_pretty(&list).map_err(|e| {
                        ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None)
                    })?;
                    Ok(ReadResourceResult::new(vec![ResourceContents::text(
                        content,
                        uri,
                    )]).into())
                }
                "lifecycle://docs/workflow" => {
                    let docs = SERVER_INSTRUCTIONS;
                    Ok(ReadResourceResult::new(vec![ResourceContents::text(
                        docs,
                        uri,
                    )]).into())
                }
                _ => Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!("Resource not found: {uri}"),
                    None,
                )),
            }
        }
    }
}

pub use lifecycle_core::workspace::scan_projects;
pub use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;

/// Streamable HTTP + SSE transport, mountable into any tower/axum router.
/// 会话管理器由调用方持有，以便读取活跃会话数（真实连接数）。
pub fn streamable_http_service(
    core: Arc<lifecycle_core::workspace::Workspace>,
    sessions: Arc<LocalSessionManager>,
) -> rmcp::transport::streamable_http_server::StreamableHttpService<LifeCycleServer, LocalSessionManager>
{
    rmcp::transport::streamable_http_server::StreamableHttpService::new(
        move || Ok(LifeCycleServer::new(Arc::new(Workspace::from_core(core.clone())))),
        sessions,
        rmcp::transport::streamable_http_server::StreamableHttpServerConfig::default(),
    )
}

pub async fn serve_stdio(config_paths: Vec<PathBuf>) -> anyhow::Result<()> {
    let ws = Arc::new(Workspace::load_console(&config_paths)?);
    tokio::spawn(lifecycle_core::workspace::watch_external(ws.core.clone()));
    let server = LifeCycleServer::new(ws);
    let service = server.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}