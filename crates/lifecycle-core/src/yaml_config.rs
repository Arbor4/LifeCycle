use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{
    ActionConfig, CompileCommand, CompileConfig, Config, LogsConfig, McpConfig, ProcessConfig,
    Profile, ProfilePatch, Project, RestartConfig, StartConfig, StopConfig,
};
use crate::detect::Detected;
use crate::engine::parse_service_and_env;
use crate::error::{Error, Result};

/// Project-level YAML file: `~/.lifecycle/projects/<slug>/project.yaml`
/// (also supports legacy `<root>/.lifecycle/project.yaml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YamlProjectFile {
    pub name: String,
    /// Actual project root directory when stored centrally inside `~/.lifecycle/projects/<slug>/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logs: Option<YamlLogsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<YamlProcessConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<YamlDefaults>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YamlLogsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffer_lines: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YamlProcessConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct YamlDefaults {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// Service layer YAML: used for both `service.yaml` (base) and `service-<env>.yaml` (override).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct YamlServiceLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<YamlStartLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<YamlStopLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<YamlRestartLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compile: Option<YamlCompileLayer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub actions: BTreeMap<String, ActionConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct YamlStartLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct YamlStopLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct YamlRestartLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct YamlCompileLayer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<YamlCompileCmd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<YamlCompileCmd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<YamlCompileCmd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<YamlCompileCmd>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct YamlCompileCmd {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parser: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigFileEntry {
    pub rel: String,
    pub path: PathBuf,
    /// "project" | "base" | "env" | "toml"
    pub kind: String,
    pub service: Option<String>,
    pub env: Option<String>,
}

impl YamlStartLayer {
    fn is_empty(&self) -> bool {
        self.command.is_none()
            && self.fast_command.is_none()
            && self.ready_pattern.is_none()
            && self.ready_port.is_none()
            && self.ready_timeout_ms.is_none()
    }
}

impl YamlStopLayer {
    fn is_empty(&self) -> bool {
        self.command.is_none() && self.timeout_ms.is_none()
    }
}

impl YamlCompileLayer {
    fn is_empty(&self) -> bool {
        self.quick.is_none()
            && self.partial.is_none()
            && self.full.is_none()
            && self.package.is_none()
    }
}

fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// Central storage directory for all managed projects: `~/.lifecycle/projects`.
pub fn central_projects_dir() -> PathBuf {
    home_dir().join(".lifecycle").join("projects")
}

/// True when `path` points to a YAML project config (`project.yaml` / `.yml`).
pub fn is_yaml_project(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("yaml") | Some("yml")
    )
}

/// True when `config_path` is stored centrally under `~/.lifecycle/projects/` (or declares `root:`).
pub fn is_central_yaml(config_path: &Path) -> bool {
    if !is_yaml_project(config_path) {
        return false;
    }
    let central = central_projects_dir();
    if config_path.starts_with(&central) {
        return true;
    }
    if let Ok(text) = std::fs::read_to_string(config_path) {
        if let Ok(proj) = serde_yaml::from_str::<YamlProjectFile>(&text) {
            return proj.root.as_deref().is_some_and(|r| !r.trim().is_empty());
        }
    }
    false
}

fn sanitize_slug(name: &str) -> String {
    let mut s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    s = s.trim_matches(['-', '.']).to_string();
    if s.is_empty() {
        "project".into()
    } else {
        s
    }
}

fn pick_unique_project_dir(base_dir: &Path, name: &str, target_root: &Path) -> PathBuf {
    let target_canon = std::fs::canonicalize(target_root).unwrap_or_else(|_| target_root.to_path_buf());
    let slug = sanitize_slug(name);
    let first = base_dir.join(&slug);
    if !first.exists() {
        return first;
    }
    // Reuse if it already points to the same root
    if let Ok(text) = std::fs::read_to_string(first.join("project.yaml")) {
        if let Ok(proj) = serde_yaml::from_str::<YamlProjectFile>(&text) {
            if let Some(r) = proj.root {
                let r_canon = std::fs::canonicalize(&r).unwrap_or_else(|_| PathBuf::from(&r));
                if r_canon == target_canon {
                    return first;
                }
            }
        }
    }
    for i in 2..=999 {
        let cand = base_dir.join(format!("{slug}-{i}"));
        if !cand.exists() {
            return cand;
        }
    }
    base_dir.join(format!("{slug}-{}", crate::process::now_ms()))
}

