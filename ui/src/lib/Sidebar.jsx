import { useEffect, useMemo, useState } from "react";
import Icon from "./Icon.jsx";
import Logo from "./Logo.jsx";
import { persistTheme, setTheme, useTheme } from "./theme.js";
import { useI18n } from "./i18n.js";
import { liveUptimeMs, STATE_LABEL, shortUptime } from "./format.js";

const RAIL_NAV = [
  { id: "detail", label: "多服务驾驶舱", icon: "terminal", tone: "blu" },
  { id: "services", label: "服务列表", icon: "list", tone: "blu" },
  { id: "groups", label: "服务分组", icon: "group", tone: "vio" },
  { id: "mcp", label: "MCP 配置", icon: "plug", tone: "cyn" },
];

const THEME_ORDER = ["light", "dark", "system"];
const THEME_ICON = { light: "sun", dark: "moon", system: "monitor" };
const ENV_TONE = { dev: "blu", test: "amb", staging: "vio", prod: "grn" };

export default function Sidebar({
  projects = [],
  sel,
  splitSel = null,
  view,
  selectedProject,
  online,
  collapsed,
  onToggleCollapsed,
  onSelect,
  onSplitSelect,
  onSelectProject,
  onNavigate,
  onOpenCommandPalette,
  onOpenAddProject,
  onManageProject,
  onAddServiceToProject,
}) {
  const { t } = useI18n();
  const { mode } = useTheme();
  const [search, setSearch] = useState("");
  const [collapsedProjects, setCollapsedProjects] = useState(new Set());

  const running = useMemo(
    () => projects.reduce((n, p) => n + p.profiles.filter((s) => s.state === "running").length, 0),
    [projects]
  );
  const [nowTick, setNowTick] = useState(Date.now());
  useEffect(() => {
    if (running === 0) return undefined;
    const tm = setInterval(() => setNowTick(Date.now()), 5000);
    return () => clearInterval(tm);
  }, [running]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return projects
      .map((p) => ({
        ...p,
        profiles: p.profiles.filter(
          (s) =>
            !q ||
            `${p.project}/${s.profile}/${s.service ?? ""}/${s.env_name ?? ""}`.toLowerCase().includes(q)
        ),
      }))
      .filter((p) => p.profiles.length);
  }, [projects, search]);

  function cycleTheme() {
    const next = THEME_ORDER[(THEME_ORDER.indexOf(mode) + 1) % THEME_ORDER.length];
    setTheme(next);
    persistTheme().catch(() => {});
  }

  function toggleCollapse(projectName, e) {
    e?.stopPropagation();
    setCollapsedProjects((prev) => {
      const next = new Set(prev);
      if (next.has(projectName)) next.delete(projectName);
      else next.add(projectName);
      return next;
    });
  }

  function toggleExpandAll() {
    if (collapsedProjects.size === 0) {
      setCollapsedProjects(new Set(projects.map((p) => p.project)));
    } else {
      setCollapsedProjects(new Set());
    }
  }

  function handleProjectClick(projectName) {
    if (onSelectProject) onSelectProject(projectName);
    if (collapsedProjects.has(projectName)) {
      setCollapsedProjects((prev) => {
        const next = new Set(prev);
        next.delete(projectName);
        return next;
      });
    }
  }

  return (
    <div className="flex h-full shrink-0">
      {/* 最左 IDEA New UI 活动导轨（48px，纯矢量图标，零 emoji） */}
      <aside data-tip-pos="right" className="flex w-12 shrink-0 flex-col items-center border-r border-[var(--line)] bg-[var(--bg1)] py-2.5">
        <button
          type="button"
          className="relative mb-3 flex h-9 w-9 items-center justify-center rounded-lg transition-transform hover:scale-105"
          onClick={() => onNavigate("detail")}
          title={`LifeCycle · ${online ? t("后端在线") : t("后端离线")}`}
        >
          <Logo size={28} />
          <span
            className={`dot absolute -bottom-0.5 -right-0.5 border border-[var(--bg1)] ${
              online ? "dot-running" : "dot-crashed"
            }`}
          />
        </button>

        <nav className="flex flex-col items-center gap-1.5">
          {RAIL_NAV.map((n) => {
            const active = view === n.id && (n.id !== "services" || !selectedProject);
            return (
              <button
                key={n.id}
                type="button"
                title={t(n.label)}
                className={`relative flex h-9 w-9 items-center justify-center rounded-lg transition-colors ${
                  active
                    ? "bg-[var(--blu-soft)] text-[var(--blu)]"
                    : "text-[var(--dim)] hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                }`}
                onClick={() => {
                  if (n.id === "services" && onSelectProject) onSelectProject(null);
                  onNavigate(n.id);
                }}
              >
                {active && (
                  <span className="absolute -left-1.5 top-2 bottom-2 w-[3px] rounded-r bg-[var(--blu)]" />
                )}
                <Icon name={n.icon} size={18} />
              </button>
            );
          })}
        </nav>

        <div className="mt-auto flex flex-col items-center gap-1.5 pt-2">
          <button
            type="button"
            className={`flex h-9 w-9 items-center justify-center rounded-lg transition-colors ${
              !collapsed
                ? "bg-[var(--bg2)] text-[var(--txt)]"
                : "text-[var(--dim)] hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
            }`}
            title={collapsed ? t("展开服务树面板") : t("收起服务树面板")}
            onClick={onToggleCollapsed}
          >
            <Icon name="panelLeft" size={17} />
          </button>
          {onOpenCommandPalette && (
            <button
              type="button"
              className="flex h-9 w-9 items-center justify-center rounded-lg text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
              title={t("命令面板 (⌘K)")}
              onClick={onOpenCommandPalette}
            >
              <Icon name="search" size={17} />
            </button>
          )}
          <button
            type="button"
            className="flex h-9 w-9 items-center justify-center rounded-lg text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
            title={t("切换主题（亮 → 暗 → 跟随系统）")}
            onClick={cycleTheme}
          >
            <Icon name={THEME_ICON[mode]} size={17} />
          </button>
          <button
            type="button"
            className={`relative flex h-9 w-9 items-center justify-center rounded-lg transition-colors ${
              view === "settings"
                ? "bg-[var(--blu-soft)] text-[var(--blu)]"
                : "text-[var(--dim)] hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
            }`}
            title={t("全局设置")}
            onClick={() => onNavigate("settings")}
          >
            {view === "settings" && (
              <span className="absolute -left-1.5 top-2 bottom-2 w-[3px] rounded-r bg-[var(--blu)]" />
            )}
            <Icon name="settings" size={17} />
          </button>
        </div>
      </aside>

      {/* 可折叠服务资源树（Services Explorer，252px） */}
      {!collapsed && (
        <aside className="flex w-[252px] shrink-0 flex-col border-r border-[var(--line)] bg-[var(--bg1)]">
          {/* 顶栏：SERVICES + 导入 */}
          <div className="flex h-10 flex-none items-center justify-between border-b border-[var(--line)] px-3">
            <div className="flex items-center gap-1.5">
              <span className="text-[11px] font-bold uppercase tracking-wider text-[var(--mut)]">
                SERVICES
              </span>
              <span className="mono rounded-full bg-[var(--bg2)] px-1.5 py-px text-[10px] font-semibold text-[var(--dim)]">
                {projects.length}
              </span>
            </div>
            <div className="flex items-center gap-1">
              <button
                type="button"
                className="rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                title={collapsedProjects.size === 0 ? t("折叠全部项目") : t("展开全部项目")}
                onClick={toggleExpandAll}
              >
                <Icon name={collapsedProjects.size === 0 ? "filter" : "down"} size={12} />
              </button>
              <button
                type="button"
                className="flex items-center gap-1 rounded-md bg-[var(--blu-soft)] px-2 py-0.5 text-[11.5px] font-medium text-[var(--blu)] transition-colors hover:bg-[var(--acc-blu)] hover:text-white"
                title={t("添加项目（支持文件夹直接选择）")}
                onClick={onOpenAddProject}
              >
                <Icon name="folderPlus" size={12} />
                <span>{t("导入")}</span>
              </button>
            </div>
          </div>

          {/* 快捷搜索框 */}
          <div className="border-b border-[var(--line)]/60 p-2">
            <div className="relative">
              <Icon
                name="search"
                size={13}
                className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-[var(--dim)]"
              />
              <input
                className="input h-8 w-full bg-[var(--bg0)] pl-8! pr-7! text-xs"
                placeholder={t("过滤项目或服务…")}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
              />
              {search && (
                <button
                  type="button"
                  className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-0.5 text-[var(--dim)] hover:text-[var(--txt)]"
                  onClick={() => setSearch("")}
                  title={t("清空")}
                >
                  <Icon name="x" size={12} />
                </button>
              )}
            </div>
          </div>

          {/* 项目与子服务树 */}
          <div className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
            {filtered.map((p) => {
              const isCollapsed = collapsedProjects.has(p.project) && !search.trim();
              const isProjectActive = view === "services" && selectedProject === p.project;
              const projectRunning = p.profiles.filter((s) => s.state === "running").length;

              return (
                <div key={p.project} className="rounded-lg">
                  <div
                    className={`group relative flex h-9 cursor-pointer items-center justify-between rounded-lg px-2.5 transition-colors ${
                      isProjectActive
                        ? "bg-[var(--blu-soft)] text-[var(--blu)]"
                        : "text-[var(--txt)] hover:bg-[var(--bg2)]"
                    }`}
                    onClick={() => handleProjectClick(p.project)}
                    title={t("点击查看「{name}」的服务列表", { name: p.project })}
                  >
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <button
                        type="button"
                        className="flex h-4 w-4 flex-none items-center justify-center rounded text-[var(--dim)] hover:text-[var(--txt)]"
                        onClick={(e) => toggleCollapse(p.project, e)}
                        title={isCollapsed ? t("展开服务列表") : t("折叠服务列表")}
                      >
                        <Icon name={isCollapsed ? "right" : "chev"} size={12} />
                      </button>
                      <Icon
                        name={isCollapsed ? "folderClosed" : "folder"}
                        size={15}
                        className={
                          isProjectActive
                            ? "flex-none text-[var(--blu)]"
                            : "flex-none text-[var(--dim)] group-hover:text-[var(--txt)]"
                        }
                      />
                      <span className="truncate text-[13.5px] font-semibold tracking-tight">{p.project}</span>
                    </div>

                    <div className="ml-1.5 flex items-center gap-1">
                      <div className="flex items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100">
                        <button
                          type="button"
                          className="rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg3)] hover:text-[var(--blu)]"
                          onClick={(e) => {
                            e.stopPropagation();
                            onAddServiceToProject?.(p.project);
                          }}
                          title={t("为项目「{name}」添加服务/环境", { name: p.project })}
                        >
                          <Icon name="plus" size={12} />
                        </button>
                        <button
                          type="button"
                          className="rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg3)] hover:text-[var(--txt)]"
                          onClick={(e) => {
                            e.stopPropagation();
                            onManageProject?.(p.project);
                          }}
                          title={t("项目信息、路径与管理")}
                        >
                          <Icon name="settings" size={12} />
                        </button>
                      </div>

                      {projectRunning > 0 ? (
                        <span className="mono rounded-md bg-[var(--grn-soft)] px-1.5 py-0.5 text-[10px] font-semibold text-[var(--grn)]">
                          {projectRunning}
                        </span>
                      ) : (
                        <span className="mono text-[10.5px] text-[var(--dim)]">{p.profiles.length}</span>
                      )}
                    </div>
                  </div>

                  {!isCollapsed && (
                    <div className="ml-3.5 mt-0.5 space-y-0.5 border-l border-[var(--line)] pl-2">
                      {p.profiles.map((s) => {
                        const isPrimary =
                          view === "detail" && sel?.project === p.project && sel?.profile === s.profile;
                        const isSecondary =
                          view === "detail" &&
                          splitSel &&
                          splitSel.project === p.project &&
                          splitSel.profile === s.profile;
                        const svc = s.service || s.profile;
                        const env = s.env_name || s.profile;
                        const envTone = ENV_TONE[env] ?? "mut";
                        const displayName = svc === "default" && p.project ? p.project : svc;

                        return (
                          <div
                            key={s.profile}
                            className={`group/item relative flex h-9 cursor-pointer items-center gap-2 rounded-lg px-2.5 text-[13.5px] font-medium transition-colors ${
                              isPrimary
                                ? "bg-[var(--blu-soft)] text-[var(--txt)]"
                                : isSecondary
                                  ? "bg-[var(--bg2)] text-[var(--txt)]"
                                  : "text-[var(--mut)] hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                            }`}
                            onClick={() => onSelect(p.project, s.profile)}
                            title={t("在驾驶舱打开 {key}", { key: `${p.project}/${svc} (${env})` })}
                          >
                            <span className={`dot dot-${s.state} flex-none`} />
                            <span className="min-w-0 flex-1 truncate tracking-tight">{displayName}</span>

                            {env && (
                              <span
                                className={`mono flex-none rounded px-1.5 py-0.5 text-[10px] font-semibold uppercase leading-3 transition-opacity ${
                                  onSplitSelect ? "group-hover/item:opacity-0" : ""
                                }`}
                                style={{
                                  color: `var(--${envTone})`,
                                  backgroundColor: `color-mix(in oklab, var(--${envTone}) 14%, transparent)`,
                                }}
                              >
                                {env}
                              </span>
                            )}

                            <span
                              className={`mono flex-none text-[11px] text-[var(--dim)] transition-opacity ${
                                onSplitSelect ? "group-hover/item:opacity-0" : ""
                              }`}
                            >
                              {s.compiling ? (
                                <span className="spinner !h-3 !w-3 text-[var(--blu)]" />
                              ) : s.state === "running" && liveUptimeMs(s, nowTick) != null ? (
                                shortUptime(liveUptimeMs(s, nowTick)) || "0s"
                              ) : s.port ? (
                                `:${s.port}`
                              ) : s.state !== "idle" ? (
                                t(STATE_LABEL[s.state] ?? s.state)
                              ) : (
                                ""
                              )}
                            </span>

                            {/* 悬停操作：绝对定位叠在右侧，完全不改变文档流尺寸、零抖动 */}
                            {onSplitSelect && (
                              <button
                                type="button"
                                className="pointer-events-none absolute right-1.5 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center rounded-md bg-[var(--bg3)] text-[var(--mut)] opacity-0 transition-opacity hover:text-[var(--blu)] group-hover/item:pointer-events-auto group-hover/item:opacity-100"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  onSplitSelect(p.project, s.profile);
                                }}
                                title={t("在右侧分屏打开对照日志")}
                              >
                                <Icon name="columns" size={13} />
                              </button>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}

            {filtered.length === 0 && (
              <div className="p-4 text-center text-xs text-[var(--dim)]">
                {search.trim() ? t("没有匹配的项目或服务") : t("暂无项目，点击右上角「导入」注册工程")}
              </div>
            )}
          </div>
        </aside>
      )}
    </div>
  );
}
