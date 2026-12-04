use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub project: Project,
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub logs: LogsConfig,
    #[serde(default)]
    pub process: ProcessConfig,
    // 遗留段：白名单已全局化（~/.lifecycle/mcp.json），这里仅容忍旧配置不再生效。
    #[serde(default)]
    pub mcp: McpConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub name: String,
    /// Actual project root directory when config lives centrally in `~/.lifecycle/projects/<slug>/`.
    #[serde(default)]
    pub root: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub env_name: Option<String>,
    #[serde(default = "default_workdir")]
    pub workdir: String,
    #[serde(default)]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub start: StartConfig,
    #[serde(default)]
    pub stop: Option<StopConfig>,
    #[serde(default)]
    pub restart: Option<RestartConfig>,
    #[serde(default)]
    pub compile: CompileConfig,
    /// Unlimited extensible build/lifecycle/plugin actions (e.g., Maven clean/test/verify/install/deploy).
    #[serde(default)]
    pub actions: BTreeMap<String, ActionConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ActionConfig {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parser: Option<String>,
    #[serde(default = "default_compile_timeout")]
    pub timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_workdir() -> String {
    ".".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartConfig {
    pub command: String,
    #[serde(default)]
    pub fast_command: Option<String>,
    pub ready_pattern: Option<String>,
    pub ready_port: Option<u16>,
    #[serde(default = "default_ready_timeout")]
    pub ready_timeout_ms: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopConfig {
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartConfig {
    #[serde(default)]
    pub command: Option<String>,
}

fn default_ready_timeout() -> u64 {
    120_000
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompileConfig {
    pub quick: Option<CompileCommand>,
    pub partial: Option<CompileCommand>,
    pub full: Option<CompileCommand>,
    pub package: Option<CompileCommand>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompileCommand {
    pub command: String,
    pub parser: Option<String>,
    #[serde(default = "default_compile_timeout")]
    pub timeout_ms: u64,
}

fn default_compile_timeout() -> u64 {
    300_000
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogsConfig {
    #[serde(default = "default_buffer_lines")]
    pub buffer_lines: usize,
    #[serde(default = "default_log_dir")]
    pub dir: String,
    /// Force ANSI color in child output (FORCE_COLOR / CARGO_TERM_COLOR /
    /// SPRING_OUTPUT_ANSI_ENABLED …) so piped logs keep terminal colors.
    #[serde(default = "default_color")]
    pub color: bool,
}

fn default_color() -> bool {
    true
}

impl Default for LogsConfig {
    fn default() -> Self {
        Self {
            buffer_lines: default_buffer_lines(),
            dir: default_log_dir(),
            color: default_color(),
        }
    }
}

fn default_buffer_lines() -> usize {
    5000
}

fn default_log_dir() -> String {
    ".lifecycle/logs".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessConfig {
    #[serde(default = "default_stop_timeout")]
    pub stop_timeout_ms: u64,
}

impl Default for ProcessConfig {
    fn default() -> Self {
        Self {
            stop_timeout_ms: default_stop_timeout(),
        }
    }
}

fn default_stop_timeout() -> u64 {
    5000
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConfig {
    #[serde(default = "default_transport")]
    pub transport: String,
    #[serde(default)]
    pub expose: Vec<String>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            transport: default_transport(),
            expose: Vec::new(),
        }
    }
}

fn default_transport() -> String {
    "stdio".into()
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        if crate::yaml_config::is_yaml_project(path) {
            return crate::yaml_config::load_yaml_project(path);
        }
        let text = std::fs::read_to_string(path).map_err(|e| {
            Error::Config(format!("cannot read {}: {e}", path.display()))
        })?;
        parse_config(&text)
    }

    pub fn validate(&self) -> Result<()> {
        if self.project.name.trim().is_empty() {
            return Err(Error::Config("project.name must not be empty".into()));
        }
        if self.profiles.is_empty() {
            return Err(Error::Config("at least one profile is required".into()));
        }
        for (name, profile) in &self.profiles {
            if profile.start.command.trim().is_empty() {
                return Err(Error::Config(format!(
                    "profiles.{name}.start.command must not be empty"
                )));
            }
            let w = std::path::Path::new(&profile.workdir);
            if w.is_absolute()
                || w.components().any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(Error::Config(format!(
                    "profiles.{name}.workdir must be a relative path inside the project root"
                )));
            }
            if let Some(p) = &profile.start.ready_pattern {
                regex::Regex::new(p)?;
            }
        }
        if self.logs.buffer_lines == 0 {
            return Err(Error::Config("logs.buffer_lines must be > 0".into()));
        }
        Ok(())
    }

    pub fn profile(&self, name: &str) -> Result<&Profile> {
        self.profiles
            .get(name)
            .ok_or_else(|| Error::NotFound(format!("profile '{name}'")))
    }
}

/// Parse and validate raw lifecycle.toml text (raw-editor save path).
pub fn parse_config(text: &str) -> Result<Config> {
    let config: Config = toml::from_str(text)?;
    config.validate()?;
    Ok(config)
}

/// Partial update of one profile inside lifecycle.toml, preserving everything
/// else (other profiles, comments, formatting). Creates the profile if absent.
#[derive(Debug, Default, Clone)]
pub struct ProfilePatch {
    pub service: Option<String>,
    pub env_name: Option<String>,
    pub workdir: Option<String>,
    pub output_dir: Option<String>,
    pub env: Option<BTreeMap<String, String>>,
    pub start_command: Option<String>,
    pub fast_start_command: Option<String>,
    pub stop_command: Option<String>,
    pub restart_command: Option<String>,
    pub ready_pattern: Option<String>,
    pub ready_port: Option<u16>,
    /// Some(0) restores the default timeout by removing the configured value.
    pub ready_timeout_ms: Option<u64>,
    pub compile_quick: Option<CompilePatch>,
    pub compile_partial: Option<CompilePatch>,
    pub compile_full: Option<CompilePatch>,
    pub compile_package: Option<CompilePatch>,
    /// Optional custom actions map (replaces actions if Some; empty command deletes an action).
    pub actions: Option<BTreeMap<String, ActionConfig>>,
}

/// One compile-slot patch: command + optional parser + optional timeout override.
#[derive(Debug, Clone)]
pub struct CompilePatch {
    pub command: String,
    pub parser: Option<String>,
    /// None keeps the current value; Some(0) removes it (falls back to 300000).
    pub timeout_ms: Option<u64>,
}

fn ensure_table<'a>(doc: &'a mut toml_edit::DocumentMut, keys: &[&str]) -> &'a mut toml_edit::Table {
    let mut item = doc.as_item_mut();
    for key in keys {
        let table = item
            .as_table_mut()
            .expect("parent must be a table");
        table.set_implicit(true);
        item = table
            .entry(key)
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
    }
    item.as_table_mut().expect("leaf must be a table")
}

fn remove_key(doc: &mut toml_edit::DocumentMut, keys: &[&str]) {
    let (last, parents) = keys.split_last().expect("non-empty keys");
    let mut item = doc.as_item_mut();
    for k in parents {
        match item.as_table_mut().and_then(|t| t.get_mut(k)) {
            Some(next) => item = next,
            None => return,
        }
    }
    if let Some(t) = item.as_table_mut() {
        t.remove(last);
    }
}

fn remove_table_if_empty(doc: &mut toml_edit::DocumentMut, keys: &[&str]) {
    let (last, parents) = keys.split_last().expect("non-empty keys");
    let mut item = doc.as_item_mut();
    for k in keys {
        match item.as_table_mut().and_then(|t| t.get_mut(k)) {
            Some(next) => item = next,
            None => return,
        }
    }
    if !item.as_table_mut().is_some_and(|t| t.is_empty()) {
        return;
    }
    let mut parent = doc.as_item_mut();
    for k in parents {
        parent = parent
            .as_table_mut()
            .and_then(|t| t.get_mut(k))
            .expect("path existed above");
    }
    if let Some(t) = parent.as_table_mut() {
        t.remove(last);
    }
}

pub fn update_profile(path: &Path, profile: &str, patch: &ProfilePatch) -> Result<()> {
    if crate::yaml_config::is_yaml_project(path) {
        return crate::yaml_config::yaml_update_profile(path, profile, patch);
    }
    if profile.trim().is_empty() {
        return Err(Error::Config("profile name must not be empty".into()));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Config(format!("cannot read {}: {e}", path.display())))?;
    let mut doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| Error::Config(format!("cannot parse {}: {e}", path.display())))?;
    let existed = doc.get("profiles").and_then(|p| p.get(profile)).is_some();
    // start 是必填段：否则报难懂的 TOML missing field。
    if !existed
        && patch
            .start_command
            .as_deref()
            .map_or(true, |c| c.trim().is_empty())
    {
        return Err(Error::Config(format!(
            "profile '{profile}' does not exist; provide start_command to create it"
        )));
    }

    // 可选字段传空串/0 表示「清空」（删除键），None 表示「保持不变」
    let base = ["profiles", profile];
    if let Some(s) = &patch.service {
        if s.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "service"]);
        } else {
            ensure_table(&mut doc, &base)["service"] = toml_edit::value(s.as_str());
        }
    }
    if let Some(e) = &patch.env_name {
        if e.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "env_name"]);
        } else {
            ensure_table(&mut doc, &base)["env_name"] = toml_edit::value(e.as_str());
        }
    }
    if let Some(w) = &patch.workdir {
        if w.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "workdir"]);
        } else {
            ensure_table(&mut doc, &base)["workdir"] = toml_edit::value(w.as_str());
        }
    }
    if let Some(out_dir) = &patch.output_dir {
        if out_dir.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "output_dir"]);
        } else {
            ensure_table(&mut doc, &base)["output_dir"] = toml_edit::value(out_dir.as_str());
        }
    }
    if let Some(env) = &patch.env {
        let mut t = toml_edit::Table::new();
        for (k, v) in env {
            t[k] = toml_edit::value(v.as_str());
        }
        ensure_table(&mut doc, &base)["env"] = toml_edit::Item::Table(t);
    }
    if let Some(cmd) = &patch.start_command {
        ensure_table(&mut doc, &["profiles", profile, "start"])["command"] =
            toml_edit::value(cmd.as_str());
    }
    if let Some(cmd) = &patch.fast_start_command {
        if cmd.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "start", "fast_command"]);
        } else {
            ensure_table(&mut doc, &["profiles", profile, "start"])["fast_command"] =
                toml_edit::value(cmd.as_str());
        }
    }
    if let Some(cmd) = &patch.stop_command {
        if cmd.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "stop", "command"]);
            remove_table_if_empty(&mut doc, &["profiles", profile, "stop"]);
        } else {
            ensure_table(&mut doc, &["profiles", profile, "stop"])["command"] =
                toml_edit::value(cmd.as_str());
        }
    }
    if let Some(cmd) = &patch.restart_command {
        if cmd.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "restart", "command"]);
            remove_table_if_empty(&mut doc, &["profiles", profile, "restart"]);
        } else {
            ensure_table(&mut doc, &["profiles", profile, "restart"])["command"] =
                toml_edit::value(cmd.as_str());
        }
    }
    if let Some(p) = &patch.ready_pattern {
        if p.trim().is_empty() {
            remove_key(&mut doc, &["profiles", profile, "start", "ready_pattern"]);
        } else {
            ensure_table(&mut doc, &["profiles", profile, "start"])["ready_pattern"] =
                toml_edit::value(p.as_str());
        }
    }
    if let Some(p) = patch.ready_port {
        if p == 0 {
            remove_key(&mut doc, &["profiles", profile, "start", "ready_port"]);
        } else {
            ensure_table(&mut doc, &["profiles", profile, "start"])["ready_port"] =
                toml_edit::value(p as i64);
        }
    }
    if let Some(ms) = patch.ready_timeout_ms {
        if ms == 0 {
            remove_key(&mut doc, &["profiles", profile, "start", "ready_timeout_ms"]);
        } else {
            ensure_table(&mut doc, &["profiles", profile, "start"])["ready_timeout_ms"] =
                toml_edit::value(ms as i64);
        }
    }
    for (kind, spec) in [
        ("quick", &patch.compile_quick),
        ("partial", &patch.compile_partial),
        ("full", &patch.compile_full),
        ("package", &patch.compile_package),
    ] {
        if let Some(cp) = spec {
            if cp.command.trim().is_empty() {
                remove_key(&mut doc, &["profiles", profile, "compile", kind]);
                remove_table_if_empty(&mut doc, &["profiles", profile, "compile"]);
            } else {
                let t = ensure_table(&mut doc, &["profiles", profile, "compile", kind]);
                t["command"] = toml_edit::value(cp.command.as_str());
                if let Some(p) = &cp.parser {
                    t["parser"] = toml_edit::value(p.as_str());
                }
                match cp.timeout_ms {
                    Some(0) => {
                        t.remove("timeout_ms");
                    }
                    Some(ms) => {
                        t["timeout_ms"] = toml_edit::value(ms as i64);
                    }
                    None => {}
                }
            }
        }
    }

    if let Some(actions) = &patch.actions {
        for (act_name, act) in actions {
            if act.command.trim().is_empty() {
                remove_key(&mut doc, &["profiles", profile, "actions", act_name]);
                remove_table_if_empty(&mut doc, &["profiles", profile, "actions"]);
            } else {
                let t = ensure_table(&mut doc, &["profiles", profile, "actions", act_name]);
                t["command"] = toml_edit::value(act.command.as_str());
                if let Some(l) = &act.label {
                    t["label"] = toml_edit::value(l.as_str());
                }
                if let Some(g) = &act.group {
                    t["group"] = toml_edit::value(g.as_str());
                }
                if let Some(p) = &act.parser {
                    t["parser"] = toml_edit::value(p.as_str());
                }
                if let Some(d) = &act.description {
                    t["description"] = toml_edit::value(d.as_str());
                }
                if act.timeout_ms != 300_000 {
                    t["timeout_ms"] = toml_edit::value(act.timeout_ms as i64);
                }
            }
        }
    }

    // 新建的 profile 保留显式表头，避免只渲染出 [profiles.x.start]
    if !existed {
        if let Some(t) = doc
            .get_mut("profiles")
            .and_then(|p| p.get_mut(profile))
            .and_then(|i| i.as_table_mut())
        {
            t.set_implicit(false);
        }
    }

    let updated: Config = toml::from_str(&doc.to_string())?;
    updated.validate()?;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Remove a profile from lifecycle config.