/// Find an existing central `~/.lifecycle/projects/<slug>/project.yaml` matching `root`.
pub fn find_central_project_for_root(root: &Path) -> Option<PathBuf> {
    let target = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let base = central_projects_dir();
    if !base.is_dir() {
        return None;
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    for dir in entries {
        for fname in ["project.yaml", "project.yml"] {
            let p = dir.join(fname);
            if !p.is_file() {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&p) {
                if let Ok(proj) = serde_yaml::from_str::<YamlProjectFile>(&text) {
                    if let Some(r) = proj.root {
                        let r_canon = std::fs::canonicalize(&r).unwrap_or_else(|_| PathBuf::from(&r));
                        if r_canon == target {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Given a project root directory, find the preferred config file:
/// `~/.lifecycle/projects/<slug>/project.yaml` -> `<root>/.lifecycle/project.yaml` -> `<root>/lifecycle.toml`.
pub fn resolve_project_config(root: &Path) -> Option<PathBuf> {
    if let Some(p) = find_central_project_for_root(root) {
        return Some(p);
    }
    let lc = root.join(".lifecycle");
    for name in ["project.yaml", "project.yml"] {
        let p = lc.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    let toml = root.join("lifecycle.toml");
    if toml.is_file() {
        return Some(toml);
    }
    None
}

/// Resolve the project root directory from a config path.
/// For `<root>/.lifecycle/project.yaml`, returns `<root>`.
/// For `<root>/lifecycle.toml`, returns `<root>`.
pub fn project_root(config_path: &Path) -> PathBuf {
    let parent = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if is_yaml_project(config_path)
        && parent.file_name().and_then(|n| n.to_str()) == Some(".lifecycle")
    {
        parent
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf()
    } else {
        parent.to_path_buf()
    }
}

/// Return the `.lifecycle` directory owning `project_yaml_path`.
pub fn lifecycle_dir(project_yaml_path: &Path) -> PathBuf {
    project_yaml_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new(".lifecycle"))
        .to_path_buf()
}

fn is_yaml_file(path: &Path) -> bool {
    path.is_file()
        && matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("yaml") | Some("yml")
        )
        && !path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .starts_with('.')
}

fn stem_of(path: &Path) -> Option<String> {
    path.file_stem().and_then(|s| s.to_str()).map(String::from)
}

fn parse_yaml_layer(path: &Path) -> Result<YamlServiceLayer> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Config(format!("cannot read {}: {e}", path.display())))?;
    parse_yaml_layer_str(&text, &path.display().to_string())
}

fn parse_yaml_layer_str(text: &str, label: &str) -> Result<YamlServiceLayer> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.lines().all(|l| l.trim().is_empty() || l.trim().starts_with('#')) {
        return Ok(YamlServiceLayer::default());
    }
    serde_yaml::from_str(text)
        .map_err(|e| Error::Config(format!("invalid YAML in {label}: {e}")))
}

fn merge_compile_cmd(
    base: &Option<YamlCompileCmd>,
    over: &Option<YamlCompileCmd>,
) -> Option<CompileCommand> {
    match (base, over) {
        (None, None) => None,
        (Some(b), None) => Some(CompileCommand {
            command: b.command.clone(),
            parser: b.parser.clone(),
            timeout_ms: b.timeout_ms.unwrap_or(300_000),
        }),
        (None, Some(o)) => Some(CompileCommand {
            command: o.command.clone(),
            parser: o.parser.clone(),
            timeout_ms: o.timeout_ms.unwrap_or(300_000),
        }),
        (Some(b), Some(o)) => Some(CompileCommand {
            command: o.command.clone(),
            parser: o.parser.clone().or_else(|| b.parser.clone()),
            timeout_ms: o.timeout_ms.or(b.timeout_ms).unwrap_or(300_000),
        }),
    }
}

fn merge_layers(
    defaults: Option<&YamlDefaults>,
    base: Option<&YamlServiceLayer>,
    env_override: Option<&YamlServiceLayer>,
    service_name: &str,
    env_name: &str,
) -> Result<Profile> {
    let mut env = BTreeMap::new();
    if let Some(d) = defaults {
        for (k, v) in &d.env {
            env.insert(k.clone(), v.clone());
        }
    }
    if let Some(b) = base {
        for (k, v) in &b.env {
            env.insert(k.clone(), v.clone());
        }
    }
    if let Some(o) = env_override {
        for (k, v) in &o.env {
            env.insert(k.clone(), v.clone());
        }
    }

    let workdir = env_override
        .and_then(|o| o.workdir.clone())
        .or_else(|| base.and_then(|b| b.workdir.clone()))
        .unwrap_or_else(|| ".".into());

    let output_dir = env_override
        .and_then(|o| o.output_dir.clone())
        .or_else(|| base.and_then(|b| b.output_dir.clone()));

    let mut actions = BTreeMap::new();
    if let Some(b) = base {
        for (k, v) in &b.actions {
            actions.insert(k.clone(), v.clone());
        }
    }
    if let Some(o) = env_override {
        for (k, v) in &o.actions {
            actions.insert(k.clone(), v.clone());
        }
    }

    let bs = base.and_then(|b| b.start.as_ref());
    let os = env_override.and_then(|o| o.start.as_ref());

    let start_command = os
        .and_then(|s| s.command.clone())
        .or_else(|| bs.and_then(|s| s.command.clone()))
        .unwrap_or_default();
    let start = StartConfig {
        command: start_command,
        fast_command: os
            .and_then(|s| s.fast_command.clone())
            .or_else(|| bs.and_then(|s| s.fast_command.clone())),
        ready_pattern: os
            .and_then(|s| s.ready_pattern.clone())
            .or_else(|| bs.and_then(|s| s.ready_pattern.clone())),
        ready_port: os
            .and_then(|s| s.ready_port)
            .or_else(|| bs.and_then(|s| s.ready_port)),
        ready_timeout_ms: os
            .and_then(|s| s.ready_timeout_ms)
            .or_else(|| bs.and_then(|s| s.ready_timeout_ms))
            .unwrap_or(120_000),
    };

    let bstop = base.and_then(|b| b.stop.as_ref());
    let ostop = env_override.and_then(|o| o.stop.as_ref());
    let stop_cmd = ostop
        .and_then(|s| s.command.clone())
        .or_else(|| bstop.and_then(|s| s.command.clone()));
    let stop_timeout = ostop
        .and_then(|s| s.timeout_ms)
        .or_else(|| bstop.and_then(|s| s.timeout_ms));
    let stop = if stop_cmd.is_some() || stop_timeout.is_some() {
        Some(StopConfig {
            command: stop_cmd,
            timeout_ms: stop_timeout,
        })
    } else {
        None
    };

    let brest = base.and_then(|b| b.restart.as_ref());
    let orest = env_override.and_then(|o| o.restart.as_ref());
    let restart_cmd = orest
        .and_then(|r| r.command.clone())
        .or_else(|| brest.and_then(|r| r.command.clone()));
    let restart = restart_cmd.map(|command| RestartConfig {
        command: Some(command),
    });

    let bc = base.and_then(|b| b.compile.as_ref());
    let oc = env_override.and_then(|o| o.compile.as_ref());
    let compile = CompileConfig {
        quick: merge_compile_cmd(&bc.and_then(|c| c.quick.clone()), &oc.and_then(|c| c.quick.clone())),
        partial: merge_compile_cmd(
            &bc.and_then(|c| c.partial.clone()),
            &oc.and_then(|c| c.partial.clone()),
        ),
        full: merge_compile_cmd(&bc.and_then(|c| c.full.clone()), &oc.and_then(|c| c.full.clone())),
        package: merge_compile_cmd(
            &bc.and_then(|c| c.package.clone()),
            &oc.and_then(|c| c.package.clone()),
        ),
    };

    Ok(Profile {
        service: Some(service_name.to_string()),
        env_name: Some(env_name.to_string()),
        workdir,
        output_dir,
        env,
        start,
        stop,
        restart,
        compile,
        actions,
    })
}

/// Load a `.lifecycle/project.yaml` workspace (with optional in-memory override for validation).
fn load_yaml_project_inner(
    project_yaml_path: &Path,
    override_file: Option<(&Path, &str)>,
) -> Result<Config> {
    let read_text = |p: &Path| -> Result<String> {
        if let Some((ov_path, ov_text)) = override_file {
            if p == ov_path {
                return Ok(ov_text.to_string());
            }
        }
        std::fs::read_to_string(p)
            .map_err(|e| Error::Config(format!("cannot read {}: {e}", p.display())))
    };

    let proj_text = read_text(project_yaml_path)?;
    let proj: YamlProjectFile = serde_yaml::from_str(&proj_text).map_err(|e| {
        Error::Config(format!("invalid YAML in {}: {e}", project_yaml_path.display()))
    })?;

    let mut logs = LogsConfig::default();
    if let Some(l) = &proj.logs {
        if let Some(n) = l.buffer_lines {
            logs.buffer_lines = n;
        }
        if let Some(d) = &l.dir {
            logs.dir = d.clone();
        }
        if let Some(c) = l.color {
            logs.color = c;
        }
    }
    let mut process = ProcessConfig::default();
    if let Some(p) = &proj.process {
        if let Some(ms) = p.stop_timeout_ms {
            process.stop_timeout_ms = ms;
        }
    }

    let lc_dir = lifecycle_dir(project_yaml_path);
    let services_dir = lc_dir.join("services");
    let mut profiles = BTreeMap::new();

    // Collect services from `.lifecycle/services/<service>/service[-<env>].yaml`
    // and flat files `.lifecycle/services/<service>[-<env>].yaml`.
    let mut dir_services: Vec<(String, PathBuf)> = Vec::new();
    let mut flat_files: Vec<PathBuf> = Vec::new();

    if services_dir.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&services_dir)?
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                if let Some(name) = entry.file_name().and_then(|n| n.to_str()) {
                    if !name.starts_with('.') {
                        dir_services.push((name.to_string(), entry));
                    }
                }
            } else if is_yaml_file(&entry) {
                flat_files.push(entry);
            }
        }
    }

    // 1. Directory-based services (Scheme A primary): services/<svc>/service.yaml + service-<env>.yaml
    for (svc_name, svc_dir) in dir_services {
        let mut base_layer: Option<YamlServiceLayer> = None;
        let mut env_layers: BTreeMap<String, YamlServiceLayer> = BTreeMap::new();

        let mut files: Vec<PathBuf> = std::fs::read_dir(&svc_dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| is_yaml_file(p))
            .collect();
        files.sort();

        for f in files {
            let Some(stem) = stem_of(&f) else { continue };
            let txt = read_text(&f)?;
            let layer = parse_yaml_layer_str(&txt, &f.display().to_string())?;
            if stem == "service" {
                base_layer = Some(layer);
            } else if let Some(env_name) = stem.strip_prefix("service-") {
                if !env_name.trim().is_empty() {
                    env_layers.insert(env_name.to_string(), layer);
                }
            }
        }

        if !env_layers.is_empty() {
            for (env_name, env_layer) in &env_layers {
                let key = format!("{svc_name}:{env_name}");
                let merged = merge_layers(
                    proj.defaults.as_ref(),
                    base_layer.as_ref(),
                    Some(env_layer),
                    &svc_name,
                    env_name,
                )?;
                profiles.insert(key, merged);
            }
        } else if let Some(base) = &base_layer {
            let merged = merge_layers(
                proj.defaults.as_ref(),
                Some(base),
                None,
                &svc_name,
                "default",
            )?;
            profiles.insert(svc_name.clone(), merged);
        }
    }

    // 2. Flat YAML files in `.lifecycle/services/`: `<svc>.yaml` + `<svc>-<env>.yaml`
    if !flat_files.is_empty() {
        let mut flat_bases: BTreeMap<String, YamlServiceLayer> = BTreeMap::new();
        let mut flat_envs: BTreeMap<String, BTreeMap<String, YamlServiceLayer>> = BTreeMap::new();
        let stems: Vec<(String, PathBuf)> = flat_files
            .into_iter()
            .filter_map(|p| stem_of(&p).map(|s| (s, p)))
            .collect();

        // First pass: files whose stem does not match `<existing_base>-<env>`
        let all_stems: Vec<String> = stems.iter().map(|(s, _)| s.clone()).collect();
        for (stem, path) in stems {
            let txt = read_text(&path)?;
            let layer = parse_yaml_layer_str(&txt, &path.display().to_string())?;
            // Match `<base>-<env>` if `<base>` exists as a base file OR ends with a known env suffix
            let split_match = all_stems
                .iter()
                .filter(|b| *b != &stem && stem.starts_with(&format!("{b}-")))
                .max_by_key(|b| b.len())
                .map(|b| (b.clone(), stem[b.len() + 1..].to_string()));
            if let Some((svc, env)) = split_match {
                flat_envs.entry(svc).or_default().insert(env, layer);
            } else {
                flat_bases.insert(stem, layer);
            }
        }

        for (svc, base) in &flat_bases {
            if let Some(envs) = flat_envs.remove(svc) {
                for (env_name, env_layer) in envs {
                    let key = format!("{svc}:{env_name}");
                    let merged = merge_layers(
                        proj.defaults.as_ref(),
                        Some(base),
                        Some(&env_layer),
                        svc,
                        &env_name,
                    )?;
                    profiles.insert(key, merged);
                }
            } else {
                let merged = merge_layers(
                    proj.defaults.as_ref(),
                    Some(base),
                    None,
                    svc,
                    "default",
                )?;
                profiles.insert(svc.clone(), merged);
            }
        }
        for (svc, envs) in flat_envs {
            for (env_name, env_layer) in envs {
                let key = format!("{svc}:{env_name}");
                let merged = merge_layers(
                    proj.defaults.as_ref(),
                    None,
                    Some(&env_layer),
                    &svc,
                    &env_name,
                )?;
                profiles.insert(key, merged);
            }
        }
    }

    let config = Config {
        project: Project {
            name: proj.name,
            root: proj.root,
        },
        profiles,
        logs,
        process,
        mcp: McpConfig::default(),
    };
    config.validate()?;
    Ok(config)
}

