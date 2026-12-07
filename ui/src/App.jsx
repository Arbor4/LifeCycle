import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, BASE, notify, profilePath } from "./lib/api.js";
import { pushToast } from "./lib/toast.js";
import { adoptTheme } from "./lib/theme.js";
import { adoptLang, useI18n, t as tr } from "./lib/i18n.js";
import { formatDuration, formatElapsed } from "./lib/format.js";
import Sidebar from "./lib/Sidebar.jsx";
import StatusCard from "./lib/StatusCard.jsx";
import LogPanel from "./lib/LogPanel.jsx";
import PartialModal from "./lib/PartialModal.jsx";
import SettingsPanel from "./lib/SettingsPanel.jsx";
import ConfigPanel from "./lib/ConfigPanel.jsx";
import ServicesView from "./lib/ServicesView.jsx";
import GroupsView from "./lib/GroupsView.jsx";
import McpView from "./lib/McpView.jsx";
import ToastHost from "./lib/ToastHost.jsx";
import RegisterModal from "./lib/RegisterModal.jsx";
import { useMediaQuery } from "./lib/useMediaQuery.js";
import ProjectManageModal from "./lib/ProjectManageModal.jsx";
import CommandPalette from "./lib/CommandPalette.jsx";
import Icon from "./lib/Icon.jsx";

const TABS = [
  ["logs", "日志", "logs"],
  ["config", "配置", "config"],
];

