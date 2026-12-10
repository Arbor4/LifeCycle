import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, BASE, notify, profilePath } from "./lib/api.js";
import { pushToast } from "./lib/toast.js";
import { adoptTheme } from "./lib/theme.js";
import { adoptLang, useI18n, t as tr } from "./lib/i18n.js";
import { formatDuration } from "./lib/format.js";
import Sidebar from "./lib/Sidebar.jsx";
import ServicePane from "./lib/ServicePane.jsx";
import PartialModal from "./lib/PartialModal.jsx";
import SettingsPanel from "./lib/SettingsPanel.jsx";
import ServicesView from "./lib/ServicesView.jsx";
import GroupsView from "./lib/GroupsView.jsx";
import McpView from "./lib/McpView.jsx";
import ToastHost from "./lib/ToastHost.jsx";
import TooltipHost from "./lib/TooltipHost.jsx";
import RegisterModal from "./lib/RegisterModal.jsx";
import { useMediaQuery } from "./lib/useMediaQuery.js";
import ProjectManageModal from "./lib/ProjectManageModal.jsx";
import CommandPalette from "./lib/CommandPalette.jsx";
import Icon from "./lib/Icon.jsx";

const TABS_KEY = "lifecycle-open-tabs";

function loadSavedTabs() {
  try {
    const raw = JSON.parse(localStorage.getItem(TABS_KEY));
    return Array.isArray(raw) ? raw.filter((x) => x?.project && x?.profile) : [];
  } catch {
    return [];
  }
}