pub fn load_yaml_project(project_yaml_path: &Path) -> Result<Config> {
    load_yaml_project_inner(project_yaml_path, None)
}

/// Compute a deterministic content fingerprint across `project.yaml` (or `lifecycle.toml`)
/// and all files under `.lifecycle/services/`, immune to coarse filesystem mtime granularity.
pub fn config_fingerprint(config_path: &Path) -> Option<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let main_bytes = std::fs::read(config_path).ok()?;
    let mut hasher = DefaultHasher::new();
    config_path.hash(&mut hasher);
    main_bytes.hash(&mut hasher);

    if is_yaml_project(config_path) {
        let services_dir = lifecycle_dir(config_path).join("services");
        if services_dir.is_dir() {
            let mut paths = Vec::new();
            if let Ok(entries) = std::fs::read_dir(&services_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        if let Ok(sub) = std::fs::read_dir(&p) {
                            for f in sub.flatten() {
                                let fp = f.path();
                                if is_yaml_file(&fp) {
                                    paths.push(fp);
                                }
                            }
                        }
                    } else if is_yaml_file(&p) {
                        paths.push(p);
                    }
                }
            }
            paths.sort();
            for fp in paths {
                fp.hash(&mut hasher);
                if let Ok(bytes) = std::fs::read(&fp) {
                    bytes.hash(&mut hasher);
                }
            }
        }
    }

    Some(hasher.finish())
}