pub fn delete_profile(path: &Path, profile: &str) -> Result<()> {
    if crate::yaml_config::is_yaml_project(path) {
        return crate::yaml_config::yaml_delete_profile(path, profile);
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Config(format!("cannot read {}: {e}", path.display())))?;
    let mut doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| Error::Config(format!("cannot parse {}: {e}", path.display())))?;
    if let Some(profiles) = doc.get_mut("profiles").and_then(|p| p.as_table_mut()) {
        profiles.remove(profile);
    }
    let updated: Config = toml::from_str(&doc.to_string())?;
    updated.validate()?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Rename the project in lifecycle config.
pub fn rename_project(path: &Path, new_name: &str) -> Result<()> {
    if crate::yaml_config::is_yaml_project(path) {
        return crate::yaml_config::yaml_rename_project(path, new_name);
    }
    if new_name.trim().is_empty() {
        return Err(Error::Config("project name must not be empty".into()));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Config(format!("cannot read {}: {e}", path.display())))?;
    let mut doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| Error::Config(format!("cannot parse {}: {e}", path.display())))?;
    ensure_table(&mut doc, &["project"])["name"] = toml_edit::value(new_name);
    let updated: Config = toml::from_str(&doc.to_string())?;
    updated.validate()?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Rename a profile key in lifecycle config.
