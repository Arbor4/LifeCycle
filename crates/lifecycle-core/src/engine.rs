use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use regex::Regex;
use serde::Serialize;
use tokio::process::Child;
use tokio::sync::{Mutex, Notify};

use crate::compile::{
    self, ActiveCompile, BuildResult, BuildSummary, CompileControl, CompileKind, CompileRun,
};
use crate::config::{Config, ProjectPaths, StartConfig};
use crate::error::{Error, Result};
use crate::logs::{LogHub, LogPage};
use crate::process::{
    self, now_ms, ReadyKind, ReadyOutcome, RunRecord, State, StateStore,
};

#[derive(Debug, Clone, Serialize)]
pub struct ProfileStatus {
    pub profile: String,
    pub service: String,
    pub env_name: String,
    pub state: State,
    pub pid: Option<u32>,
    pub started_at_ms: Option<u64>,
    pub uptime_ms: Option<u64>,
    pub command: Option<String>,
    pub fast_start_command: Option<String>,
    pub stop_command: Option<String>,
    pub restart_command: Option<String>,
    pub workdir: Option<String>,
    pub output_dir: Option<String>,
    pub port: Option<u16>,
    pub compile_quick: Option<String>,
    pub compile_partial: Option<String>,
    pub compile_full: Option<String>,
    pub compile_package: Option<String>,
    pub actions: std::collections::BTreeMap<String, crate::config::ActionConfig>,
    pub last_build: Option<BuildSummary>,
    pub compiling: Option<ActiveCompile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartOutcome {
    pub state: State,
    pub pid: u32,
    pub ready: bool,
    pub logs_tail: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StopOutcome {
    pub state: State,
    pub exit_code: Option<i32>,
}

/// In-flight startup handed between lock-free phases so waiting for readiness
/// never blocks status/SSE polls or sibling services in the same project.
pub struct StartRun {
    pub profile: String,
    pub record: RunRecord,
    pub child: Child,
    pub start_cfg: StartConfig,
    pub hub: LogHub,
    pub buffer_lines: usize,
}

pub enum StartBegin {
    Done(StartOutcome),
    Pending(StartRun),
}

/// In-flight stop handed between lock-free phases so graceful shutdown hooks
/// and SIGTERM grace periods never block sibling services or SSE updates.
pub struct StopRun {
    pub profile: String,
    pub pid: u32,
    pub child: Option<Child>,
    pub timeout_ms: u64,
    pub stop_command: Option<String>,
    pub workdir: PathBuf,
    pub env: BTreeMap<String, String>,
}

/// Optional custom restart hook executed between stop and start without holding Engine lock.
pub struct RestartHook {
    pub command: String,
    pub workdir: PathBuf,
    pub env: BTreeMap<String, String>,
}

pub struct Engine {
    config_path: PathBuf,
    config: Config,
    paths: ProjectPaths,
    store: StateStore,
    hub: LogHub,
    children: HashMap<String, Child>,
    compiling: HashMap<String, CompileControl>,
    starting: HashSet<String>,
    builds_path: PathBuf,
}

impl Engine {
    pub fn new(config_path: &Path) -> Result<Self> {
        let config = Config::load(config_path)?;
        let paths = ProjectPaths::new(config_path, &config);
        let store = StateStore::new(&paths.state_file);
        let hub = LogHub::new(&paths.log_dir);
        let builds_path = paths.builds_file();
        Ok(Self {
            config_path: config_path.to_path_buf(),
            config,
            paths,
            store,
            hub,
            children: HashMap::new(),
            compiling: HashMap::new(),
            starting: HashSet::new(),
            builds_path,
        })
    }

    pub fn reload_config(&mut self) -> Result<()> {
        self.config = Config::load(&self.config_path)?;
        self.paths = ProjectPaths::new(&self.config_path, &self.config);
        self.hub = LogHub::new(&self.paths.log_dir);
        self.store = StateStore::new(&self.paths.state_file);
        self.builds_path = self.paths.builds_file();
        Ok(())
    }

    pub fn project_name(&self) -> &str {
        &self.config.project.name
    }

    pub fn project_root(&self) -> &Path {
        &self.paths.root
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// Resolve the best config file path for a specific profile (for "Open Config File").
    pub fn profile_config_path(&self, profile: &str) -> PathBuf {
        if crate::yaml_config::is_yaml_project(&self.config_path) {
            if let Ok(cfg) = self.config.profile(profile) {
                let (svc, env) = parse_service_and_env(
                    profile,
                    cfg.service.as_deref(),
                    cfg.env_name.as_deref(),
                );
                let svc_dir = crate::yaml_config::lifecycle_dir(&self.config_path)
                    .join("services")
                    .join(&svc);
                for candidate in [
                    svc_dir.join(format!("service-{env}.yaml")),
                    svc_dir.join(format!("service-{env}.yml")),
                    svc_dir.join("service.yaml"),
                    svc_dir.join("service.yml"),
                ] {
                    if candidate.is_file() {
                        return candidate;
                    }
                }
            }
        }
        self.config_path.clone()
    }

    /// Resolve the packaged artifact / installer folder for a profile (for "Open Output Folder").
    pub fn resolve_output_dir(&self, profile: &str) -> Result<PathBuf> {
        let profile_cfg = self.config.profile(profile)?;
        let workdir = self.paths.workdir(profile_cfg);

        if let Some(custom) = &profile_cfg.output_dir {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                let p = Path::new(trimmed);
                if p.is_absolute() && p.exists() {
                    return Ok(p.to_path_buf());
                }
                let from_root = self.paths.root.join(p);
                if from_root.exists() {
                    return Ok(from_root);
                }
                let from_work = workdir.join(p);
                if from_work.exists() {
                    return Ok(from_work);
                }
                // Return configured path even if not yet created so caller can report or open parent
                if let Some(parent) = from_root.parent() {
                    if parent.exists() {
                        return Ok(parent.to_path_buf());
                    }
                }
                return Ok(from_root);
            }
        }

        // Auto-probe common build/installer output folders
        for base in [&workdir, &self.paths.root] {
            for rel in [
                "target/release/bundle/dmg",
                "target/release/bundle/macos",
                "target/release/bundle",
                "target/release",
                "dist",
                "target",
                "build/libs",
                "build",
                "out",
            ] {
                let cand = base.join(rel);
                if cand.is_dir() {
                    return Ok(cand);
                }
            }
        }

        Ok(workdir)
    }

    /// Run a custom named action configured under `actions.<name>` using the same compile pipeline.
    pub fn action_begin(
        &mut self,
        profile: &str,
        action: &str,
        cancel: Arc<Notify>,
    ) -> Result<CompileRun> {
        let profile_cfg = self.config.profile(profile)?.clone();
        let act_cfg = profile_cfg.actions.get(action).ok_or_else(|| {
            Error::NotFound(format!(
                "action '{action}' not configured for profile '{profile}'"
            ))
        })?;
        let command = act_cfg.command.clone();
        if command.trim().is_empty() {
            return Err(Error::Config(format!("action '{action}' has an empty command")));
        }
        if self.compiling.contains_key(profile) {
            return Err(Error::Busy(format!("profile '{profile}' is already compiling")));
        }
        let lock = compile::acquire_lock_with_meta(
            self.paths.lock_dir(),
            profile,
            CompileKind::Full,
            action,
        )?;

        let spawned = compile::spawn_compile(
            &command,
            &self.paths.workdir(&profile_cfg),
            &profile_cfg.env,
            self.config.logs.color,
        );
        let (child, pid) = match spawned {
            Ok(v) => v,
            Err(e) => {
                compile::release_lock(&lock);
                return Err(e);
            }
        };
        compile::set_lock_child_pid(&lock, pid);
        self.compiling.insert(
            profile.into(),
            CompileControl {
                pid,
                kind: CompileKind::Full,
                label: action.to_string(),
                started_at_ms: now_ms(),
                cancel: cancel.clone(),
            },
        );

        let build_log = self.paths.log_file(profile, "build");
        if let Ok(mut f) = crate::logs::reset_log_file(&build_log) {
            use std::io::Write;
            let _ = writeln!(f, "[lifecycle] action:{action} {profile}: {command}");
        }
        Ok(CompileRun {
            profile: profile.into(),
            kind: CompileKind::Full,
            parser: act_cfg.parser.clone(),
            timeout_ms: act_cfg.timeout_ms,
            child: Some(child),
            pid,
            lock,
            cancel,
            started: Instant::now(),
            build_log,
            stop_timeout_ms: self.config.process.stop_timeout_ms,
        })
    }

    pub fn log_len(&self, profile: &str, source: &str) -> Result<u64> {
        self.config.profile(profile)?;
        Ok(std::fs::metadata(self.hub.path(profile, source))
            .map(|m| m.len())
            .unwrap_or(0))
    }

    pub fn list(&mut self) -> Result<Vec<ProfileStatus>> {
        self.reap_exited()?;
        let records = self.store.load()?;
        let builds = compile::load_builds(&self.builds_path)?;
        Ok(self
            .config
            .profiles
            .iter()
            .map(|(name, cfg)| {
                let active = self.active_compile(name);
                status_from(name, cfg, records.get(name), builds.get(name), active)
            })
            .collect())
    }

    pub fn status(&mut self, profile: &str) -> Result<ProfileStatus> {
        self.reap_exited()?;
        let cfg = self.config.profile(profile)?;
        let records = self.store.load()?;
        let builds = compile::load_builds(&self.builds_path)?;
        let active = self.active_compile(profile);
        Ok(status_from(
            profile,
            cfg,
            records.get(profile),
            builds.get(profile),
            active,
        ))
    }

    pub fn hub(&self) -> crate::logs::LogHub {
        self.hub.clone()
    }

    pub fn is_compiling(&self, profile: &str) -> bool {
        self.active_compile(profile).is_some()
    }

    pub fn active_compile(&self, profile: &str) -> Option<ActiveCompile> {
        if let Some(ctrl) = self.compiling.get(profile) {
            return Some(ActiveCompile {
                kind: ctrl.kind,
                label: ctrl.label.clone(),
                started_at_ms: ctrl.started_at_ms,
            });
        }
        compile::read_active_lock(self.paths.lock_dir(), profile).map(|(a, _)| a)
    }

    /// 就绪后退出进程无人回收会变成僵尸（kill(pid,0) 仍为真），状态将永远停在
    /// Running；每次状态轮询时 try_wait 回收并落盘 Crashed。
    fn reap_exited(&mut self) -> Result<()> {
        let mut records = self.store.load()?;
        let mut changed = false;
        let names: Vec<String> = self.children.keys().cloned().collect();
        for name in names {
            let exited = self
                .children
                .get_mut(&name)
                .and_then(|child| child.try_wait().ok().flatten())
                .is_some();
            if !exited {
                continue;
            }
            self.children.remove(&name);
            if let Some(r) = records.get_mut(&name) {
                if matches!(r.state, State::Running | State::Starting) {
                    r.state = State::Crashed;
                    changed = true;
                }
            }
        }
        if changed {
            self.store.save(&records)?;
        }
        Ok(())
    }

    pub async fn compile(
        &mut self,
        profile: &str,
        kind: CompileKind,
        targets: &[String],
    ) -> Result<BuildResult> {
        self.compile_with_cancel(profile, kind, targets, Arc::new(Notify::new()))
            .await
    }

    pub async fn compile_with_cancel(
        &mut self,
        profile: &str,
        kind: CompileKind,
        targets: &[String],
        cancel: Arc<Notify>,
    ) -> Result<BuildResult> {
        let mut run = self.compile_begin(profile, kind, targets, cancel)?;
        let output = match Self::compile_wait(&mut run).await {
            Ok(o) => o,
            Err(e) => {
                self.compile_abort(run);
                return Err(e);
            }
        };
        self.compile_end(run, output)
    }

    /// 阶段 1（持引擎锁）：校验、跨进程锁、spawn、登记控制块。
    pub fn compile_begin(
        &mut self,
        profile: &str,
        kind: CompileKind,
        targets: &[String],
        cancel: Arc<Notify>,
    ) -> Result<CompileRun> {
        let profile_cfg = self.config.profile(profile)?.clone();
        let cmd_cfg = match kind {
            CompileKind::Quick => profile_cfg.compile.quick.as_ref(),
            CompileKind::Partial => profile_cfg.compile.partial.as_ref(),
            CompileKind::Full => profile_cfg.compile.full.as_ref(),
            CompileKind::Package => profile_cfg.compile.package.as_ref(),
        }
        .ok_or_else(|| {
            Error::NotFound(format!(
                "compile.{} not configured for profile '{profile}'",
                kind.as_str()
            ))
        })?
        .clone();

        let command = if kind == CompileKind::Partial {
            if targets.is_empty() && cmd_cfg.command.contains("{targets}") {
                return Err(Error::Config(
                    "partial compile requires at least one target".into(),
                ));
            }
            cmd_cfg.command.replace("{targets}", &targets.join(","))
        } else {
            cmd_cfg.command.clone()
        };

        if self.compiling.contains_key(profile) {
            return Err(Error::Busy(format!("profile '{profile}' is already compiling")));
        }
        let lock = compile::acquire_lock_with_meta(
            self.paths.lock_dir(),
            profile,
            kind,
            kind.as_str(),
        )?;

        let spawned = compile::spawn_compile(
            &command,
            &self.paths.workdir(&profile_cfg),
            &profile_cfg.env,
            self.config.logs.color,
        );
        let (child, pid) = match spawned {
            Ok(v) => v,
            Err(e) => {
                compile::release_lock(&lock);
                return Err(e);
            }
        };
        compile::set_lock_child_pid(&lock, pid);
        self.compiling.insert(
            profile.into(),
            CompileControl {
                pid,
                kind,
                label: kind.as_str().to_string(),
                started_at_ms: now_ms(),
                cancel: cancel.clone(),
            },
        );

        // 清空上次编译/打包日志并写入起始标记 + 实时 tee（参考 IDEA 控制台体验）
        let build_log = self.paths.log_file(profile, "build");
        if let Ok(mut f) = crate::logs::reset_log_file(&build_log) {
            use std::io::Write;
            let _ = writeln!(f, "[lifecycle] {} {profile}: {command}", kind.as_str());
        }
        Ok(CompileRun {
            profile: profile.into(),
            kind,
            parser: cmd_cfg.parser.clone(),
            timeout_ms: cmd_cfg.timeout_ms,
            child: Some(child),
            pid,
            lock,
            cancel,
            started: Instant::now(),
            build_log,
            stop_timeout_ms: self.config.process.stop_timeout_ms,
        })
    }

    /// 阶段 2（不持引擎锁）： drain 双管道并实时 tee 到编译日志，
    /// 期间状态轮询 / 日志读取 / 其他服务启停不被阻塞。
    pub async fn compile_wait(run: &mut CompileRun) -> Result<compile::CompileOutput> {
        let child = run
            .child
            .take()
            .ok_or_else(|| Error::Busy("compile run already waited".into()))?;
        compile::wait_compile(
            child,
            run.pid,
            run.timeout_ms,
            run.cancel.clone(),
            run.stop_timeout_ms,
            Some(run.build_log.clone()),
        )
        .await
    }

    /// 阶段 3（持引擎锁）：落盘构建摘要、释放锁、超时判定。
    pub fn compile_end(
        &mut self,
        run: CompileRun,
        output: compile::CompileOutput,
    ) -> Result<BuildResult> {
        self.compiling.remove(&run.profile);
        compile::release_lock(&run.lock);
        let duration_ms = run.started.elapsed().as_millis() as u64;
        let result = compile::build_result(&output, run.parser.as_deref(), duration_ms);

        let mut builds = compile::load_builds(&self.builds_path)?;
        builds.insert(run.profile.clone(), compile::summary_of(run.kind, &result));
        compile::save_builds(&self.builds_path, &builds)?;

        if output.timed_out {
            return Err(Error::Timeout(format!(
                "compile {:?} timed out after {}ms",
                run.kind, run.timeout_ms
            )));
        }
        Ok(result)
    }

    pub fn compile_abort(&mut self, run: CompileRun) {
        self.compiling.remove(&run.profile);
        compile::release_lock(&run.lock);
    }

    pub fn cancel_compile(&mut self, profile: &str) -> Result<bool> {
        self.config.profile(profile)?;
        match self.compiling.get(profile) {
            Some(ctrl) => {
                ctrl.cancel.notify_waiters();
                Ok(true)
            }
            None => {
                // Support cancelling a compile started by another process (e.g. stdio MCP).
                if let Some((_, Some(child_pid))) =
                    compile::read_active_lock(self.paths.lock_dir(), profile)
                {
                    process::kill_group(child_pid);
                    return Ok(true);
                }
                Ok(false)
            }
        }
    }

    pub async fn start(&mut self, profile: &str, wait: bool) -> Result<StartOutcome> {
        self.start_with_timeout(profile, wait, None).await
    }

    pub async fn start_with_timeout(
        &mut self,
        profile: &str,
        wait: bool,
        timeout_ms: Option<u64>,
    ) -> Result<StartOutcome> {
        match self.start_begin(profile, wait, timeout_ms)? {
            StartBegin::Done(out) => Ok(out),
            StartBegin::Pending(mut run) => match Self::start_wait(&mut run).await {
                Ok(outcome) => self.start_end(run, outcome),
                Err(e) => {
                    self.start_abort(run);
                    Err(e)
                }
            },
        }
    }

    /// 阶段 1（持引擎锁）：校验状态、spawn 子进程、持久化 Starting，然后释放锁。
    pub fn start_begin(
        &mut self,
        profile: &str,
        wait: bool,
        timeout_ms: Option<u64>,
    ) -> Result<StartBegin> {
        let profile_cfg = self.config.profile(profile)?.clone();
        let mut start_cfg = profile_cfg.start.clone();
        if let Some(t) = timeout_ms {
            start_cfg.ready_timeout_ms = t;
        }
        if self.starting.contains(profile) {
            return Err(Error::Busy(format!(
                "profile '{profile}' is already starting"
            )));
        }
        let mut records = self.store.load()?;
        if let Some(prev) = records.get(profile) {
            if process::is_alive(prev.pid) {
                return Err(Error::Busy(format!(
                    "profile '{profile}' already running (pid {})",
                    prev.pid
                )));
            }
        }

        let mut spawn_cfg = profile_cfg.clone();
        if !wait {
            if let Some(fast_cmd) = &profile_cfg.start.fast_command {
                if !fast_cmd.trim().is_empty() {
                    spawn_cfg.start.command = fast_cmd.clone();
                }
            }
        }

        let (mut record, child) =
            process::spawn(profile, &spawn_cfg, &self.paths, self.config.logs.color)?;
        let pid = record.pid;
        records.insert(profile.into(), record.clone());
        self.store.save(&records)?;

        if !wait {
            record.state = State::Running;
            records.insert(profile.into(), record.clone());
            self.store.save(&records)?;
            self.children.insert(profile.into(), child);
            return Ok(StartBegin::Done(StartOutcome {
                state: State::Running,
                pid,
                ready: false,
                logs_tail: Vec::new(),
            }));
        }

        self.starting.insert(profile.into());
        Ok(StartBegin::Pending(StartRun {
            profile: profile.into(),
            record,
            child,
            start_cfg,
            hub: self.hub.clone(),
            buffer_lines: self.config.logs.buffer_lines,
        }))
    }

    /// 阶段 2（不持引擎锁）：轮询日志与端口就绪，不阻塞同项目其他服务与 SSE。
    pub async fn start_wait(run: &mut StartRun) -> Result<ReadyOutcome> {
        process::wait_ready(
            &mut run.child,
            &run.record,
            &run.start_cfg,
            &run.hub,
            &run.profile,
            run.buffer_lines,
        )
        .await
    }

    /// 阶段 3（持引擎锁）：回写最终 Running/Crashed 状态并托管 child 句柄。
    pub fn start_end(&mut self, mut run: StartRun, outcome: ReadyOutcome) -> Result<StartOutcome> {
        self.starting.remove(&run.profile);
        let pid = run.record.pid;
        let mut records = self.store.load()?;
        // If stop() was invoked while we were waiting for readiness, respect Idle.
        let stopped_midway = records
            .get(&run.profile)
            .map(|r| r.pid != pid)
            .unwrap_or(true);
        if stopped_midway {
            return Err(Error::NotReady(format!(
                "profile '{}' was stopped during startup",
                run.profile
            )));
        }

        match outcome.kind {
            ReadyKind::Ready => {
                run.record.state = State::Running;
                records.insert(run.profile.clone(), run.record);
                self.store.save(&records)?;
                self.children.insert(run.profile, run.child);
                Ok(StartOutcome {
                    state: State::Running,
                    pid,
                    ready: true,
                    logs_tail: outcome.tail,
                })
            }
            ReadyKind::TimedOut => {
                run.record.state = State::Running;
                records.insert(run.profile.clone(), run.record);
                self.store.save(&records)?;
                self.children.insert(run.profile.clone(), run.child);
                Err(Error::Timeout(format!(
                    "profile '{}' not ready within {}ms; last logs:\n{}",
                    run.profile,
                    run.start_cfg.ready_timeout_ms,
                    outcome.tail.join("\n")
                )))
            }
            ReadyKind::Exited => {
                run.record.state = State::Crashed;
                records.insert(run.profile.clone(), run.record);
                self.store.save(&records)?;
                Err(Error::NotReady(format!(
                    "profile '{}' exited during startup (code {:?}); last logs:\n{}",
                    run.profile,
                    outcome.exit_code,
                    outcome.tail.join("\n")
                )))
            }
        }
    }

    pub fn start_abort(&mut self, run: StartRun) {
        self.starting.remove(&run.profile);
        self.children.insert(run.profile, run.child);
    }

    pub async fn stop(&mut self, profile: &str) -> Result<StopOutcome> {
        self.stop_with_timeout(profile, None).await
    }

    pub async fn stop_with_timeout(
        &mut self,
        profile: &str,
        timeout_ms: Option<u64>,
    ) -> Result<StopOutcome> {
        let Some(run) = self.stop_begin(profile, timeout_ms)? else {
            return Ok(StopOutcome {
                state: State::Idle,
                exit_code: None,
            });
        };
        let exit_code = Self::stop_wait(run).await?;
        self.stop_end(profile, exit_code)
    }

    /// 停止阶段 1（持引擎锁）：标记 Stopping、取出 child 句柄与钩子命令。
    pub fn stop_begin(
        &mut self,
        profile: &str,
        timeout_ms: Option<u64>,
    ) -> Result<Option<StopRun>> {
        let profile_cfg = self.config.profile(profile)?.clone();
        let mut records = self.store.load()?;
        let Some(mut record) = records.remove(profile) else {
            return Ok(None);
        };
        record.state = State::Stopping;
        let mut with_stopping = records.clone();
        with_stopping.insert(profile.into(), record.clone());
        self.store.save(&with_stopping)?;

        let stop_command = profile_cfg
            .stop
            .as_ref()
            .and_then(|s| s.command.as_ref())
            .filter(|c| !c.trim().is_empty())
            .cloned();
        let child = self.children.remove(profile);
        Ok(Some(StopRun {
            profile: profile.into(),
            pid: record.pid,
            child,
            timeout_ms: timeout_ms.unwrap_or(self.config.process.stop_timeout_ms),
            stop_command,
            workdir: self.paths.workdir(&profile_cfg),
            env: profile_cfg.env,
        }))
    }

    /// 停止阶段 2（不持引擎锁）：执行自定义 stop 命令（带登录 shell / 工具链 / profile.env）并结束进程组。
    pub async fn stop_wait(mut run: StopRun) -> Result<Option<i32>> {
        if let Some(stop_cmd) = &run.stop_command {
            let mut cmd = process::shell_command(stop_cmd);
            cmd.current_dir(&run.workdir);
            process::apply_command_env(&mut cmd, &run.env, false);
            let _ = cmd.status().await;
        }
        let exit_code = match run.child.as_mut() {
            Some(child) => process::stop_child(child, run.pid, run.timeout_ms).await?,
            None => {
                process::stop_group(run.pid, run.timeout_ms).await?;
                None
            }
        };
        Ok(exit_code)
    }

    /// 停止阶段 3（持引擎锁）：从 state.json 清理记录并返回 Idle。
    pub fn stop_end(&mut self, profile: &str, exit_code: Option<i32>) -> Result<StopOutcome> {
        let mut records = self.store.load()?;
        if records.remove(profile).is_some() {
            self.store.save(&records)?;
        }
        Ok(StopOutcome {
            state: State::Idle,
            exit_code,
        })
    }

    pub fn restart_hook(&self, profile: &str) -> Result<Option<RestartHook>> {
        let profile_cfg = self.config.profile(profile)?;
        let cmd = profile_cfg
            .restart
            .as_ref()
            .and_then(|r| r.command.as_ref())
            .filter(|c| !c.trim().is_empty())
            .cloned();
        Ok(cmd.map(|command| RestartHook {
            command,
            workdir: self.paths.workdir(profile_cfg),
            env: profile_cfg.env.clone(),
        }))
    }

    pub async fn run_restart_hook(hook: RestartHook) {
        let mut cmd = process::shell_command(&hook.command);
        cmd.current_dir(&hook.workdir);
        process::apply_command_env(&mut cmd, &hook.env, false);
        let _ = cmd.status().await;
    }

    pub async fn restart(&mut self, profile: &str, wait: bool) -> Result<StartOutcome> {
        let hook = self.restart_hook(profile)?;
        self.stop(profile).await?;
        if let Some(hook) = hook {
            Self::run_restart_hook(hook).await;
        }
        self.start(profile, wait).await
    }

    /// 推荐给并发调用方（HTTP / MCP / 托盘）：仅在短临界区持锁，等待期间释放引擎锁。
    pub async fn start_unlocked(
        engine: &Mutex<Self>,
        profile: &str,
        wait: bool,
        timeout_ms: Option<u64>,
    ) -> Result<StartOutcome> {
        let begin = engine.lock().await.start_begin(profile, wait, timeout_ms)?;
        match begin {
            StartBegin::Done(out) => Ok(out),
            StartBegin::Pending(mut run) => match Self::start_wait(&mut run).await {
                Ok(outcome) => engine.lock().await.start_end(run, outcome),
                Err(e) => {
                    engine.lock().await.start_abort(run);
                    Err(e)
                }
            },
        }
    }

    pub async fn stop_unlocked(
        engine: &Mutex<Self>,
        profile: &str,
        timeout_ms: Option<u64>,
    ) -> Result<StopOutcome> {
        let Some(run) = engine.lock().await.stop_begin(profile, timeout_ms)? else {
            return Ok(StopOutcome {
                state: State::Idle,
                exit_code: None,
            });
        };
        let exit_code = Self::stop_wait(run).await?;
        engine.lock().await.stop_end(profile, exit_code)
    }

    pub async fn restart_unlocked(
        engine: &Mutex<Self>,
        profile: &str,
        wait: bool,
    ) -> Result<StartOutcome> {
        let hook = engine.lock().await.restart_hook(profile)?;
        Self::stop_unlocked(engine, profile, None).await?;
        if let Some(hook) = hook {
            Self::run_restart_hook(hook).await;
        }
        Self::start_unlocked(engine, profile, wait, None).await
    }

    pub async fn compile_unlocked(
        engine: &Mutex<Self>,
        profile: &str,
        kind: CompileKind,
        targets: &[String],
    ) -> Result<BuildResult> {
        let mut run = {
            engine
                .lock()
                .await
                .compile_begin(profile, kind, targets, Arc::new(Notify::new()))?
        };
        let output = match Self::compile_wait(&mut run).await {
            Ok(o) => o,
            Err(e) => {
                engine.lock().await.compile_abort(run);
                return Err(e);
            }
        };
        engine.lock().await.compile_end(run, output)
    }

    pub fn clear_logs(&self, profile: &str, source: &str) -> Result<Vec<(String, u64)>> {
        self.config.profile(profile)?;
        let sources: &[&str] = match source {
            "run" => &["run"],
            "build" => &["build"],
            "all" => &["run", "build"],
            _ => return Err(Error::Config(format!("unknown log source '{source}'"))),
        };
        let mut out = Vec::new();
        for s in sources {
            out.push(((*s).to_string(), self.hub.clear(profile, s)?));
        }
        Ok(out)
    }

    pub fn logs(
        &self,
        profile: &str,
        source: &str,
        lines: usize,
        filter: Option<&str>,
        since: Option<u64>,
    ) -> Result<LogPage> {
        self.config.profile(profile)?;
        if source != "run" && source != "build" {
            return Err(Error::NotFound(format!("log source '{source}'")));
        }
        let re = filter.map(Regex::new).transpose()?;
        match since {
            Some(cursor) => self.hub.read_since(profile, source, cursor, re.as_ref()),
            None => self.hub.tail(profile, source, lines, re.as_ref()),
        }
    }

    pub fn log_file(&self, profile: &str, source: &str) -> PathBuf {
        self.hub.path(profile, source)
    }

    /// Candidate targets for partial compile: top-level dirs + Maven <module> entries.
    pub fn modules(&self, profile: &str) -> Result<Vec<String>> {
        let profile_cfg = self.config.profile(profile)?;
        let workdir = self.paths.workdir(profile_cfg);
        let mut modules = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&workdir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || name == "target" || name == "node_modules" {
                    continue;
                }
                modules.push(name);
            }
        }
        if let Ok(pom) = std::fs::read_to_string(workdir.join("pom.xml")) {
            let re = Regex::new(r"<module>([^<]+)</module>").unwrap();
            for cap in re.captures_iter(&pom) {
                let m = cap[1].trim().to_string();
                if !modules.contains(&m) {
                    modules.push(m);
                }
            }
        }
        modules.sort();
        Ok(modules)
    }
}