/// List all editable config files belonging to a project.
pub fn list_config_files(config_path: &Path) -> Result<Vec<ConfigFileEntry>> {
    if !is_yaml_project(config_path) {
        let rel = config_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("lifecycle.toml")
            .to_string();
        return Ok(vec![ConfigFileEntry {
            rel,
            path: config_path.to_path_buf(),
            kind: "toml".into(),
            service: None,
            env: None,
        }]);
    }

    let lc_dir = lifecycle_dir(config_path);
    let mut out = vec![ConfigFileEntry {
        rel: config_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project.yaml")
            .to_string(),
        path: config_path.to_path_buf(),
        kind: "project".into(),
        service: None,
        env: None,
    }];

    let services_dir = lc_dir.join("services");
    if services_dir.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&services_dir)?
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                let Some(svc) = entry.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if svc.starts_with('.') {
                    continue;
                }
                let mut files: Vec<PathBuf> = std::fs::read_dir(&entry)?
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| is_yaml_file(p))
                    .collect();
                files.sort();
                for f in files {
                    let fname = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    let stem = stem_of(&f).unwrap_or_default();
                    let (kind, env) = if stem == "service" {
                        ("base".to_string(), None)
                    } else if let Some(e) = stem.strip_prefix("service-") {
                        ("env".to_string(), Some(e.to_string()))
                    } else {
                        continue;
                    };
                    out.push(ConfigFileEntry {
                        rel: format!("services/{svc}/{fname}"),
                        path: f,
                        kind,
                        service: Some(svc.to_string()),
                        env,
                    });
                }
            } else if is_yaml_file(&entry) {
                let fname = entry.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let stem = stem_of(&entry).unwrap_or_default();
                out.push(ConfigFileEntry {
                    rel: format!("services/{fname}"),
                    path: entry,
                    kind: "base".into(),
                    service: Some(stem),
                    env: None,
                });
            }
        }
    }
    Ok(out)
}

/// Resolve a relative path inside `.lifecycle/` safely (prevents directory traversal).
pub fn resolve_yaml_rel(project_yaml_path: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err(Error::Config(format!("invalid relative config path '{rel}'")));
    }
    let target = lifecycle_dir(project_yaml_path).join(p);
    if !is_yaml_project(&target) {
        return Err(Error::Config(format!("config file must be .yaml or .yml: '{rel}'")));
    }
    Ok(target)
}

/// Validate and atomically save one YAML file inside `.lifecycle/`.
pub fn save_yaml_file(project_yaml_path: &Path, rel: &str, content: &str) -> Result<PathBuf> {
    let target = resolve_yaml_rel(project_yaml_path, rel)?;
    // Validate whole merged config with this proposed file content before touching disk
    if target.exists() {
        load_yaml_project_inner(project_yaml_path, Some((&target, content)))?;
    } else {
        // Creating a new service/env file: parse syntax first, write temp, validate
        parse_yaml_layer_str(content, rel)?;
    }
    write_atomic(&target, content)?;
    // Re-validate full project after writing new file (rollback on error)
    if let Err(e) = load_yaml_project(project_yaml_path) {
        return Err(e);
    }
    Ok(target)
}