pub fn rename_profile(path: &Path, old_key: &str, new_key: &str) -> Result<()> {
    if crate::yaml_config::is_yaml_project(path) {
        return crate::yaml_config::yaml_rename_profile(path, old_key, new_key);
    }
    if new_key.trim().is_empty() {
        return Err(Error::Config("profile name must not be empty".into()));
    }
    if old_key == new_key {
        return Ok(());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Config(format!("cannot read {}: {e}", path.display())))?;
    let mut doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| Error::Config(format!("cannot parse {}: {e}", path.display())))?;
    let profiles = doc
        .get_mut("profiles")
        .and_then(|p| p.as_table_mut())
        .ok_or_else(|| Error::NotFound(format!("no profiles table in {}", path.display())))?;
    if profiles.contains_key(new_key) {
        return Err(Error::Config(format!("profile '{new_key}' already exists")));
    }
    if let Some(item) = profiles.remove(old_key) {
        profiles.insert(new_key, item);
    } else {
        return Err(Error::NotFound(format!("profile '{old_key}' not found")));
    }
    let updated: Config = toml::from_str(&doc.to_string())?;
    updated.validate()?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Rename a service across all profiles of that service.
pub fn rename_service(path: &Path, old_service: &str, new_service: &str) -> Result<()> {
    if crate::yaml_config::is_yaml_project(path) {
        return crate::yaml_config::yaml_rename_service(path, old_service, new_service);
    }
    if new_service.trim().is_empty() {
        return Err(Error::Config("service name must not be empty".into()));
    }
    if old_service == new_service {
        return Ok(());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Config(format!("cannot read {}: {e}", path.display())))?;
    let mut doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| Error::Config(format!("cannot parse {}: {e}", path.display())))?;
    let profiles = doc
        .get_mut("profiles")
        .and_then(|p| p.as_table_mut())
        .ok_or_else(|| Error::NotFound(format!("no profiles table in {}", path.display())))?;

    let keys: Vec<String> = profiles.iter().map(|(k, _)| k.to_string()).collect();
    let mut renames = Vec::new();

    for key in keys {
        let is_service_match = if let Some(table) = profiles.get(&key).and_then(|i| i.as_table()) {
            if let Some(svc) = table.get("service").and_then(|v| v.as_str()) {
                svc == old_service
            } else {
                key == old_service || key.starts_with(&format!("{old_service}:")) || key.starts_with(&format!("{old_service}/"))
            }
        } else {
            key == old_service || key.starts_with(&format!("{old_service}:")) || key.starts_with(&format!("{old_service}/"))
        };

        if is_service_match {
            let new_key = if key == old_service {
                new_service.to_string()
            } else if let Some(rest) = key.strip_prefix(&format!("{old_service}:")) {
                format!("{new_service}:{rest}")
            } else if let Some(rest) = key.strip_prefix(&format!("{old_service}/")) {
                format!("{new_service}/{rest}")
            } else {
                key.clone()
            };
            renames.push((key, new_key));
        }
    }

    if renames.is_empty() {
        return Err(Error::NotFound(format!("service '{old_service}' not found")));
    }

    for (old_k, new_k) in renames {
        if let Some(mut item) = profiles.remove(&old_k) {
            if let Some(tbl) = item.as_table_mut() {
                if tbl.contains_key("service") {
                    tbl["service"] = toml_edit::value(new_service);
                }
            }
            profiles.insert(&new_k, item);
        }
    }

    let updated: Config = toml::from_str(&doc.to_string())?;
    updated.validate()?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Paths derived from a config file location; project commands run under `root`,