export default function App() {
  const { t } = useI18n();
  const [projects, setProjects] = useState([]);
  const [sel, setSel] = useState({ project: null, profile: null });
  const [selectedProject, setSelectedProject] = useState(null);
  const [view, setView] = useState("services");
  const [tab, setTab] = useState("logs");
  const [logSource, setLogSource] = useState("run");
  const [errorsByProfile, setErrorsByProfile] = useState({});
  const [busy, setBusy] = useState({});
  const [busyStartedAt, setBusyStartedAt] = useState({});
  const [nowTick, setNowTick] = useState(Date.now());
  const [message, setMessage] = useState(null);
  const [showPartial, setShowPartial] = useState(false);
  const [showActionsMenu, setShowActionsMenu] = useState(false);
  const [showRegister, setShowRegister] = useState(false);
  const [mobileNav, setMobileNav] = useState(false);
  const isMobile = useMediaQuery("(max-width: 767px)");
  const isTablet = useMediaQuery("(max-width: 1023px)");
  const [registerKind, setRegisterKind] = useState("project");
  const [manageProject, setManageProject] = useState(null);
  const [settings, setSettings] = useState({ notifications: true, log_lines: 5000 });
  const [online, setOnline] = useState(false);
  const [showCommandPalette, setShowCommandPalette] = useState(false);
  const [collapsed, setCollapsed] = useState(() => {
    try {
      return localStorage.getItem("lifecycle-sidebar-collapsed") === "1";
    } catch {
      return false;
    }
  });

  useEffect(() => {
    if (!isMobile) setMobileNav(false);
  }, [isMobile]);

  // 进入平板宽度默认收为图标栏，把宽度让给内容；用户仍可手动展开
  useEffect(() => {
    if (isTablet) setCollapsed(true);
  }, [isTablet]);

  useEffect(() => {
    try {
      localStorage.setItem("lifecycle-sidebar-collapsed", collapsed ? "1" : "0");
    } catch {
      // ignore
    }
  }, [collapsed]);

  const prevStates = useRef({});
  const selRef = useRef(sel);
  selRef.current = sel;
  const settingsRef = useRef(settings);
  settingsRef.current = settings;

  const key = `${sel.project}/${sel.profile}`;
  const current = useMemo(
    () =>
      projects.find((p) => p.project === sel.project)?.profiles.find((p) => p.profile === sel.profile) ?? null,
    [projects, sel]
  );
  const currentErrors = errorsByProfile[key] ?? null;
  const remoteCompile = current?.compiling ?? null;
  const isBusy = !!busy[key] || !!remoteCompile;
  const running = current?.state === "running" || current?.state === "starting";
  const packaging = busy[key] === "package" || remoteCompile?.kind === "package";
  const compiling = !packaging && (busy[key] === "compile" || !!remoteCompile);
  const activeCompileStart = remoteCompile?.started_at_ms ?? busyStartedAt[key] ?? null;

  useEffect(() => {
    if (!compiling && !packaging) return undefined;
    setNowTick(Date.now());
    const tm = setInterval(() => setNowTick(Date.now()), 1000);
    return () => clearInterval(tm);
  }, [compiling, packaging]);

  const openDetail = useCallback((project, profile, source = "run") => {
    setSel({ project, profile });
    setView("detail");
    setTab("logs");
    if (source) setLogSource(source);
  }, []);

  const refresh = useCallback(async () => {
    const data = await api("/api/projects");
    setProjects(data);
    setOnline(true);
    if (!selRef.current.project && data.length) {
      setSel({ project: data[0].project, profile: data[0].profiles[0]?.profile ?? "default" });
    }
    return data;
  }, []);

  const detectChanges = useCallback((next) => {
    for (const p of next) {
      for (const s of p.profiles) {
        const k = `${p.project}/${s.profile}`;
        const prev = prevStates.current[k];
        if (prev && settingsRef.current.notifications) {
          if (s.state === "crashed" && prev.state !== "crashed") {
            notify(tr("LifeCycle：进程崩溃"), tr("{k} 意外退出", { k }));
            pushToast(tr("{k} 崩溃", { k }), { kind: "error" });
          }
          const ts = s.last_build?.finished_at_ms;
          if (ts && ts !== prev.buildTs && s.last_build && !s.last_build.success) {
            notify(tr("LifeCycle：编译失败"), tr("{k} 有 {n} 个错误", { k, n: s.last_build.error_count }));
          }
        }
        prevStates.current[k] = { state: s.state, buildTs: s.last_build?.finished_at_ms };
      }
    }
  }, []);

  useEffect(() => {
    let alive = true;
    (async () => {
      for (let i = 0; i < 20 && alive; i++) {
        try {
          await refresh();
          if (!alive) return;
          setMessage(null);
          break;
        } catch (e) {
          if (!alive) return;
          setMessage(e.message);
          await new Promise((r) => setTimeout(r, 500));
        }
      }
      api("/api/settings")
        .then((s) => {
          if (!alive) return;
          setSettings(s);
          if (s.theme) adoptTheme(s.theme);
          if (s.language) adoptLang(s.language);
        })
        .catch(() => {});
    })();

    const es = new EventSource(`${BASE}/api/events`);
    es.addEventListener("status", (e) => {
      const next = JSON.parse(e.data);
      detectChanges(next);
      setProjects(next);
      setOnline(true);
      setMessage(null);
      if (!selRef.current.project && next.length) {
        setSel({ project: next[0].project, profile: next[0].profiles[0]?.profile ?? "default" });
      }
    });
    es.onerror = () => setOnline(false);
    return () => {
      alive = false;
      es.close();
    };
  }, [refresh, detectChanges]);

  const act = useCallback(
    async (name, fn) => {
      const k = `${selRef.current.project}/${selRef.current.profile}`;
      setBusy((b) => ({ ...b, [k]: name }));
      if (name === "compile" || name === "package") {
        setBusyStartedAt((m) => ({ ...m, [k]: Date.now() }));
      }
      setMessage(null);
      if (name === "compile" || name === "package") {
        setLogSource("build");
        setTab("logs");
        setErrorsByProfile((prev) => {
          if (!(k in prev)) return prev;
          const next = { ...prev };
          delete next[k];
          return next;
        });
      } else if (name === "start" || name === "restart") {
        setLogSource("run");
        setTab("logs");
      }
      try {
        const r = await fn();
        if (r && Array.isArray(r.errors)) {
          setErrorsByProfile((prev) => ({ ...prev, [k]: r }));
          const pkg = name === "package";
          pushToast(
            r.cancelled
              ? pkg
                ? tr("打包已取消")
                : tr("编译已取消")
              : r.success
                ? pkg
                  ? tr("打包成功 · {dur}", { dur: formatDuration(r.duration_ms) })
                  : tr("编译成功 · {dur}", { dur: formatDuration(r.duration_ms) })
                : pkg
                  ? tr("打包失败 · {n} 错误", { n: r.errors.length })
                  : tr("编译失败 · {n} 错误", { n: r.errors.length }),
            { kind: r.success ? "success" : "error" }
          );
        } else if (name === "start") {
          pushToast(r?.ready ? tr("{k} 已启动（就绪）", { k }) : tr("{k} 已启动", { k }), { kind: "success" });
        } else if (name === "stop") {
          pushToast(tr("{k} 已停止", { k }), { kind: "success" });
        } else if (name === "restart") {
          pushToast(tr("{k} 已重启", { k }), { kind: "success" });
        }
        await refresh();
      } catch (e) {
        setMessage(e.message);
        await refresh().catch(() => {});
      } finally {
        setBusy((b) => {
          const next = { ...b };
          delete next[k];
          return next;
        });
        setBusyStartedAt((m) => {
          if (!(k in m)) return m;
          const next = { ...m };
          delete next[k];
          return next;
        });
      }
    },
    [refresh]
  );

  const post = (suffix, body) =>
    api(profilePath(sel.project, sel.profile, suffix), { method: "POST", body: JSON.stringify(body ?? {}) });

  const start = () => act("start", () => post("/start", { wait: true }));
  const startFast = () => act("start", () => post("/start", { wait: false }));
  const stop = () => act("stop", () => post("/stop"));
  const restart = () => act("restart", () => post("/restart", { wait: true }));
  const compileQuick = () => act("compile", () => post("/compile", { kind: "quick" }));
  const compileFull = () => act("compile", () => post("/compile", { kind: "full" }));
  const compilePackage = () => act("package", () => post("/compile", { kind: "package" }));
  const runAction = (actionKey) => {
    setShowActionsMenu(false);
    act("compile", () => post(`/actions/${encodeURIComponent(actionKey)}`, {}));
  };
  const compilePartial = (targets) => {
    setShowPartial(false);
    act("compile", () => post("/compile", { kind: "partial", targets }));
  };
  const cancelCompile = () => post("/compile/cancel").catch((e) => setMessage(e.message));

  async function openOutputDir() {
    try {
      const r = await post("/open-output", {});
      pushToast(t("已打开产物目录：{path}", { path: r.path ?? "" }), { kind: "success", duration: 2500 });
    } catch (e) {
      pushToast(e.message, { kind: "error" });
    }
  }

  async function openConfigFile() {
    try {
      const r = await post("/open-config", {});
      pushToast(t("已定位配置文件：{path}", { path: r.path ?? "" }), { kind: "success", duration: 2500 });
    } catch (e) {
      pushToast(e.message, { kind: "error" });
    }
  }

  async function reload() {
    try {
      await api(`/api/projects/${encodeURIComponent(sel.project)}/reload`, { method: "POST" });
      setMessage(null);
      pushToast(t("配置已重载"), { kind: "success" });
      await refresh();
    } catch (e) {
      setMessage(e.message);
    }
  }

  const currentProjectProfiles = useMemo(
    () => projects.find((p) => p.project === sel.project)?.profiles ?? [],
    [projects, sel.project]
  );

  const groupedActions = useMemo(() => {
    const map = current?.actions ?? {};
    const groups = new Map();
    for (const [name, cfg] of Object.entries(map)) {
      const g = cfg.group?.trim() || "Lifecycle";
      if (!groups.has(g)) groups.set(g, []);
      groups.get(g).push({ name, ...cfg });
    }
    return Array.from(groups.entries());
  }, [current?.actions]);
  const actionCount = Object.keys(current?.actions ?? {}).length;

  // 全局快捷键监听（⌘K 打开命令面板，⌘R 重启，⌘B 快速编译）
  useEffect(() => {
    function handleKeyDown(e) {
      const isCmd = e.metaKey || e.ctrlKey;
      if (isCmd && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setShowCommandPalette((v) => !v);
        return;
      }
      const isInput = ["INPUT", "TEXTAREA", "SELECT"].includes(document.activeElement?.tagName);
      if (isInput) return;

      if (isCmd && e.key.toLowerCase() === "r") {
        e.preventDefault();
        if (current) restart();
      } else if (isCmd && e.key.toLowerCase() === "b") {
        e.preventDefault();
        if (current && !isBusy) compileQuick();
      }
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [current, isBusy, restart, compileQuick]);

  return (
    <div className="flex h-full">
      {isMobile && mobileNav && (
        <div
          className="fixed inset-0 z-40 bg-[var(--scrim)] backdrop-blur-[2px]"
          onClick={() => setMobileNav(false)}
        />
      )}
      <div
        className={
          isMobile
            ? `fixed inset-y-0 left-0 z-50 flex transition-transform duration-200 ${
                mobileNav ? "translate-x-0" : "-translate-x-full"
              }`
            : "contents"
        }
      >
      <Sidebar
        projects={projects}
        sel={sel}
        view={view}
        selectedProject={selectedProject}
        online={online}
        collapsed={isMobile ? false : collapsed}
        onToggleCollapsed={isMobile ? () => setMobileNav(false) : () => setCollapsed((c) => !c)}
        onSelect={(p, pr, src) => {
          openDetail(p, pr, src);
          if (isMobile) setMobileNav(false);
        }}
        onSelectProject={(p) => {
          setSelectedProject(p);
          setView("services");
          if (isMobile) setMobileNav(false);
        }}
        onNavigate={(v) => {
          setView(v);
          if (v !== "services") setSelectedProject(null);
          if (isMobile) setMobileNav(false);
        }}
        onOpenAddProject={() => {
          setRegisterKind("project");
          setShowRegister(true);
          if (isMobile) setMobileNav(false);
        }}
        onManageProject={(p) => setManageProject(p)}
        onAddServiceToProject={(p) => {
          setSelectedProject(p);
          setRegisterKind("service");
          setShowRegister(true);
        }}
      />
      </div>

      <main className="flex min-w-0 flex-1 flex-col bg-[var(--bg0)]">
        {isMobile && (
          <div className="flex h-11 flex-none items-center gap-2 border-b border-[var(--line)] bg-[var(--bg1)] px-2.5">
            <button
              type="button"
              className="flex h-8 w-8 flex-none items-center justify-center rounded-lg text-[var(--mut)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
              onClick={() => setMobileNav(true)}
              title={t("打开导航")}
            >
              <Icon name="menu" size={16} />
            </button>
            <span className="min-w-0 flex-1 truncate text-sm font-semibold tracking-tight text-[var(--txt)]">
              {view === "detail" && current
                ? `${current.service || current.profile}`
                : view === "groups"
                  ? t("服务分组")
                  : view === "mcp"
                    ? t("MCP 配置")
                    : view === "settings"
                      ? t("全局设置")
                      : selectedProject || "LifeCycle"}
            </span>
            <button
              type="button"
              className="flex h-8 w-8 flex-none items-center justify-center rounded-lg text-[var(--mut)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
              onClick={() => setShowCommandPalette(true)}
              title={t("命令面板 (⌘K)")}
            >
              <Icon name="search" size={15} />
            </button>
            <span
              className={`dot flex-none ${online ? "dot-running" : "dot-crashed"}`}
              title={online ? t("后端服务在线（端口 39517）") : t("后端服务离线")}
            />
          </div>
        )}
        {view === "services" ? (
          <ServicesView
            projects={projects}
            selectedProject={selectedProject}
            onSelectProject={setSelectedProject}
            onOpenAdd={() => {
              setRegisterKind("service");
              setShowRegister(true);
            }}
            onManageProject={(p) => setManageProject(p)}
            onOpen={openDetail}
          />
        ) : view === "groups" ? (
          <GroupsView projects={projects} onOpen={openDetail} />
        ) : view === "mcp" ? (
          <McpView />
        ) : view === "settings" ? (
          <SettingsPanel />
        ) : current ? (
          <div className="flex min-h-0 flex-1 flex-col bg-[var(--bg0)]">
            {/* 详情顶栏：第一行完整展示服务身份与状态（永不挤压截断），第二行舒展排列大操作按钮 */}
            <div className="flex flex-col gap-2.5 px-3 pt-3 pb-2.5 sm:px-5 sm:pt-3.5 sm:pb-3">
              <div className="flex flex-col gap-2.5">
                <div className="flex min-w-0 items-start gap-2.5">
                  <button
                    type="button"
                    className="mt-0.5 flex h-8 w-8 flex-none items-center justify-center rounded-lg border border-[var(--line)] bg-[var(--bg1)] text-[var(--mut)] transition-colors hover:border-[var(--line3)] hover:text-[var(--txt)]"
                    onClick={() => setView("services")}
                    title={t("返回服务列表")}
                  >
                    <Icon name="back" size={15} />
                  </button>
                  <StatusCard
                    status={current}
                    project={sel.project}
                    profiles={currentProjectProfiles}
                    onRefresh={refresh}
                    onSelect={openDetail}
                    onAddProfile={(p) => {
                      setSelectedProject(p);
                      setRegisterKind("service");
                      setShowRegister(true);
                    }}
                  />
                </div>

                {/* 运行与编译操作区：独占一行，宽敞好点不挤占标题 */}
                <div className="flex flex-wrap items-center gap-2.5 pl-0 sm:pl-10">
                  {/* 运行控制组 */}
                  <div className="flex items-center gap-1.5 rounded-xl border border-[var(--line)] bg-[var(--bg1)] p-1.5 shadow-xs">
                    {running ? (
                      <>
                        <button
                          className="btn btn-soft-red h-9 px-3.5! text-[13px] font-semibold"
                          disabled={isBusy}
                          onClick={stop}
                          title={t("停止当前运行中的服务")}
                        >
                          <Icon name="stop" size={14} />
                          <span>{t("停止")}</span>
                        </button>
                        <button
                          className="btn btn-ghost h-9 px-3! text-[13px] font-medium text-[var(--amb)]"
                          disabled={isBusy}
                          onClick={restart}
                          title={t("重启当前服务 (⌘R)")}
                        >
                          <Icon name="restart" size={14} />
                          <span>{t("重启")}</span>
                        </button>
                      </>
                    ) : (
                      <>
                        <button
                          className="btn btn-success h-9 px-4! text-[13px] font-semibold"
                          disabled={isBusy}
                          onClick={start}
                          title={t("启动服务并等待就绪检测")}
                        >
                          <Icon name="play" size={14} />
                          <span>{t("启动")}</span>
                        </button>
                        <button
                          className="btn btn-ghost h-9 px-3! text-[13px] font-medium"
                          disabled={isBusy}
                          onClick={startFast}
                          title={t("快速启动（跳过就绪检查，直接拉起）")}
                        >
                          <Icon name="zap" size={14} className="text-[var(--amb)]" />
                          <span>{t("快速")}</span>
                        </button>
                      </>
                    )}
                  </div>

                  {/* 编译与打包控制组 */}
                  <div className="flex items-center gap-1.5 rounded-xl border border-[var(--line)] bg-[var(--bg1)] p-1.5 shadow-xs">
                    {compiling ? (
                      <button className="btn btn-soft-red h-9 px-3.5! text-[13px] font-semibold" onClick={cancelCompile}>
                        <span className="spinner" />
                        <span>
                          {t("取消编译")}
                          {activeCompileStart ? ` · ${formatElapsed(activeCompileStart, nowTick)}` : "…"}
                        </span>
                      </button>
                    ) : (
                      <>
                        <button
                          className="btn btn-soft-blu h-9 px-3.5! text-[13px] font-semibold"
                          disabled={isBusy}
                          onClick={compileQuick}
                          title={t("增量快速编译 (⌘B)")}
                        >
                          <Icon name="compile" size={14} />
                          <span>{t("快速编译")}</span>
                        </button>
                        <button
                          className="btn btn-ghost h-9 px-3! text-[13px] font-medium"
                          disabled={isBusy}
                          onClick={() => setShowPartial(true)}
                          title={t("指定模块部分编译")}
                        >
                          <Icon name="grid" size={14} />
                          <span className="hidden sm:inline">{t("部分")}</span>
                        </button>
                        <button
                          className="btn btn-ghost h-9 px-3! text-[13px] font-medium"
                          disabled={isBusy}
                          onClick={compileFull}
                          title={t("全量完整编译")}
                        >
                          <Icon name="boxes" size={14} />
                          <span className="hidden sm:inline">{t("全量")}</span>
                        </button>
                        {packaging ? (
                          <button className="btn btn-soft-red h-9 px-3.5! text-[13px] font-semibold" onClick={cancelCompile}>
                            <span className="spinner" />
                            <span>
                              {t("取消打包")}
                              {activeCompileStart ? ` · ${formatElapsed(activeCompileStart, nowTick)}` : "…"}
                            </span>
                          </button>
                        ) : (
                          <button
                            className="btn btn-ghost h-9 px-3! text-[13px] font-medium disabled:opacity-40"
                            disabled={isBusy || !current?.compile_package}
                            onClick={compilePackage}
                            title={
                              current?.compile_package
                                ? t("打包产物（compile.package）")
                                : t("未配置打包命令（compile.package）")
                            }
                          >
                            <Icon name="pkg" size={14} />
                            <span className="hidden sm:inline">{t("打包")}</span>
                          </button>
                        )}
                        <button
                          className="btn btn-ghost h-9 px-3! text-[13px] font-medium"
                          onClick={openOutputDir}
                          title={t("打开打包产物 / 安装包文件夹")}
                        >
                          <Icon name="folder" size={14} className="text-[var(--amb)]" />
                          <span className="hidden md:inline">{t("产物")}</span>
                        </button>
                        {actionCount > 0 && (
                          <div className="relative">
                            <button
                              type="button"
                              className="btn btn-ghost h-9 px-3! text-[13px] font-medium"
                              disabled={isBusy}
                              onClick={() => setShowActionsMenu((v) => !v)}
                              title={t("更多构建 / 生命周期 / 插件任务（由 AI 或 YAML 自由扩展）")}
                            >
                              <Icon name="terminal" size={14} className="text-[var(--vio)]" />
                              <span>{t("任务")}</span>
                              <span className="mono rounded-full bg-[var(--bg2)] px-1.5 text-[11px] text-[var(--dim)]">
                                {actionCount}
                              </span>
                              <Icon name="chev" size={12} className="text-[var(--dim)]" />
                            </button>
                            {showActionsMenu && (
                              <div
                                className="absolute right-0 top-full z-40 mt-1.5 max-h-80 w-72 overflow-y-auto rounded-xl border border-[var(--line)] bg-[var(--bg1)] p-1.5 shadow-xl"
                                onMouseLeave={() => setShowActionsMenu(false)}
                              >
                                {groupedActions.map(([groupName, items], idx) => (
                                  <div key={groupName} className={idx > 0 ? "mt-1.5 border-t border-[var(--line)] pt-1.5" : ""}>
                                    <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--dim)]">
                                      {groupName}
                                    </div>
                                    {items.map((actItem) => (
                                      <button
                                        key={actItem.name}
                                        type="button"
                                        className="flex w-full items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-[var(--bg2)]"
                                        onClick={() => runAction(actItem.name)}
                                        title={actItem.description || actItem.command}
                                      >
                                        <div className="min-w-0 flex-1">
                                          <div className="truncate text-xs font-medium text-[var(--txt)]">
                                            {actItem.label || actItem.name}
                                          </div>
                                          <div className="mono truncate text-[10px] text-[var(--dim)]">
                                            $ {actItem.command}
                                          </div>
                                        </div>
                                        <Icon name="play" size={11} className="flex-none text-[var(--blu)]" />
                                      </button>
                                    ))}
                                  </div>
                                ))}
                              </div>
                            )}
                          </div>
                        )}
                      </>
                    )}
                  </div>
                </div>
              </div>

              {message && (
                <div className="flex items-start gap-2 rounded-lg border border-[var(--red)] bg-[var(--red-soft)] px-3 py-2 text-xs text-[var(--red)]">
                  <Icon name="warn" size={14} className="mt-0.5 flex-none" />
                  <span className="min-w-0 break-all">{message}</span>
                </div>
              )}
            </div>

            {/* 主体工作区卡片：标签栏与日志/错误/配置面板融为一体，视觉绝对聚焦 */}
            <div className="flex min-h-0 flex-1 flex-col px-2 pb-2 sm:px-5 sm:pb-4">
              <div className="stage-card flex min-h-0 flex-1 flex-col overflow-hidden">
                <div className="flex flex-none items-center gap-1 border-b border-[var(--line)] bg-[var(--bg1)] px-2 sm:px-3">
                  {TABS.map(([id, label, icon]) => (
                    <button
                      key={id}
                      className={`flex items-center gap-1.5 border-b-2 px-3 py-2.5 text-xs transition-colors sm:px-3.5 sm:text-[13px] ${
                        tab === id
                          ? "border-[var(--blu)] font-semibold text-[var(--blu)]"
                          : "border-transparent text-[var(--mut)] hover:text-[var(--txt)]"
                      }`}
                      onClick={() => setTab(id)}
                    >
                      <Icon name={icon} size={14} />
                      {t(label)}
                    </button>
                  ))}
                  <span className="flex-1" />
                  <button
                    className="btn btn-ghost h-8 px-2.5! text-xs"
                    title={t("在文件管理器中打开当前服务的配置文件")}
                    onClick={openConfigFile}
                  >
                    <Icon name="config" size={13} />
                    <span className="hidden sm:inline">{t("打开配置文件")}</span>
                  </button>
                  <button className="btn btn-ghost h-8 px-2.5! text-xs" title={t("重新读取配置文件，无需重启")} onClick={reload}>
                    <Icon name="refresh" size={13} />
                    <span className="hidden sm:inline">{t("重载配置")}</span>
                  </button>
                </div>

                <div className="min-h-0 flex-1" key={key}>
                  {tab === "logs" ? (
                    <LogPanel
                      project={sel.project}
                      profile={sel.profile}
                      maxLines={settings.log_lines ?? 5000}
                      source={logSource}
                      onSourceChange={setLogSource}
                      currentPort={current?.port}
                      onRestart={restart}
                      buildResult={currentErrors}
                      onDismissBuildResult={() =>
                        setErrorsByProfile((prev) => {
                          if (!(key in prev)) return prev;
                          const next = { ...prev };
                          delete next[key];
                          return next;
                        })
                      }
                    />
                  ) : (
                    <ConfigPanel
                      project={sel.project}
                      profile={sel.profile}
                      current={current}
                      onRefresh={refresh}
                      onRunAction={runAction}
                      onOpenOutput={openOutputDir}
                    />
                  )}
                </div>
              </div>
            </div>
          </div>
        ) : (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 text-[var(--dim)]">
            {message ? (
              <>
                <Icon name="warn" size={28} className="text-[var(--red)]" />
                <div className="text-sm">{t("无法连接后端：{msg}", { msg: message })}</div>
                <p className="max-w-md text-center text-xs leading-5">
                  {t("请确认 LifeCycle 后端已启动（默认端口 39517），或运行 {cmd}。", { cmd: "cargo run -p lifecycle-http" })}
                </p>
              </>
            ) : (
              <>
                <span className="spinner !h-5 !w-5 text-[var(--blu)]" />
                <div className="text-sm">{t("加载中…")}</div>
              </>
            )}
          </div>
        )}
      </main>

      {showPartial && (
        <PartialModal
          project={sel.project}
          profile={sel.profile}
          onClose={() => setShowPartial(false)}
          onSubmit={compilePartial}
        />
      )}
      {showRegister && (
        <RegisterModal
          kind={registerKind}
          projects={projects}
          defaultProject={selectedProject || sel.project}
          onClose={() => setShowRegister(false)}
          onSaved={async (newProject, newProfile) => {
            setShowRegister(false);
            const data = await refresh();
            if (newProject) {
              setSelectedProject(newProject);
              setView("services");
            }
            if (newProject && newProfile) openDetail(newProject, newProfile);
          }}
        />
      )}
      {manageProject && (
        <ProjectManageModal
          project={manageProject}
          projects={projects}
          onClose={() => setManageProject(null)}
          onRenamed={(newName) => {
            if (selectedProject === manageProject) setSelectedProject(newName);
            if (sel.project === manageProject) setSel((s) => ({ ...s, project: newName }));
            setManageProject(newName);
            refresh();
          }}
          onRemoved={(removedName) => {
            if (selectedProject === removedName) setSelectedProject(null);
            if (sel.project === removedName) setSel({ project: null, profile: null });
            setManageProject(null);
            refresh();
          }}
          onAddService={() => {
            setSelectedProject(manageProject);
            setRegisterKind("service");
            setShowRegister(true);
          }}
          onRefresh={refresh}
        />
      )}
      <CommandPalette
        open={showCommandPalette}
        onClose={() => setShowCommandPalette(false)}
        projects={projects}
        currentProject={sel.project}
        currentProfile={sel.profile}
        onSelectService={(proj, prof) => openDetail(proj, prof)}
        onNavigate={(v) => {
          setView(v);
          if (v !== "services") setSelectedProject(null);
        }}
        onStart={start}
        onStop={stop}
        onRestart={restart}
        onCompile={compileQuick}
        onToggleTheme={() => {
          const isDark = document.documentElement.classList.contains("dark");
          adoptTheme(isDark ? "light" : "dark");
        }}
      />
      <ToastHost />
    </div>
  );
}