fn write_atomic(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("yaml.tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn serialize_yaml<T: Serialize>(v: &T) -> Result<String> {
    let mut s = serde_yaml::to_string(v)?;
    if s.trim() == "{}" {
        s = "# Environment override (inherits service.yaml)\n".into();
    }
    Ok(s)
}

fn split_profile_key(key: &str, patch: &ProfilePatch) -> (String, String) {
    let (parsed_svc, parsed_env) = if let Some((s, e)) = key.split_once(':') {
        (s.to_string(), e.to_string())
    } else {
        (key.to_string(), "default".to_string())
    };
    let svc = patch
        .service
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or(parsed_svc);
    let env = patch
        .env_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or(parsed_env);
    (svc, env)
}

fn validate_segment(label: &str, val: &str) -> Result<()> {
    if val.trim().is_empty()
        || val.contains('/')
        || val.contains('\\')
        || val.contains("..")
        || val.contains(':')
    {
        return Err(Error::Config(format!("invalid {label} name '{val}'")));
    }
    Ok(())
}

fn apply_patch_to_layer(layer: &mut YamlServiceLayer, patch: &ProfilePatch) {
    if let Some(w) = &patch.workdir {
        layer.workdir = if w.trim().is_empty() {
            None
        } else {
            Some(w.trim().to_string())
        };
    }
    if let Some(out_dir) = &patch.output_dir {
        layer.output_dir = if out_dir.trim().is_empty() {
            None
        } else {
            Some(out_dir.trim().to_string())
        };
    }
    if let Some(env) = &patch.env {
        layer.env = env.clone();
    }
    if let Some(actions) = &patch.actions {
        for (k, v) in actions {
            if v.command.trim().is_empty() {
                layer.actions.remove(k);
            } else {
                layer.actions.insert(k.clone(), v.clone());
            }
        }
    }

    let start_touched = patch.start_command.is_some()
        || patch.fast_start_command.is_some()
        || patch.ready_pattern.is_some()
        || patch.ready_port.is_some()
        || patch.ready_timeout_ms.is_some();
    if start_touched {
        let s = layer.start.get_or_insert_with(YamlStartLayer::default);
        if let Some(cmd) = &patch.start_command {
            s.command = if cmd.trim().is_empty() {
                None
            } else {
                Some(cmd.trim().to_string())
            };
        }
        if let Some(cmd) = &patch.fast_start_command {
            s.fast_command = if cmd.trim().is_empty() {
                None
            } else {
                Some(cmd.trim().to_string())
            };
        }
        if let Some(p) = &patch.ready_pattern {
            s.ready_pattern = if p.trim().is_empty() {
                None
            } else {
                Some(p.trim().to_string())
            };
        }
        if let Some(p) = patch.ready_port {
            s.ready_port = if p == 0 { None } else { Some(p) };
        }
        if let Some(ms) = patch.ready_timeout_ms {
            s.ready_timeout_ms = if ms == 0 { None } else { Some(ms) };
        }
        if s.is_empty() {
            layer.start = None;
        }
    }

    if let Some(cmd) = &patch.stop_command {
        if cmd.trim().is_empty() {
            if let Some(st) = &mut layer.stop {
                st.command = None;
                if st.is_empty() {
                    layer.stop = None;
                }
            }
        } else {
            layer
                .stop
                .get_or_insert_with(YamlStopLayer::default)
                .command = Some(cmd.trim().to_string());
        }
    }

    if let Some(cmd) = &patch.restart_command {
        if cmd.trim().is_empty() {
            layer.restart = None;
        } else {
            layer.restart = Some(YamlRestartLayer {
                command: Some(cmd.trim().to_string()),
            });
        }
    }

    let compile_touched = patch.compile_quick.is_some()
        || patch.compile_partial.is_some()
        || patch.compile_full.is_some()
        || patch.compile_package.is_some();
    if compile_touched {
        let c = layer.compile.get_or_insert_with(YamlCompileLayer::default);
        let apply_slot = |slot: &mut Option<YamlCompileCmd>, cp: &Option<crate::config::CompilePatch>| {
            if let Some(cp) = cp {
                if cp.command.trim().is_empty() {
                    *slot = None;
                } else {
                    let prev = slot.clone();
                    let parser = cp
                        .parser
                        .clone()
                        .or_else(|| prev.as_ref().and_then(|p| p.parser.clone()));
                    let timeout_ms = match cp.timeout_ms {
                        Some(0) => None,
                        Some(ms) => Some(ms),
                        None => prev.as_ref().and_then(|p| p.timeout_ms),
                    };
                    *slot = Some(YamlCompileCmd {
                        command: cp.command.trim().to_string(),
                        parser,
                        timeout_ms,
                    });
                }
            }
        };
        apply_slot(&mut c.quick, &patch.compile_quick);
        apply_slot(&mut c.partial, &patch.compile_partial);
        apply_slot(&mut c.full, &patch.compile_full);
        apply_slot(&mut c.package, &patch.compile_package);
        if c.is_empty() {
            layer.compile = None;
        }
    }
}

/// Remove fields from `env_layer` that are identical to `base`, keeping env files minimal and DRY.
fn prune_redundant_env_fields(env_layer: &mut YamlServiceLayer, base: &YamlServiceLayer) {
    if env_layer.workdir == base.workdir {
        env_layer.workdir = None;
    }
    if env_layer.output_dir == base.output_dir {
        env_layer.output_dir = None;
    }
    env_layer
        .env
        .retain(|k, v| base.env.get(k) != Some(v));
    env_layer
        .actions
        .retain(|k, v| base.actions.get(k) != Some(v));

    if let (Some(es), Some(bs)) = (&mut env_layer.start, &base.start) {
        if es.command == bs.command {
            es.command = None;
        }
        if es.fast_command == bs.fast_command {
            es.fast_command = None;
        }
        if es.ready_pattern == bs.ready_pattern {
            es.ready_pattern = None;
        }
        if es.ready_port == bs.ready_port {
            es.ready_port = None;
        }
        if es.ready_timeout_ms == bs.ready_timeout_ms {
            es.ready_timeout_ms = None;
        }
        if es.is_empty() {
            env_layer.start = None;
        }
    }
    if env_layer.stop == base.stop {
        env_layer.stop = None;
    }
    if env_layer.restart == base.restart {
        env_layer.restart = None;
    }
    if let (Some(ec), Some(bc)) = (&mut env_layer.compile, &base.compile) {
        if ec.quick == bc.quick {
            ec.quick = None;
        }
        if ec.partial == bc.partial {
            ec.partial = None;
        }
        if ec.full == bc.full {
            ec.full = None;
        }
        if ec.package == bc.package {
            ec.package = None;
        }
        if ec.is_empty() {
            env_layer.compile = None;
        }
    }
}

/// Update or create a service/env YAML file in `.lifecycle/services/<svc>/`.
pub fn yaml_update_profile(
    project_yaml_path: &Path,
    profile_key: &str,
    patch: &ProfilePatch,
) -> Result<()> {
    let (old_svc, old_env) = if let Some((s, e)) = profile_key.split_once(':') {
        (s.to_string(), e.to_string())
    } else {
        (profile_key.to_string(), "default".to_string())
    };
    let (svc, env) = split_profile_key(profile_key, patch);
    validate_segment("service", &svc)?;
    validate_segment("env", &env)?;

    let services_dir = lifecycle_dir(project_yaml_path).join("services");
    let svc_dir = services_dir.join(&svc);
    let base_path = svc_dir.join("service.yaml");

    // If env_name was changed on an existing env file, rename `service-<old>.yaml` -> `service-<new>.yaml`
    if old_svc == svc && old_env != env && old_env != "default" {
        let old_env_path = svc_dir.join(format!("service-{old_env}.yaml"));
        let new_env_path = svc_dir.join(format!("service-{env}.yaml"));
        if old_env_path.is_file() && !new_env_path.exists() {
            std::fs::rename(&old_env_path, &new_env_path)?;
        }
    }

    let env_path = svc_dir.join(format!("service-{env}.yaml"));
    let base_exists = base_path.is_file();
    let env_exists = env != "default" && env_path.is_file();

    if !base_exists {
        // Brand-new service: put shared fields into `service.yaml`, and if env != "default", create `service-<env>.yaml`
        let mut base = YamlServiceLayer::default();
        apply_patch_to_layer(&mut base, patch);
        if base.workdir.is_none() {
            base.workdir = Some(".".into());
        }
        if env == "default" {
            write_atomic(&base_path, &serialize_yaml(&base)?)?;
        } else {
            // Split env-specific fields (ready_port + env map) into service-<env>.yaml
            let mut env_layer = YamlServiceLayer::default();
            if !base.env.is_empty() {
                env_layer.env = std::mem::take(&mut base.env);
            }
            if let Some(s) = &mut base.start {
                if let Some(port) = s.ready_port.take() {
                    env_layer.start = Some(YamlStartLayer {
                        ready_port: Some(port),
                        ..Default::default()
                    });
                }
            }
            write_atomic(&base_path, &serialize_yaml(&base)?)?;
            write_atomic(&env_path, &serialize_yaml(&env_layer)?)?;
        }
    } else if env == "default" && !env_exists {
        // Editing base-only service
        let mut base = parse_yaml_layer(&base_path)?;
        apply_patch_to_layer(&mut base, patch);
        write_atomic(&base_path, &serialize_yaml(&base)?)?;
    } else {
        // Service already has `service.yaml`: update `service-<env>.yaml` with diffs
        let base = parse_yaml_layer(&base_path)?;
        let mut env_layer = if env_path.is_file() {
            parse_yaml_layer(&env_path)?
        } else {
            YamlServiceLayer::default()
        };
        apply_patch_to_layer(&mut env_layer, patch);
        prune_redundant_env_fields(&mut env_layer, &base);
        write_atomic(&env_path, &serialize_yaml(&env_layer)?)?;
    }

    load_yaml_project(project_yaml_path)?;
    Ok(())
}

pub fn yaml_delete_profile(project_yaml_path: &Path, profile_key: &str) -> Result<()> {
    let services_dir = lifecycle_dir(project_yaml_path).join("services");
    let (svc, env) = if let Some((s, e)) = profile_key.split_once(':') {
        (s, Some(e))
    } else {
        (profile_key, None)
    };
    let svc_dir = services_dir.join(svc);
    if let Some(e) = env {
        for ext in ["yaml", "yml"] {
            let p = svc_dir.join(format!("service-{e}.{ext}"));
            if p.is_file() {
                std::fs::remove_file(&p)?;
            }
        }
        // If no env files remain and only service.yaml exists, remove the whole dir if deleting last profile
        let remaining_envs = std::fs::read_dir(&svc_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|ent| {
                ent.path()
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with("service-"))
            })
            .count();
        if remaining_envs == 0 {
            let _ = std::fs::remove_dir_all(&svc_dir);
        }
    } else if svc_dir.is_dir() {
        std::fs::remove_dir_all(&svc_dir)?;
    } else {
        for ext in ["yaml", "yml"] {
            let p = services_dir.join(format!("{svc}.{ext}"));
            if p.is_file() {
                std::fs::remove_file(&p)?;
            }
        }
    }
    load_yaml_project(project_yaml_path)?;
    Ok(())
}