/// while LifeCycle runtime state/logs/locks live under `data_dir` (`~/.lifecycle/projects/<slug>`
/// for central configs, or `<root>/.lifecycle` for legacy in-repo configs).
#[derive(Debug, Clone)]
pub struct ProjectPaths {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub state_file: PathBuf,
}

/// Sanitize a profile key (e.g. `app:dev`, `svc/prod`) for cross-platform safe filenames.
pub fn sanitize_profile_filename(profile: &str) -> String {
    profile.replace([':', '/', '\\'], "-")
}

impl ProjectPaths {
    pub fn new(config_path: &Path, config: &Config) -> Self {
        let central_root = config
            .project
            .root
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let (root, data_dir) = if let Some(explicit_root) = central_root {
            let cfg_dir = crate::yaml_config::lifecycle_dir(config_path);
            (explicit_root, cfg_dir)
        } else {
            let r = crate::yaml_config::project_root(config_path);
            let d = r.join(".lifecycle");
            (r, d)
        };

        let log_dir = if config.project.root.is_some() && config.logs.dir == ".lifecycle/logs" {
            data_dir.join("logs")
        } else {
            let p = Path::new(&config.logs.dir);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                root.join(p)
            }
        };
        let state_file = data_dir.join("state.json");
        Self {
            root,
            data_dir,
            log_dir,
            state_file,
        }
    }

    pub fn builds_file(&self) -> PathBuf {
        self.data_dir.join("builds.json")
    }

    pub fn lock_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn workdir(&self, profile: &Profile) -> PathBuf {
        self.root.join(&profile.workdir)
    }

    pub fn log_file(&self, profile: &str, source: &str) -> PathBuf {
        let safe = sanitize_profile_filename(profile);
        self.log_dir.join(format!("{safe}-{source}.log"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
[project]
name = "my-service"

[profiles.default]
workdir = "."
env = { SPRING_PROFILES_ACTIVE = "dev" }

[profiles.default.start]
command = "mvn spring-boot:run"
ready_pattern = "Started .* in .* seconds"
ready_port = 8080
ready_timeout_ms = 120000

[profiles.default.compile.quick]
command = "mvn compile -o -q"
parser = "maven"

[profiles.default.compile.partial]
command = "mvn compile -pl {targets} -am -o -q"
parser = "maven"

[profiles.default.compile.full]
command = "mvn clean package -DskipTests"
parser = "maven"
timeout_ms = 600000

[logs]
buffer_lines = 5000
dir = ".lifecycle/logs"

[process]
stop_timeout_ms = 5000

[mcp]
transport = "stdio"
expose = ["start_project", "stop_project", "compile_*"]
"#;

    #[test]
    fn parses_full_example() {
        let config: Config = toml::from_str(FULL).unwrap();
        config.validate().unwrap();
        assert_eq!(config.project.name, "my-service");
        let p = config.profile("default").unwrap();
        assert_eq!(p.start.ready_port, Some(8080));
        assert_eq!(p.env["SPRING_PROFILES_ACTIVE"], "dev");
        assert_eq!(p.compile.full.as_ref().unwrap().timeout_ms, 600_000);
        assert_eq!(config.mcp.expose.len(), 3);
    }

    #[test]
    fn minimal_config_gets_defaults() {
        let config: Config = toml::from_str(
            r#"
[project]
name = "mini"
[profiles.default.start]
command = "echo hi"
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let p = config.profile("default").unwrap();
        assert_eq!(p.workdir, ".");
        assert_eq!(p.start.ready_timeout_ms, 120_000);
        assert_eq!(config.logs.buffer_lines, 5000);
        assert_eq!(config.process.stop_timeout_ms, 5000);
        assert_eq!(config.mcp.transport, "stdio");
    }

    #[test]
    fn rejects_empty_command() {
        let config: Config = toml::from_str(
            r#"
[project]
name = "x"
[profiles.default.start]
command = "  "
"#,
        )
        .unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn rejects_bad_regex() {
        let config: Config = toml::from_str(
            r#"
[project]
name = "x"
[profiles.default.start]
command = "echo hi"
ready_pattern = "("
"#,
        )
        .unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn rejects_unknown_profile() {
        let config: Config = toml::from_str(FULL).unwrap();
        let err = config.profile("nope").unwrap_err();
        assert_eq!(err.code(), "NOT_FOUND");
    }
}