pub fn parse_service_and_env(
    key: &str,
    cfg_service: Option<&str>,
    cfg_env: Option<&str>,
) -> (String, String) {
    if let (Some(s), Some(e)) = (cfg_service, cfg_env) {
        return (s.to_string(), e.to_string());
    }
    if let Some(s) = cfg_service {
        return (s.to_string(), cfg_env.unwrap_or("dev").to_string());
    }
    if let Some((s, e)) = key.split_once(':').or_else(|| key.split_once('/')) {
        return (s.to_string(), e.to_string());
    }
    if matches!(key, "dev" | "test" | "prod" | "staging" | "default") {
        let env = cfg_env
            .map(|s| s.to_string())
            .unwrap_or_else(|| if key == "default" { "dev".to_string() } else { key.to_string() });
        return ("main".to_string(), env);
    }
    (key.to_string(), cfg_env.unwrap_or("dev").to_string())
}

fn status_from(
    name: &str,
    cfg: &crate::config::Profile,
    record: Option<&RunRecord>,
    build: Option<&BuildSummary>,
    compiling: Option<ActiveCompile>,
) -> ProfileStatus {
    let (service, env_name) =
        parse_service_and_env(name, cfg.service.as_deref(), cfg.env_name.as_deref());
    let last_build = build.cloned();
    let compile_quick = cfg.compile.quick.as_ref().map(|c| c.command.clone());
    let compile_partial = cfg.compile.partial.as_ref().map(|c| c.command.clone());
    let compile_full = cfg.compile.full.as_ref().map(|c| c.command.clone());
    let compile_package = cfg.compile.package.as_ref().map(|c| c.command.clone());
    let fast_start_command = cfg.start.fast_command.clone();
    let stop_command = cfg.stop.as_ref().and_then(|s| s.command.clone());
    let restart_command = cfg.restart.as_ref().and_then(|r| r.command.clone());
    let workdir = Some(cfg.workdir.clone());
    let output_dir = cfg.output_dir.clone();
    let actions = cfg.actions.clone();
    let port = cfg.start.ready_port;
    let base_command = Some(cfg.start.command.clone());

    match record {
        None => ProfileStatus {
            profile: name.into(),
            service,
            env_name,
            state: State::Idle,
            pid: None,
            started_at_ms: None,
            uptime_ms: None,
            command: base_command,
            fast_start_command,
            stop_command,
            restart_command,
            workdir,
            output_dir,
            port,
            compile_quick,
            compile_partial,
            compile_full,
            compile_package,
            actions,
            last_build,
            compiling,
        },
        Some(r) => {
            let alive = process::is_alive(r.pid);
            let state = if alive { r.state } else { State::Crashed };
            ProfileStatus {
                profile: name.into(),
                service,
                env_name,
                state,
                pid: Some(r.pid),
                started_at_ms: alive.then_some(r.started_at_ms),
                uptime_ms: alive.then(|| now_ms().saturating_sub(r.started_at_ms)),
                command: Some(r.command.clone()),
                fast_start_command,
                stop_command,
                restart_command,
                workdir,
                output_dir,
                port,
                compile_quick,
                compile_partial,
                compile_full,
                compile_package,
                actions,
                last_build,
                compiling,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exited_after_ready_is_reaped_as_crashed() {
        let dir = std::env::temp_dir().join(format!("lc-reap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("lifecycle.toml");
        std::fs::write(
            &cfg_path,
            "[project]\nname = \"reap\"\n[profiles.default]\n[profiles.default.start]\ncommand = \"sleep 30\"\n",
        )
        .unwrap();
        let mut engine = Engine::new(&cfg_path).unwrap();
        let out = engine.start("default", true).await.unwrap();
        assert!(out.ready);
        std::process::Command::new("kill")
            .arg("-9")
            .arg(out.pid.to_string())
            .status()
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let statuses = engine.list().unwrap();
        assert_eq!(statuses[0].state, State::Crashed);
        assert!(!engine.children.contains_key("default"));
        let _ = engine.stop("default").await;
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn fresh_start_and_compile_clear_previous_logs() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("lifecycle.toml");
        std::fs::write(
            &cfg_path,
            r#"
[project]
name = "freshlog"
[profiles.default.start]
command = "printf 'run-line-%s\n' \"$RUN_TAG\"; sleep 30"
ready_pattern = "run-line-"
ready_timeout_ms = 5000
[profiles.default.compile.quick]
command = "echo build-one"
[profiles.default.compile.package]
command = "echo package-two"
"#,
        )
        .unwrap();

        let mut engine = Engine::new(&cfg_path).unwrap();

        // First compile writes build-one; second compile/package clears it and writes package-two
        let r1 = engine.compile("default", CompileKind::Quick, &[]).await.unwrap();
        assert!(r1.success);
        let p1 = engine.logs("default", "build", 50, None, None).unwrap();
        assert!(p1.lines.iter().any(|l| l.text.contains("build-one")));

        let r2 = engine.compile("default", CompileKind::Package, &[]).await.unwrap();
        assert!(r2.success);
        let p2 = engine.logs("default", "build", 50, None, None).unwrap();
        assert!(
            !p2.lines.iter().any(|l| l.text.contains("build-one")),
            "previous build log should be cleared: {:?}",
            p2.lines
        );
        assert!(p2.lines.iter().any(|l| l.text.contains("package-two")));

        // First start writes old run output; restart clears previous run output
        let cfg_v2 = r#"
[project]
name = "freshlog"
[profiles.default.start]
command = "printf 'second-run\n'; sleep 30"
ready_pattern = "second-run"
ready_timeout_ms = 5000
"#;
        let _ = engine.start("default", true).await.unwrap();
        let run1 = engine.logs("default", "run", 50, None, None).unwrap();
        assert!(run1.lines.iter().any(|l| l.text.contains("run-line-")));
        engine.stop("default").await.unwrap();

        std::fs::write(&cfg_path, cfg_v2).unwrap();
        engine.reload_config().unwrap();
        let _ = engine.start("default", true).await.unwrap();
        let run2 = engine.logs("default", "run", 50, None, None).unwrap();
        assert!(
            !run2.lines.iter().any(|l| l.text.contains("run-line-")),
            "previous run log should be cleared: {:?}",
            run2.lines
        );
        assert!(run2.lines.iter().any(|l| l.text.contains("second-run")));
        engine.stop("default").await.unwrap();
    }

    #[tokio::test]
    async fn start_unlocked_does_not_block_sibling_status_reads() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("lifecycle.toml");
        std::fs::write(
            &cfg_path,
            r#"
[project]
name = "concurrent"
[profiles.slow.start]
command = "sleep 0.6; echo READY; sleep 30"
ready_pattern = "READY"
ready_timeout_ms = 5000
[profiles.fast.start]
command = "sleep 30"
"#,
        )
        .unwrap();

        let engine = Arc::new(Mutex::new(Engine::new(&cfg_path).unwrap()));
        let eng_bg = engine.clone();
        let starter = tokio::spawn(async move {
            Engine::start_unlocked(&eng_bg, "slow", true, None).await
        });

        // Give start_begin a moment to spawn and release the engine lock.
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        // Must acquire the engine lock immediately while `slow` is still waiting for READY.
        let t0 = Instant::now();
        let st = engine.lock().await.status("slow").unwrap();
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(250),
            "engine lock was blocked during start_wait: {:?}",
            t0.elapsed()
        );
        assert_eq!(st.state, State::Starting);

        let out = starter.await.unwrap().unwrap();
        assert!(out.ready);
        assert_eq!(out.state, State::Running);
        Engine::stop_unlocked(&engine, "slow", None).await.unwrap();
    }
}