pub fn yaml_rename_project(project_yaml_path: &Path, new_name: &str) -> Result<()> {
    if new_name.trim().is_empty() {
        return Err(Error::Config("project name must not be empty".into()));
    }
    let text = std::fs::read_to_string(project_yaml_path)?;
    let mut proj: YamlProjectFile = serde_yaml::from_str(&text)?;
    proj.name = new_name.trim().to_string();
    write_atomic(project_yaml_path, &serialize_yaml(&proj)?)?;
    load_yaml_project(project_yaml_path)?;
    Ok(())
}

pub fn yaml_rename_profile(project_yaml_path: &Path, old_key: &str, new_key: &str) -> Result<()> {
    if old_key == new_key {
        return Ok(());
    }
    let (old_svc, old_env) = old_key
        .split_once(':')
        .ok_or_else(|| Error::Config(format!("cannot rename base profile '{old_key}'")))?;
    let new_env = new_key
        .split_once(':')
        .map(|(_, e)| e)
        .unwrap_or(new_key)
        .trim();
    validate_segment("env", new_env)?;
    let svc_dir = lifecycle_dir(project_yaml_path).join("services").join(old_svc);
    let old_path = svc_dir.join(format!("service-{old_env}.yaml"));
    let new_path = svc_dir.join(format!("service-{new_env}.yaml"));
    if !old_path.is_file() {
        return Err(Error::NotFound(format!("env file {} not found", old_path.display())));
    }
    if new_path.exists() {
        return Err(Error::Config(format!("env '{new_env}' already exists")));
    }
    std::fs::rename(&old_path, &new_path)?;
    load_yaml_project(project_yaml_path)?;
    Ok(())
}

pub fn yaml_rename_service(
    project_yaml_path: &Path,
    old_service: &str,
    new_service: &str,
) -> Result<()> {
    validate_segment("service", new_service)?;
    if old_service == new_service {
        return Ok(());
    }
    let services_dir = lifecycle_dir(project_yaml_path).join("services");
    let old_dir = services_dir.join(old_service);
    let new_dir = services_dir.join(new_service);
    if !old_dir.is_dir() {
        return Err(Error::NotFound(format!("service '{old_service}' not found")));
    }
    if new_dir.exists() {
        return Err(Error::Config(format!("service '{new_service}' already exists")));
    }
    std::fs::rename(&old_dir, &new_dir)?;
    load_yaml_project(project_yaml_path)?;
    Ok(())
}