export default function App() {
  const { t } = useI18n();
  const [projects, setProjects] = useState([]);
  const [openTabs, setOpenTabs] = useState(loadSavedTabs);
  const [sel, setSel] = useState({ project: null, profile: null });
  const [splitOpen, setSplitOpen] = useState(false);
  const [splitSel, setSplitSel] = useState(null);
  const [focusedPane, setFocusedPane] = useState("primary");
  const [paneTabs, setPaneTabs] = useState({});
  const [selectedProject, setSelectedProject] = useState(null);
  const [view, setView] = useState("detail");
  const [errorsByProfile, setErrorsByProfile] = useState({});
  const [messagesByProfile, setMessagesByProfile] = useState({});
  const [busy, setBusy] = useState({});
  const [busyStartedAt, setBusyStartedAt] = useState({});
  const [globalError, setGlobalError] = useState(null);
  const [partialTarget, setPartialTarget] = useState(null);
  const [showRegister, setShowRegister] = useState(false);
  const [mobileNav, setMobileNav] = useState(false);
  const isMobile = useMediaQuery("(max-width: 767px)");
  const isTablet = useMediaQuery("(max-width: 1023px)");
  const [registerKind, setRegisterKind] = useState("project");
  const [manageProject, setManageProject] = useState(null);
  const [settings, setSettings] = useState({ notifications: true, log_lines: 5000 });
  const [online, setOnline] = useState(false);
  const [mcpConn, setMcpConn] = useState({ total: 0, http: 0, stdio: 0 });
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

  useEffect(() => {
    if (isTablet) {
      setCollapsed(true);
      setSplitOpen(false);
    }
  }, [isTablet]);

  useEffect(() => {
    try {
      localStorage.setItem("lifecycle-sidebar-collapsed", collapsed ? "1" : "0");
    } catch {
      // ignore
    }
  }, [collapsed]);

  useEffect(() => {
    try {
      localStorage.setItem(TABS_KEY, JSON.stringify(openTabs));
    } catch {
      // ignore
    }
  }, [openTabs]);

  const prevStates = useRef({});
  const selRef = useRef(sel);
  selRef.current = sel;
  const settingsRef = useRef(settings);
  settingsRef.current = settings;

  const allServices = useMemo(
    () =>
      projects.flatMap((p) =>
        p.profiles.map((s) => ({ ...s, project: p.project, key: `${p.project}/${s.profile}` }))
      ),
    [projects]
  );

  const findStatus = useCallback(
    (project, profile) =>
      projects.find((p) => p.project === project)?.profiles.find((s) => s.profile === profile) ?? null,
    [projects]
  );

  const findProjectProfiles = useCallback(
    (project) => projects.find((p) => p.project === project)?.profiles ?? [],
    [projects]
  );

  // 同步 openTabs / sel / splitSel，防止项目移除或首次加载为空
  useEffect(() => {
    if (!allServices.length) return;
    const validSet = new Set(allServices.map((s) => s.key));

    setOpenTabs((prev) => {
      const kept = prev.filter((tb) => validSet.has(`${tb.project}/${tb.profile}`));
      if (kept.length > 0) return kept;
      const preferred = allServices.find((s) => s.state === "running") ?? allServices[0];
      return preferred ? [{ project: preferred.project, profile: preferred.profile }] : [];
    });

    if (!sel.project || !validSet.has(`${sel.project}/${sel.profile}`)) {
      const preferred = allServices.find((s) => s.state === "running") ?? allServices[0];
      if (preferred) setSel({ project: preferred.project, profile: preferred.profile });
    }

    if (splitSel && !validSet.has(`${splitSel.project}/${splitSel.profile}`)) {
      setSplitSel(null);
      setSplitOpen(false);
    }
  }, [allServices, sel.project, sel.profile, splitSel]);

  const openDetail = useCallback((project, profile, source = null) => {
    if (!project || !profile) return;
    setOpenTabs((prev) => {
      if (prev.some((tb) => tb.project === project && tb.profile === profile)) return prev;
      return [...prev, { project, profile }];
    });
    setSel({ project, profile });
    setFocusedPane("primary");
    setView("detail");
    if (source) {
      setPaneTabs((prev) => ({ ...prev, [`${project}/${profile}`]: source }));
    }
  }, []);

  const openInSplit = useCallback((project, profile) => {
    if (!project || !profile) return;
    setSplitSel({ project, profile });
    setSplitOpen(true);
    setFocusedPane("secondary");
    setView("detail");
  }, []);

  const closeTab = useCallback(
    (project, profile, e) => {
      e?.stopPropagation();
      setOpenTabs((prev) => {
        const next = prev.filter((tb) => !(tb.project === project && tb.profile === profile));
        if (selRef.current.project === project && selRef.current.profile === profile) {
          const fallback = next[next.length - 1] ?? null;
          setSel(fallback ?? { project: null, profile: null });
          if (!fallback) setView("services");
        }
        return next;
      });
    },
    []
  );

  const toggleSplit = useCallback(() => {
    if (splitOpen) {
      setSplitOpen(false);
      setFocusedPane("primary");
      return;
    }
    const existingValid =
      splitSel && allServices.some((s) => s.project === splitSel.project && s.profile === splitSel.profile);
    if (!existingValid) {
      const sibling =
        allServices.find((s) => s.project === sel.project && s.profile !== sel.profile) ??
        allServices.find((s) => !(s.project === sel.project && s.profile === sel.profile)) ??
        allServices[0];
      if (sibling) {
        setSplitSel({ project: sibling.project, profile: sibling.profile });
      }
    }
    setSplitOpen(true);
  }, [splitOpen, splitSel, allServices, sel.project, sel.profile]);

  const refresh = useCallback(async () => {
    const data = await api("/api/projects");
    setProjects(data);
    setOnline(true);
    setGlobalError(null);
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
          break;
        } catch (e) {
          if (!alive) return;
          setGlobalError(e.message);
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
      api("/api/mcp/connections")
        .then((c) => {
          if (alive && c) setMcpConn(c);
        })
        .catch(() => {});
    })();

    const es = new EventSource(`${BASE}/api/events`);
    es.addEventListener("status", (e) => {
      const next = JSON.parse(e.data);
      detectChanges(next);
      setProjects(next);
      setOnline(true);
      setGlobalError(null);
    });
    es.onerror = () => setOnline(false);

    const mcpTimer = setInterval(() => {
      api("/api/mcp/connections")
        .then((c) => {
          if (alive && c) setMcpConn(c);
        })
        .catch(() => {});
    }, 10000);

    return () => {
      alive = false;
      es.close();
      clearInterval(mcpTimer);
    };
  }, [refresh, detectChanges]);

  const postFor = useCallback(
    (project, profile, suffix, body) =>
      api(profilePath(project, profile, suffix), { method: "POST", body: JSON.stringify(body ?? {}) }),
    []
  );

  const actFor = useCallback(
    async (project, profile, name, fn) => {
      if (!project || !profile) return;
      const k = `${project}/${profile}`;
      setBusy((b) => ({ ...b, [k]: name }));
      if (name === "compile" || name === "package") {
        setBusyStartedAt((m) => ({ ...m, [k]: Date.now() }));
        setPaneTabs((prev) => ({ ...prev, [k]: "build" }));
        setErrorsByProfile((prev) => {
          if (!(k in prev)) return prev;
          const next = { ...prev };
          delete next[k];
          return next;
        });
      } else if (name === "start" || name === "restart") {
        setPaneTabs((prev) => ({ ...prev, [k]: "run" }));
      }
      setMessagesByProfile((prev) => {
        if (!(k in prev)) return prev;
        const next = { ...prev };
        delete next[k];
        return next;
      });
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
        setMessagesByProfile((prev) => ({ ...prev, [k]: e.message }));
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

  const startFor = useCallback(
    (p, pr) => actFor(p, pr, "start", () => postFor(p, pr, "/start", { wait: true })),
    [actFor, postFor]
  );
  const startFastFor = useCallback(
    (p, pr) => actFor(p, pr, "start", () => postFor(p, pr, "/start", { wait: false })),
    [actFor, postFor]
  );
  const stopFor = useCallback(
    (p, pr) => actFor(p, pr, "stop", () => postFor(p, pr, "/stop")),
    [actFor, postFor]
  );
  const restartFor = useCallback(
    (p, pr) => actFor(p, pr, "restart", () => postFor(p, pr, "/restart", { wait: true })),
    [actFor, postFor]
  );
  const compileQuickFor = useCallback(
    (p, pr) => actFor(p, pr, "compile", () => postFor(p, pr, "/compile", { kind: "quick" })),
    [actFor, postFor]
  );
  const compileFullFor = useCallback(
    (p, pr) => actFor(p, pr, "compile", () => postFor(p, pr, "/compile", { kind: "full" })),
    [actFor, postFor]
  );
  const compilePackageFor = useCallback(
    (p, pr) => actFor(p, pr, "package", () => postFor(p, pr, "/compile", { kind: "package" })),
    [actFor, postFor]
  );
  const compilePartialFor = useCallback(
    (p, pr, targets) => {
      setPartialTarget(null);
      actFor(p, pr, "compile", () => postFor(p, pr, "/compile", { kind: "partial", targets }));
    },
    [actFor, postFor]
  );
  const runActionFor = useCallback(
    (p, pr, actionKey) =>
      actFor(p, pr, "compile", () => postFor(p, pr, `/actions/${encodeURIComponent(actionKey)}`, {})),
    [actFor, postFor]
  );
  const cancelCompileFor = useCallback(
    (p, pr) =>
      postFor(p, pr, "/compile/cancel").catch((e) =>
        setMessagesByProfile((prev) => ({ ...prev, [`${p}/${pr}`]: e.message }))
      ),
    [postFor]
  );

  const openOutputFor = useCallback(
    async (p, pr) => {
      try {
        const r = await postFor(p, pr, "/open-output", {});
        pushToast(t("已打开产物目录：{path}", { path: r.path ?? "" }), { kind: "success", duration: 2500 });
      } catch (e) {
        pushToast(e.message, { kind: "error" });
      }
    },
    [postFor, t]
  );

  const openConfigFor = useCallback(
    async (p, pr) => {
      try {
        const r = await postFor(p, pr, "/open-config", {});
        pushToast(t("已定位配置文件：{path}", { path: r.path ?? "" }), { kind: "success", duration: 2500 });
      } catch (e) {
        pushToast(e.message, { kind: "error" });
      }
    },
    [postFor, t]
  );

  const reloadProject = useCallback(
    async (p) => {
      try {
        await api(`/api/projects/${encodeURIComponent(p)}/reload`, { method: "POST" });
        pushToast(t("配置已重载"), { kind: "success" });
        await refresh();
      } catch (e) {
        pushToast(e.message, { kind: "error" });
      }
    },
    [refresh, t]
  );

  // 当前焦点服务（用于快捷键 ⌘R / ⌘B 与命令面板）
  const activeTarget = focusedPane === "secondary" && splitOpen && splitSel ? splitSel : sel;
  const activeStatus = activeTarget?.project ? findStatus(activeTarget.project, activeTarget.profile) : null;
  const activeKey = activeTarget?.project ? `${activeTarget.project}/${activeTarget.profile}` : null;
  const activeBusy = activeKey ? !!busy[activeKey] || !!activeStatus?.compiling : false;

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
        if (activeTarget?.project && activeTarget?.profile) {
          restartFor(activeTarget.project, activeTarget.profile);
        }
      } else if (isCmd && e.key.toLowerCase() === "b") {
        e.preventDefault();
        if (activeTarget?.project && activeTarget?.profile && !activeBusy) {
          compileQuickFor(activeTarget.project, activeTarget.profile);
        }
      }
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [activeTarget, activeBusy, restartFor, compileQuickFor]);

  const runningCount = useMemo(
    () => allServices.filter((s) => s.state === "running" || s.state === "starting").length,
    [allServices]
  );
  const compilingCount = useMemo(
    () => allServices.filter((s) => !!s.compiling).length,
    [allServices]
  );

  const primaryKey = sel.project && sel.profile ? `${sel.project}/${sel.profile}` : null;
  const primaryStatus = primaryKey ? findStatus(sel.project, sel.profile) : null;
  const secondaryKey = splitSel?.project && splitSel?.profile ? `${splitSel.project}/${splitSel.profile}` : null;
  const secondaryStatus = secondaryKey ? findStatus(splitSel.project, splitSel.profile) : null;

  return (
    <div className="flex h-full flex-col bg-[var(--bg0)]">
      <div className="flex min-h-0 flex-1">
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
            splitSel={splitOpen ? splitSel : null}
            view={view}
            selectedProject={selectedProject}
            online={online}
            collapsed={isMobile ? false : collapsed}
            onToggleCollapsed={isMobile ? () => setMobileNav(false) : () => setCollapsed((c) => !c)}
            onSelect={(p, pr, src) => {
              openDetail(p, pr, src);
              if (isMobile) setMobileNav(false);
            }}
            onSplitSelect={(p, pr) => {
              openInSplit(p, pr);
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
            onOpenCommandPalette={() => setShowCommandPalette(true)}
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
                className="flex h-8 w-8 flex-none items-center justify-center rounded-lg text-[var(--mut)] hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                onClick={() => setMobileNav(true)}
                title={t("打开导航")}
              >
                <Icon name="menu" size={16} />
              </button>
              <span className="min-w-0 flex-1 truncate text-sm font-semibold tracking-tight text-[var(--txt)]">
                {view === "detail" && primaryStatus
                  ? `${sel.project} / ${primaryStatus.service || primaryStatus.profile}`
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
                className="flex h-8 w-8 flex-none items-center justify-center rounded-lg text-[var(--mut)] hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                onClick={() => setShowCommandPalette(true)}
                title={t("命令面板 (⌘K)")}
              >
                <Icon name="search" size={15} />
              </button>
              <span className={`dot flex-none ${online ? "dot-running" : "dot-crashed"}`} />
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
          ) : primaryStatus ? (
            <div className="flex min-h-0 flex-1 flex-col bg-[var(--bg0)]">
              {/* 顶部多服务标签页栏（IDEA Multi-Tab + 双屏对照开关） */}
              <div className="flex h-10 flex-none items-stretch border-b border-[var(--line)] bg-[var(--bg1)]">
                <div className="flex min-w-0 flex-1 items-stretch overflow-x-auto">
                  {openTabs.map((tb) => {
                    const st = findStatus(tb.project, tb.profile);
                    const active = sel.project === tb.project && sel.profile === tb.profile;
                    const svc = st?.service || tb.profile;
                    const env = st?.env_name || "";
                    return (
                      <div
                        key={`${tb.project}/${tb.profile}`}
                        className={`group flex shrink-0 cursor-pointer items-center gap-2 border-r border-[var(--line)]/70 border-b-2 px-3 text-xs transition-colors ${
                          active
                            ? "border-b-[var(--blu)] bg-[var(--bg0)] font-semibold text-[var(--txt)]"
                            : "border-b-transparent bg-transparent text-[var(--mut)] hover:bg-[var(--bg2)]/70 hover:text-[var(--txt)]"
                        }`}
                        onClick={() => {
                          setSel({ project: tb.project, profile: tb.profile });
                          setFocusedPane("primary");
                        }}
                        title={`${tb.project} / ${svc}${env ? ` (${env})` : ""}`}
                      >
                        {st?.compiling ? (
                          <span className="spinner !h-3 !w-3 text-[var(--blu)]" />
                        ) : (
                          <span className={`dot dot-${st?.state ?? "idle"} flex-none`} />
                        )}
                        <span className="max-w-[180px] truncate">
                          <span className="text-[var(--dim)] font-normal">{tb.project} / </span>
                          {svc}
                        </span>
                        {env && env !== "default" && (
                          <span className="mono rounded bg-[var(--bg2)] px-1 py-px text-[10px] uppercase text-[var(--dim)]">
                            {env}
                          </span>
                        )}
                        {openTabs.length > 1 && (
                          <button
                            type="button"
                            className={`ml-0.5 flex h-4 w-4 items-center justify-center rounded text-[var(--dim)] transition-opacity hover:bg-[var(--bg3)] hover:text-[var(--txt)] ${
                              active ? "opacity-75 hover:opacity-100" : "opacity-0 group-hover:opacity-100"
                            }`}
                            onClick={(e) => closeTab(tb.project, tb.profile, e)}
                            title={t("关闭标签页")}
                          >
                            <Icon name="x" size={11} />
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>

                {/* 右侧：双屏对照日志切换 + 添加服务 */}
                <div className="flex flex-none items-center gap-1.5 border-l border-[var(--line)] px-2">
                  {allServices.length > 1 && !isTablet && (
                    <button
                      type="button"
                      className={`flex h-7 items-center gap-1.5 rounded-md border px-2.5 text-xs font-medium transition-colors ${
                        splitOpen
                          ? "border-[var(--blu)]/50 bg-[var(--blu-soft)] text-[var(--blu)]"
                          : "border-[var(--line)] bg-[var(--bg2)] text-[var(--mut)] hover:border-[var(--line3)] hover:text-[var(--txt)]"
                      }`}
                      onClick={toggleSplit}
                      title={splitOpen ? t("退出双屏对照模式") : t("开启左右双屏同时查看两个服务日志")}
                    >
                      <Icon name="columns" size={13} />
                      <span>{t("双屏对照")}</span>
                    </button>
                  )}
                </div>
              </div>

              {/* 驾驶舱主画布：单屏或左右双屏独立 ServicePane */}
              <div className="flex min-h-0 flex-1 divide-x divide-[var(--line)]">
                <ServicePane
                  key={`primary:${primaryKey}`}
                  project={sel.project}
                  profile={sel.profile}
                  status={primaryStatus}
                  projectProfiles={findProjectProfiles(sel.project)}
                  allServices={allServices}
                  maxLines={settings.log_lines ?? 5000}
                  paneTab={paneTabs[primaryKey] ?? "run"}
                  onPaneTabChange={(nextTab) =>
                    setPaneTabs((prev) => ({ ...prev, [primaryKey]: nextTab }))
                  }
                  busyKind={busy[primaryKey] ?? null}
                  busyStartedAt={busyStartedAt[primaryKey] ?? null}
                  buildResult={errorsByProfile[primaryKey] ?? null}
                  onDismissBuildResult={() =>
                    setErrorsByProfile((prev) => {
                      const next = { ...prev };
                      delete next[primaryKey];
                      return next;
                    })
                  }
                  errorMessage={messagesByProfile[primaryKey] ?? null}
                  focused={focusedPane === "primary"}
                  isSplit={splitOpen && !!secondaryStatus}
                  onFocus={() => setFocusedPane("primary")}
                  onSwitchService={(p, pr) => openDetail(p, pr)}
                  onAddProfile={(p) => {
                    setSelectedProject(p);
                    setRegisterKind("service");
                    setShowRegister(true);
                  }}
                  onRefresh={refresh}
                  onStart={() => startFor(sel.project, sel.profile)}
                  onStartFast={() => startFastFor(sel.project, sel.profile)}
                  onStop={() => stopFor(sel.project, sel.profile)}
                  onRestart={() => restartFor(sel.project, sel.profile)}
                  onCompileQuick={() => compileQuickFor(sel.project, sel.profile)}
                  onOpenPartial={() => setPartialTarget({ project: sel.project, profile: sel.profile })}
                  onCompileFull={() => compileFullFor(sel.project, sel.profile)}
                  onCompilePackage={() => compilePackageFor(sel.project, sel.profile)}
                  onCancelCompile={() => cancelCompileFor(sel.project, sel.profile)}
                  onRunAction={(actKey) => runActionFor(sel.project, sel.profile, actKey)}
                  onOpenOutput={() => openOutputFor(sel.project, sel.profile)}
                  onOpenConfig={() => openConfigFor(sel.project, sel.profile)}
                  onReload={() => reloadProject(sel.project)}
                />

                {splitOpen && secondaryStatus && splitSel && (
                  <ServicePane
                    key={`secondary:${secondaryKey}`}
                    project={splitSel.project}
                    profile={splitSel.profile}
                    status={secondaryStatus}
                    projectProfiles={findProjectProfiles(splitSel.project)}
                    allServices={allServices}
                    maxLines={settings.log_lines ?? 5000}
                    paneTab={paneTabs[secondaryKey] ?? "run"}
                    onPaneTabChange={(nextTab) =>
                      setPaneTabs((prev) => ({ ...prev, [secondaryKey]: nextTab }))
                    }
                    busyKind={busy[secondaryKey] ?? null}
                    busyStartedAt={busyStartedAt[secondaryKey] ?? null}
                    buildResult={errorsByProfile[secondaryKey] ?? null}
                    onDismissBuildResult={() =>
                      setErrorsByProfile((prev) => {
                        const next = { ...prev };
                        delete next[secondaryKey];
                        return next;
                      })
                    }
                    errorMessage={messagesByProfile[secondaryKey] ?? null}
                    focused={focusedPane === "secondary"}
                    isSplit
                    isSecondary
                    onFocus={() => setFocusedPane("secondary")}
                    onClosePane={() => {
                      setSplitOpen(false);
                      setFocusedPane("primary");
                    }}
                    onSwitchService={(p, pr) => setSplitSel({ project: p, profile: pr })}
                    onAddProfile={(p) => {
                      setSelectedProject(p);
                      setRegisterKind("service");
                      setShowRegister(true);
                    }}
                    onRefresh={refresh}
                    onStart={() => startFor(splitSel.project, splitSel.profile)}
                    onStartFast={() => startFastFor(splitSel.project, splitSel.profile)}
                    onStop={() => stopFor(splitSel.project, splitSel.profile)}
                    onRestart={() => restartFor(splitSel.project, splitSel.profile)}
                    onCompileQuick={() => compileQuickFor(splitSel.project, splitSel.profile)}
                    onOpenPartial={() => setPartialTarget({ project: splitSel.project, profile: splitSel.profile })}
                    onCompileFull={() => compileFullFor(splitSel.project, splitSel.profile)}
                    onCompilePackage={() => compilePackageFor(splitSel.project, splitSel.profile)}
                    onCancelCompile={() => cancelCompileFor(splitSel.project, splitSel.profile)}
                    onRunAction={(actKey) => runActionFor(splitSel.project, splitSel.profile, actKey)}
                    onOpenOutput={() => openOutputFor(splitSel.project, splitSel.profile)}
                    onOpenConfig={() => openConfigFor(splitSel.project, splitSel.profile)}
                    onReload={() => reloadProject(splitSel.project)}
                  />
                )}
              </div>
            </div>
          ) : (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-[var(--dim)]">
              {globalError ? (
                <>
                  <Icon name="warn" size={28} className="text-[var(--red)]" />
                  <div className="text-sm text-[var(--txt)]">{t("无法连接后端：{msg}", { msg: globalError })}</div>
                  <p className="max-w-md text-center text-xs leading-5">
                    {t("请确认 LifeCycle 后端已启动（默认端口 39517），或运行 {cmd}。", {
                      cmd: "cargo run -p lifecycle-http",
                    })}
                  </p>
                </>
              ) : online ? (
                <>
                  <Icon name="folderPlus" size={32} className="text-[var(--blu)] opacity-75" />
                  <div className="text-sm font-medium text-[var(--txt)]">{t("还没有导入任何项目")}</div>
                  <p className="max-w-sm text-center text-xs leading-5">
                    {t("点击左侧「导入」按钮或下方按钮添加本地项目，即可在多服务驾驶舱中一键启停、编译与查看日志。")}
                  </p>
                  <button
                    type="button"
                    className="btn btn-primary mt-1"
                    onClick={() => {
                      setRegisterKind("project");
                      setShowRegister(true);
                    }}
                  >
                    <Icon name="plus" size={14} />
                    {t("导入第一个项目")}
                  </button>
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
      </div>

      {/* 底部 IDE 常驻状态栏（纯矢量图标，零 emoji） */}
      <footer className="flex h-7 flex-none items-center gap-4 border-t border-[var(--line)] bg-[var(--bg1)] px-3 text-[11.5px] text-[var(--mut)]">
        <span className="inline-flex items-center gap-1.5">
          <span className={`dot ${online ? "dot-running" : "dot-crashed"}`} />
          <span className="mono">{online ? t("在线 :39517") : t("离线")}</span>
        </span>

        <button
          type="button"
          className="inline-flex items-center gap-1.5 transition-colors hover:text-[var(--txt)]"
          onClick={() => setView("services")}
          title={t("查看全部服务列表")}
        >
          <Icon name="server" size={12} className="text-[var(--grn)]" />
          <span className="mono">
            {t("运行中 {r}/{total}", { r: runningCount, total: allServices.length })}
          </span>
        </button>

        {compilingCount > 0 && (
          <span className="inline-flex items-center gap-1.5 text-[var(--blu)]">
            <span className="spinner !h-3 !w-3" />
            <span className="mono">{t("{n} 项构建中", { n: compilingCount })}</span>
          </span>
        )}

        <button
          type="button"
          className="hidden items-center gap-1.5 transition-colors hover:text-[var(--txt)] sm:inline-flex"
          onClick={() => setView("mcp")}
          title={t("打开 MCP Server 配置与调用记录")}
        >
          <Icon name="plug" size={12} className="text-[var(--cyn)]" />
          <span className="mono">
            MCP: {mcpConn.total} {t("连接")}
          </span>
        </button>

        <span className="flex-1" />

        {activeStatus?.last_build && (
          <span className="mono hidden items-center gap-1.5 md:inline-flex">
            <Icon
              name={activeStatus.last_build.success ? "check" : "x"}
              size={12}
              className={activeStatus.last_build.success ? "text-[var(--grn)]" : "text-[var(--red)]"}
            />
            <span className="text-[var(--dim)]">
              {activeStatus.service || activeStatus.profile} · {activeStatus.last_build.kind}{" "}
              {formatDuration(activeStatus.last_build.duration_ms)}
            </span>
          </span>
        )}

        <button
          type="button"
          className="mono hidden items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)] sm:inline-flex"
          onClick={() => setShowCommandPalette(true)}
          title={t("打开命令面板 (⌘K)")}
        >
          <Icon name="search" size={11} />
          <span>⌘K</span>
        </button>

        <span className="mono hidden text-[11px] text-[var(--dim)] lg:inline">LifeCycle v0.2.0</span>
      </footer>

      {partialTarget && (
        <PartialModal
          project={partialTarget.project}
          profile={partialTarget.profile}
          onClose={() => setPartialTarget(null)}
          onSubmit={(targets) => compilePartialFor(partialTarget.project, partialTarget.profile, targets)}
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
            await refresh();
            if (newProject && newProfile) {
              openDetail(newProject, newProfile);
            } else if (newProject) {
              setSelectedProject(newProject);
              setView("services");
            }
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
            setOpenTabs((prev) => prev.map((tb) => (tb.project === manageProject ? { ...tb, project: newName } : tb)));
            setManageProject(newName);
            refresh();
          }}
          onRemoved={(removedName) => {
            if (selectedProject === removedName) setSelectedProject(null);
            if (sel.project === removedName) setSel({ project: null, profile: null });
            if (splitSel?.project === removedName) {
              setSplitSel(null);
              setSplitOpen(false);
            }
            setOpenTabs((prev) => prev.filter((tb) => tb.project !== removedName));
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
        currentProject={activeTarget?.project}
        currentProfile={activeTarget?.profile}
        onSelectService={(proj, prof) => openDetail(proj, prof)}
        onNavigate={(v) => {
          setView(v);
          if (v !== "services") setSelectedProject(null);
        }}
        onStart={() => activeTarget?.project && startFor(activeTarget.project, activeTarget.profile)}
        onStop={() => activeTarget?.project && stopFor(activeTarget.project, activeTarget.profile)}
        onRestart={() => activeTarget?.project && restartFor(activeTarget.project, activeTarget.profile)}
        onCompile={() => activeTarget?.project && compileQuickFor(activeTarget.project, activeTarget.profile)}
        onToggleTheme={() => {
          const isDark = document.documentElement.classList.contains("dark");
          adoptTheme(isDark ? "light" : "dark");
        }}
      />
      <ToastHost />
      <TooltipHost />
    </div>
  );
}