/// Initialize a brand-new YAML project centrally under `~/.lifecycle/projects/<slug>/`
/// so the managed project directory stays completely clean (zero files added to the repo).
pub fn init_yaml_project(
    root: &Path,
    name: &str,
    d: &Detected,
    port_override: Option<u16>,
    command_override: Option<&str>,
) -> Result<PathBuf> {
    init_yaml_project_at(&central_projects_dir(), root, name, d, port_override, command_override)
}

pub fn init_yaml_project_at(
    central_base: &Path,
    root: &Path,
    name: &str,
    d: &Detected,
    port_override: Option<u16>,
    command_override: Option<&str>,
) -> Result<PathBuf> {
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let lc_dir = pick_unique_project_dir(central_base, name, &canonical_root);
    let project_yaml = lc_dir.join("project.yaml");
    let proj = YamlProjectFile {
        name: name.to_string(),
        root: Some(canonical_root.to_string_lossy().into_owned()),
        logs: None,
        process: None,
        defaults: None,
    };
    write_atomic(&project_yaml, &serialize_yaml(&proj)?)?;

    let svc_name = match d.kind.as_str() {
        "node" => "web",
        "java" | "rust" => "app",
        _ => "main",
    };
    let command = command_override
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(|| d.start_command.clone());
    let port = port_override.or(d.ready_port);

    let compile = d.compile_quick.as_ref().map(|c| YamlCompileLayer {
        quick: Some(YamlCompileCmd {
            command: c.clone(),
            parser: Some(d.parser.clone().unwrap_or_else(|| "generic".into())),
            timeout_ms: Some(300_000),
        }),
        ..Default::default()
    });

    let base = YamlServiceLayer {
        workdir: Some(".".into()),
        output_dir: None,
        env: BTreeMap::new(),
        start: Some(YamlStartLayer {
            command: Some(command),
            fast_command: None,
            ready_pattern: d.ready_pattern.clone(),
            ready_port: None,
            ready_timeout_ms: Some(60_000),
        }),
        stop: None,
        restart: None,
        compile,
        actions: BTreeMap::new(),
    };
    let dev = YamlServiceLayer {
        start: port.map(|p| YamlStartLayer {
            ready_port: Some(p),
            ..Default::default()
        }),
        ..Default::default()
    };

    let svc_dir = lc_dir.join("services").join(svc_name);
    write_atomic(&svc_dir.join("service.yaml"), &serialize_yaml(&base)?)?;
    write_atomic(&svc_dir.join("service-dev.yaml"), &serialize_yaml(&dev)?)?;
    load_yaml_project(&project_yaml)?;
    Ok(project_yaml)
}

fn profile_to_layer(p: &Profile) -> YamlServiceLayer {
    let compile = {
        let to_cmd = |c: &Option<CompileCommand>| {
            c.as_ref().map(|x| YamlCompileCmd {
                command: x.command.clone(),
                parser: x.parser.clone(),
                timeout_ms: if x.timeout_ms == 300_000 {
                    None
                } else {
                    Some(x.timeout_ms)
                },
            })
        };
        let c = YamlCompileLayer {
            quick: to_cmd(&p.compile.quick),
            partial: to_cmd(&p.compile.partial),
            full: to_cmd(&p.compile.full),
            package: to_cmd(&p.compile.package),
        };
        if c.is_empty() { None } else { Some(c) }
    };
    YamlServiceLayer {
        workdir: Some(p.workdir.clone()),
        output_dir: p.output_dir.clone(),
        env: p.env.clone(),
        start: Some(YamlStartLayer {
            command: Some(p.start.command.clone()),
            fast_command: p.start.fast_command.clone(),
            ready_pattern: p.start.ready_pattern.clone(),
            ready_port: p.start.ready_port,
            ready_timeout_ms: if p.start.ready_timeout_ms == 120_000 {
                None
            } else {
                Some(p.start.ready_timeout_ms)
            },
        }),
        stop: p.stop.as_ref().map(|s| YamlStopLayer {
            command: s.command.clone(),
            timeout_ms: s.timeout_ms,
        }),
        restart: p.restart.as_ref().map(|r| YamlRestartLayer {
            command: r.command.clone(),
        }),
        compile,
        actions: p.actions.clone(),
    }
}

/// Migrate an in-repo `lifecycle.toml` or `<root>/.lifecycle/project.yaml`
/// into central `~/.lifecycle/projects/<slug>/` so the project repo stays clean.
pub fn migrate_toml_to_yaml(old_path: &Path) -> Result<PathBuf> {
    migrate_to_central_at(&central_projects_dir(), old_path)
}

pub fn migrate_to_central_at(central_base: &Path, old_path: &Path) -> Result<PathBuf> {
    if is_central_yaml(old_path) {
        return Ok(old_path.to_path_buf());
    }
    let cfg = Config::load(old_path)?;
    let root = cfg
        .project
        .root
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| project_root(old_path));
    let canonical_root = std::fs::canonicalize(&root).unwrap_or(root);
    let lc_dir = pick_unique_project_dir(central_base, &cfg.project.name, &canonical_root);
    let project_yaml = lc_dir.join("project.yaml");

    let proj = YamlProjectFile {
        name: cfg.project.name.clone(),
        root: Some(canonical_root.to_string_lossy().into_owned()),
        logs: if cfg.logs.buffer_lines != 5000
            || cfg.logs.dir != ".lifecycle/logs"
            || !cfg.logs.color
        {
            Some(YamlLogsConfig {
                buffer_lines: Some(cfg.logs.buffer_lines),
                dir: Some(cfg.logs.dir.clone()),
                color: Some(cfg.logs.color),
            })
        } else {
            None
        },
        process: if cfg.process.stop_timeout_ms != 5000 {
            Some(YamlProcessConfig {
                stop_timeout_ms: Some(cfg.process.stop_timeout_ms),
            })
        } else {
            None
        },
        defaults: None,
    };
    write_atomic(&project_yaml, &serialize_yaml(&proj)?)?;

    // Group profiles by service name
    let mut by_service: BTreeMap<String, Vec<(String, Profile)>> = BTreeMap::new();
    for (key, prof) in cfg.profiles {
        let (svc, env) =
            parse_service_and_env(&key, prof.service.as_deref(), prof.env_name.as_deref());
        by_service.entry(svc).or_default().push((env, prof));
    }

    for (svc, entries) in by_service {
        let svc_dir = lc_dir.join("services").join(&svc);
        let mut base = profile_to_layer(&entries[0].1);
        base.env.clear();
        if let Some(s) = &mut base.start {
            s.ready_port = None;
        }
        write_atomic(&svc_dir.join("service.yaml"), &serialize_yaml(&base)?)?;

        for (env_name, prof) in entries {
            let mut env_layer = profile_to_layer(&prof);
            prune_redundant_env_fields(&mut env_layer, &base);
            let env_file = svc_dir.join(format!("service-{env_name}.yaml"));
            write_atomic(&env_file, &serialize_yaml(&env_layer)?)?;
        }
    }

    // Verify new central YAML structure loads & validates before cleaning up old in-repo config
    load_yaml_project(&project_yaml)?;
    if is_yaml_project(old_path) {
        let old_lc = lifecycle_dir(old_path);
        if old_lc.file_name().and_then(|n| n.to_str()) == Some(".lifecycle") && old_lc != lc_dir {
            let _ = std::fs::remove_file(old_path);
            let _ = std::fs::remove_dir_all(old_lc.join("services"));
        }
    } else if old_path.is_file() {
        let backup = old_path.with_extension("toml.bak");
        let _ = std::fs::rename(old_path, backup);
    }
    Ok(project_yaml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_spring_cloud_style_base_and_env_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let lc = tmp.path().join(".lifecycle");
        std::fs::create_dir_all(lc.join("services/gateway")).unwrap();
        std::fs::write(
            lc.join("project.yaml"),
            "name: cloud-demo\ndefaults:\n  env:\n    TZ: Asia/Shanghai\n",
        )
        .unwrap();
        std::fs::write(
            lc.join("services/gateway/service.yaml"),
            r#"
workdir: gateway
env:
  APP_NAME: gateway
start:
  command: mvn spring-boot:run
  ready_pattern: "Started .* in"
compile:
  quick:
    command: mvn test-compile
    parser: maven
"#,
        )
        .unwrap();
        std::fs::write(
            lc.join("services/gateway/service-dev.yaml"),
            r#"
env:
  SPRING_PROFILES_ACTIVE: dev
start:
  ready_port: 8080
"#,
        )
        .unwrap();
        std::fs::write(
            lc.join("services/gateway/service-prod.yaml"),
            r#"
env:
  SPRING_PROFILES_ACTIVE: prod
start:
  command: java -jar target/gateway.jar
  ready_port: 9090
"#,
        )
        .unwrap();

        let cfg = load_yaml_project(&lc.join("project.yaml")).unwrap();
        assert_eq!(cfg.project.name, "cloud-demo");
        assert_eq!(cfg.profiles.len(), 2);

        let dev = cfg.profile("gateway:dev").unwrap();
        assert_eq!(dev.service.as_deref(), Some("gateway"));
        assert_eq!(dev.env_name.as_deref(), Some("dev"));
        assert_eq!(dev.workdir, "gateway");
        assert_eq!(dev.start.command, "mvn spring-boot:run");
        assert_eq!(dev.start.ready_port, Some(8080));
        assert_eq!(dev.env["TZ"], "Asia/Shanghai");
        assert_eq!(dev.env["APP_NAME"], "gateway");
        assert_eq!(dev.env["SPRING_PROFILES_ACTIVE"], "dev");
        assert_eq!(dev.compile.quick.as_ref().unwrap().command, "mvn test-compile");

        let prod = cfg.profile("gateway:prod").unwrap();
        assert_eq!(prod.start.command, "java -jar target/gateway.jar");
        assert_eq!(prod.start.ready_port, Some(9090));
        assert_eq!(prod.env["SPRING_PROFILES_ACTIVE"], "prod");
        assert_eq!(prod.compile.quick.as_ref().unwrap().command, "mvn test-compile");
    }

    #[test]
    fn migrates_legacy_toml_to_central_yaml_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let central = tmp.path().join("central-projects");
        std::fs::create_dir_all(&repo).unwrap();
        let toml_path = repo.join("lifecycle.toml");
        std::fs::write(
            &toml_path,
            r#"
[project]
name = "Demo"

[profiles.default]
service = "desktop"
env_name = "dev"
workdir = "."

[profiles.default.start]
command = "cargo run"
ready_port = 39517

[profiles.default.compile.quick]
command = "cargo check"
parser = "cargo"
"#,
        )
        .unwrap();

        let yaml_path = migrate_to_central_at(&central, &toml_path).unwrap();
        assert!(yaml_path.is_file());
        assert!(yaml_path.starts_with(&central));
        assert!(!repo.join(".lifecycle").exists());
        assert!(!toml_path.exists());
        assert!(repo.join("lifecycle.toml.bak").is_file());

        let cfg = load_yaml_project(&yaml_path).unwrap();
        assert_eq!(cfg.project.name, "Demo");
        let paths = crate::config::ProjectPaths::new(&yaml_path, &cfg);
        assert_eq!(paths.root, std::fs::canonicalize(&repo).unwrap());
        assert!(paths.log_dir.starts_with(&central));
        assert!(paths.state_file.starts_with(&central));
        assert!(paths.builds_file().starts_with(&central));
        let p = cfg.profile("desktop:dev").unwrap();
        assert_eq!(p.service.as_deref(), Some("desktop"));
        assert_eq!(p.env_name.as_deref(), Some("dev"));
        assert_eq!(p.start.command, "cargo run");
        assert_eq!(p.start.ready_port, Some(39517));
        assert_eq!(p.compile.quick.as_ref().unwrap().command, "cargo check");
    }
}
