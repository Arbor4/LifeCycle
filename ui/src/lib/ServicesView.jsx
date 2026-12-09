import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { api, profilePath } from "./api.js";
import { pushToast } from "./toast.js";
import { copyText } from "./clipboard.js";
import { formatDuration, liveUptimeMs, STATE_LABEL, uptime } from "./format.js";
import { useI18n } from "./i18n.js";
import Icon from "./Icon.jsx";
import Checkbox from "./Checkbox.jsx";
import Modal from "./Modal.jsx";
import RegisterModal from "./RegisterModal.jsx";

const VIEW_KEY = "lifecycle-services-view";
const STATE_ORDER = { running: 0, starting: 1, stopping: 2, crashed: 3, idle: 4 };
const ENV_TONE = { dev: "blu", test: "amb", staging: "vio", prod: "grn" };

function loadView() {
  try {
    return JSON.parse(localStorage.getItem(VIEW_KEY)) ?? {};
  } catch {
    return {};
  }
}

export default function ServicesView({
  projects,
  selectedProject,
  onSelectProject,
  onOpenAdd,
  onManageProject,
  onOpen,
}) {
  const { t } = useI18n();
  const saved = useRef(loadView()).current;
  const [q, setQ] = useState(saved.q ?? "");
  const [statusFilter, setStatusFilter] = useState(saved.statusFilter ?? "all");
  const [sort, setSort] = useState(saved.sort ?? { key: "name", dir: "asc" });
  const [selected, setSelected] = useState(new Set());
  const [busy, setBusy] = useState({});
  const [confirming, setConfirming] = useState(null);
  const [showRegister, setShowRegister] = useState(false);
  const [now, setNow] = useState(Date.now());
  const searchRef = useRef(null);

  const openAddModal = onOpenAdd || (() => setShowRegister(true));

  useEffect(() => {
    const tm = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(tm);
  }, []);

  useEffect(() => {
    localStorage.setItem(VIEW_KEY, JSON.stringify({ q, statusFilter, sort }));
  }, [q, statusFilter, sort]);

  useEffect(() => {
    if (!confirming) return;
    const tm = setTimeout(() => setConfirming(null), 3000);
    return () => clearTimeout(tm);
  }, [confirming]);

  useEffect(() => {
    const onKey = (e) => {
      const tag = document.activeElement?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.key === "/") {
        e.preventDefault();
        searchRef.current?.focus();
      } else if (e.key === "n") {
        e.preventDefault();
        openAddModal();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [openAddModal]);

  const targetProjects = useMemo(() => {
    if (selectedProject) {
      const found = projects.filter((p) => p.project === selectedProject);
      return found.length ? found : projects;
    }
    return projects;
  }, [projects, selectedProject]);

  const currentProj = useMemo(
    () => (selectedProject ? projects.find((p) => p.project === selectedProject) ?? null : null),
    [projects, selectedProject]
  );
  const currentProjDir = currentProj?.root
    ? String(currentProj.root)
    : currentProj?.path
      ? String(currentProj.path)
          .replace(/\/\.lifecycle\/project\.ya?ml$/, "")
          .replace(/\/lifecycle\.toml$/, "")
      : "";

  async function copyProjPath(path) {
    if (!path) return;
    if (await copyText(path)) {
      pushToast(t("已复制项目路径"), { kind: "success" });
    }
  }

  async function revealProjPath(path) {
    if (!path) return;
    try {
      await api("/api/reveal-path", { method: "POST", body: JSON.stringify({ path }) });
      pushToast(t("已在文件管理器中定位"), { kind: "success" });
    } catch (e) {
      pushToast(e.message, { kind: "error" });
    }
  }

  const rows = useMemo(
    () =>
      targetProjects.flatMap((p) =>
        p.profiles.map((s) => ({ ...s, project: p.project, key: `${p.project}/${s.profile}` }))
      ),
    [targetProjects]
  );

  const filtered = useMemo(() => {
    const needle = q.trim().toLowerCase();
    const out = rows.filter((r) => {
      if (statusFilter !== "all" && r.state !== statusFilter) return false;
      if (needle) {
        const hay = `${r.key} ${r.service ?? ""} ${r.env_name ?? ""}`.toLowerCase();
        if (!hay.includes(needle)) return false;
      }
      return true;
    });
    const dir = sort.dir === "asc" ? 1 : -1;
    return out.sort((a, b) => {
      let d = 0;
      if (sort.key === "name") d = a.key.localeCompare(b.key);
      else if (sort.key === "state") d = (STATE_ORDER[a.state] ?? 9) - (STATE_ORDER[b.state] ?? 9);
      else if (sort.key === "uptime") d = (liveUptimeMs(a, now) ?? -1) - (liveUptimeMs(b, now) ?? -1);
      else if (sort.key === "build") d = (a.last_build?.finished_at_ms ?? 0) - (b.last_build?.finished_at_ms ?? 0);
      else if (sort.key === "port") d = (a.port ?? 0) - (b.port ?? 0);
      return d * dir || a.key.localeCompare(b.key);
    });
  }, [rows, q, statusFilter, sort]);

  const stats = useMemo(
    () => ({
      running: rows.filter((r) => r.state === "running").length,
      starting: rows.filter((r) => r.state === "starting" || r.state === "stopping").length,
      crashed: rows.filter((r) => r.state === "crashed").length,
      idle: rows.filter((r) => r.state === "idle").length,
      buildFail: rows.filter((r) => r.last_build && !r.last_build.success).length,
    }),
    [rows]
  );

  const allChecked = filtered.length > 0 && filtered.every((r) => selected.has(r.key));
  const someChecked = filtered.some((r) => selected.has(r.key));

  function toggle(key) {
    setSelected((prev) => {
      const next = new Set(prev);
      next.has(key) ? next.delete(key) : next.add(key);
      return next;
    });
  }
  function toggleAll() {
    setSelected(allChecked ? new Set() : new Set(filtered.map((r) => r.key)));
  }
  function sortBy(key) {
    setSort((s) => ({ key, dir: s.key === key && s.dir === "asc" ? "desc" : "asc" }));
  }

  async function act(key, fn, okMsg) {
    setBusy((b) => ({ ...b, [key]: true }));
    try {
      await fn();
      if (okMsg) pushToast(okMsg, { kind: "success" });
    } catch (e) {
      pushToast(`${key}: ${e.message}`, { kind: "error" });
    } finally {
      setBusy((b) => {
        const next = { ...b };
        delete next[key];
        return next;
      });
    }
  }

  const post = (r, suffix, body) =>
    api(profilePath(r.project, r.profile, suffix), { method: "POST", body: JSON.stringify(body ?? {}) });

  const start = (r) => act(r.key, () => post(r, "/start", { wait: true }), t("{key} 已启动", { key: r.key }));
  const stop = (r) => act(r.key, () => post(r, "/stop"), t("{key} 已停止", { key: r.key }));
  const restart = (r) => act(r.key, () => post(r, "/restart", { wait: true }), t("{key} 已重启", { key: r.key }));
  const compile = (r) =>
    act(r.key, async () => {
      const res = await post(r, "/compile", { kind: "quick" });
      pushToast(
        res.success
          ? t("{key} 编译成功 · {dur}", { key: r.key, dur: formatDuration(res.duration_ms) })
          : t("{key} 编译失败 · {n} 错误", { key: r.key, n: res.errors.length }),
        { kind: res.success ? "success" : "error" }
      );
    });
  const compileFull = (r) =>
    act(r.key, async () => {
      const res = await post(r, "/compile", { kind: "full" });
      pushToast(
        res.success
          ? t("{key} 全量编译成功 · {dur}", { key: r.key, dur: formatDuration(res.duration_ms) })
          : t("{key} 全量编译失败 · {n} 错误", { key: r.key, n: res.errors.length }),
        { kind: res.success ? "success" : "error" }
      );
    });

  const [renamingService, setRenamingService] = useState(null);

  async function handleRenameService() {
    if (!renamingService) return;
    const { project, service, newName } = renamingService;
    const trimmed = newName.trim();
    if (!trimmed || trimmed === service) return;
    try {
      await api(`/api/projects/${encodeURIComponent(project)}/services/${encodeURIComponent(service)}/rename`, {
        method: "POST",
        body: JSON.stringify({ name: trimmed }),
      });
      pushToast(t("服务已重命名为「{name}」", { name: trimmed }), { kind: "success" });
      setRenamingService(null);
    } catch (err) {
      pushToast(err.message, { kind: "error" });
    }
  }

  async function unregister(r) {
    if (confirming !== r.key) {
      setConfirming(r.key);
      return;
    }
    setConfirming(null);
    setBusy((b) => ({ ...b, [r.key]: true }));
    let configPath = null;
    try {
      configPath = (await api(`/api/projects/${encodeURIComponent(r.project)}/config`)).path;
    } catch {
      // 拿不到路径就只提示，不提供撤销
    }
    try {
      await api(`/api/projects/${encodeURIComponent(r.project)}`, { method: "DELETE" });
      setSelected((prev) => {
        const next = new Set(prev);
        next.delete(r.key);
        return next;
      });
      pushToast(t("已卸载服务「{name}」", { name: r.project }), {
        kind: "success",
        duration: 15000,
        action: configPath
          ? {
              label: t("撤销"),
              fn: async () => {
                try {
                  await api("/api/projects/register", {
                    method: "POST",
                    body: JSON.stringify({ path: configPath.replace(/\/lifecycle\.toml$/, "") }),
                  });
                  pushToast(t("已恢复「{name}」", { name: r.project }), { kind: "success" });
                } catch (e) {
                  pushToast(e.message, { kind: "error" });
                }
              },
            }
          : undefined,
      });
    } catch (e) {
      pushToast(e.message, { kind: "error" });
    } finally {
      setBusy((b) => {
        const next = { ...b };
        delete next[r.key];
        return next;
      });
    }
  }

  async function bulk(op) {
    const targets = filtered.filter((r) => selected.has(r.key));
    setSelected(new Set());
    let ok = 0;
    for (const r of targets) {
      try {
        await post(r, op === "start" ? "/start" : "/stop", op === "start" ? { wait: true } : {});
        ok++;
      } catch (e) {
        pushToast(`${r.key}: ${e.message}`, { kind: "error" });
      }
    }
    pushToast(
      op === "start"
        ? t("批量启动完成 {ok}/{total}", { ok, total: targets.length })
        : t("批量停止完成 {ok}/{total}", { ok, total: targets.length }),
      { kind: ok === targets.length ? "success" : "error" }
    );
  }

  function rowClick(e, r) {
    if (e.target.closest("button,input,a,select,label")) return;
    onOpen(r.project, r.profile);
  }

  const thSort = (k, children, className = "") => (
    <th className={className}>
      <button className="th-sort" data-active={sort.key === k} onClick={() => sortBy(k)}>
        {children}
        {sort.key === k && <Icon name={sort.dir === "asc" ? "up" : "down"} size={11} />}
      </button>
    </th>
  );

  const statusFilters = [
    { key: "all", label: t("全部"), value: rows.length, tone: "blu" },
    { key: "running", label: t("运行中"), value: stats.running, tone: "grn" },
    { key: "starting", label: t("启停中"), value: stats.starting, tone: "amb" },
    { key: "crashed", label: t("崩溃"), value: stats.crashed, tone: "red" },
    { key: "idle", label: t("未启动"), value: stats.idle, tone: "mut" },
  ];

  return (
    <div className="view relative flex h-full min-h-0 flex-col bg-[var(--bg0)]">
      {/* 精简统一顶栏：标题/项目上下文 + 搜索 + 主操作 */}
      <div className="flex flex-wrap items-center gap-2 px-3 pt-3 pb-2 sm:px-5 sm:pt-4 sm:pb-2.5">
        <div className="flex min-w-0 items-center gap-2">
          {selectedProject ? (
            <>
              <button
                type="button"
                className="flex h-7 items-center gap-1 rounded-lg border border-[var(--line)] bg-[var(--bg1)] px-2 text-xs text-[var(--mut)] transition-colors hover:border-[var(--line3)] hover:text-[var(--txt)]"
                onClick={() => onSelectProject && onSelectProject(null)}
                title={t("返回全部服务")}
              >
                <Icon name="back" size={12} />
                <span className="hidden sm:inline">{t("全部")}</span>
              </button>
              <h1 className="flex min-w-0 items-center gap-1.5 text-base font-bold tracking-tight text-[var(--txt)]">
                <Icon name="folder" size={16} className="flex-none text-[var(--blu)]" />
                <span className="truncate">{selectedProject}</span>
              </h1>
            </>
          ) : (
            <h1 className="flex items-center gap-2 text-base font-bold tracking-tight text-[var(--txt)] sm:text-lg">
              <span>{t("服务列表")}</span>
            </h1>
          )}
          <span className="mono rounded-full bg-[var(--bg2)] px-2 py-0.5 text-[11px] font-medium text-[var(--mut)]">
            {stats.running}/{rows.length}
          </span>
          {currentProj && (
            <div className="hidden items-center gap-1 lg:flex">
              <span className="text-[var(--line3)]">·</span>
              <span
                className="mono max-w-[260px] truncate text-xs text-[var(--dim)] select-all"
                title={currentProjDir}
              >
                {currentProjDir}
              </span>
              <button
                type="button"
                className="rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                title={t("复制项目路径")}
                onClick={() => copyProjPath(currentProjDir)}
              >
                <Icon name="copy" size={12} />
              </button>
              <button
                type="button"
                className="rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                title={t("在文件管理器中定位")}
                onClick={() => revealProjPath(currentProjDir)}
              >
                <Icon name="open" size={12} />
              </button>
              <button
                type="button"
                className="rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                title={t("管理项目信息、重命名或移除项目")}
                onClick={() => onManageProject && onManageProject(selectedProject)}
              >
                <Icon name="settings" size={12} />
              </button>
            </div>
          )}
        </div>

        <span className="hidden flex-1 sm:inline" />

        <div className="flex w-full items-center gap-2 sm:w-auto">
          <div className="relative min-w-0 flex-1 sm:w-56 sm:flex-none">
            <Icon name="search" size={13} className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-[var(--dim)]" />
            <input
              ref={searchRef}
              className="input h-8 w-full bg-[var(--bg1)] pl-8! pr-7! text-xs"
              placeholder={t("搜索服务…  /")}
              value={q}
              onChange={(e) => setQ(e.target.value)}
            />
            {q && (
              <button
                type="button"
                className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-0.5 text-[var(--dim)] hover:text-[var(--txt)]"
                onClick={() => setQ("")}
                title={t("清空")}
              >
                <Icon name="x" size={12} />
              </button>
            )}
          </div>
          {currentProj && (
            <button
              type="button"
              className="btn btn-sm h-8 flex-none lg:hidden"
              onClick={() => onManageProject && onManageProject(selectedProject)}
              title={t("项目管理")}
            >
              <Icon name="settings" size={13} />
            </button>
          )}
          <button
            className="btn btn-primary h-8 flex-none px-3 text-xs font-semibold"
            onClick={openAddModal}
            title={t("快捷键 n，在当前项目下配置新服务")}
          >
            <Icon name="plus" size={14} />
            <span className="hidden sm:inline">{t("添加服务")}</span>
          </button>
        </div>
      </div>

      {/* 紧凑交互状态筛选与指标条：一行整合原状态卡片 + 状态下拉框 */}
      <div className="flex flex-wrap items-center gap-1.5 px-3 pb-2.5 sm:px-5 sm:pb-3">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
          {statusFilters.map((item) => {
            const active = statusFilter === item.key;
            const dimmed = item.key !== "all" && item.value === 0 && !active;
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => setStatusFilter(active && item.key !== "all" ? "all" : item.key)}
                className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 text-xs transition-all ${
                  active
                    ? "border-[var(--blu)] bg-[var(--bg1)] font-semibold text-[var(--txt)] shadow-xs"
                    : dimmed
                      ? "border-transparent bg-transparent text-[var(--dim)] hover:bg-[var(--bg2)]/70 hover:text-[var(--mut)]"
                      : "border-[var(--line)] bg-[var(--bg1)]/70 text-[var(--mut)] hover:border-[var(--line3)] hover:bg-[var(--bg1)] hover:text-[var(--txt)]"
                }`}
              >
                {item.key !== "all" && (
                  <span
                    className="h-1.5 w-1.5 flex-none rounded-full"
                    style={{ background: `var(--${item.tone})` }}
                  />
                )}
                <span>{item.label}</span>
                <span
                  className="mono text-[11px] font-semibold"
                  style={{ color: active || item.value > 0 ? `var(--${item.tone})` : "var(--dim)" }}
                >
                  {item.value}
                </span>
              </button>
            );
          })}
          {stats.buildFail > 0 && (
            <span
              className="inline-flex items-center gap-1 rounded-lg border border-[var(--vio)]/30 bg-[var(--vio-soft)] px-2 py-1 text-xs font-medium text-[var(--vio)]"
              title={t("最近一次编译失败的服务数")}
            >
              <Icon name="compile" size={11} />
              <span className="hidden sm:inline">{t("编译失败")}</span>
              <span className="mono font-semibold">{stats.buildFail}</span>
            </span>
          )}
        </div>

        {/* 多项目时在窄屏/侧边栏收起场景提供紧凑项目切换器 */}
        {projects.length > 1 && (
          <select
            className="input h-7 flex-none bg-[var(--bg1)] py-0! text-xs"
            value={selectedProject ?? ""}
            onChange={(e) => onSelectProject && onSelectProject(e.target.value || null)}
            title={t("按项目筛选")}
          >
            <option value="">{t("全部项目 ({n})", { n: projects.length })}</option>
            {projects.map((p) => (
              <option key={p.project} value={p.project}>
                {p.project} ({p.profiles.length})
              </option>
            ))}
          </select>
        )}
      </div>

      {/* 主体聚焦区：独立抬升的服务表格卡片 */}
      <div className="flex min-h-0 flex-1 flex-col px-2 pb-2 sm:px-5 sm:pb-4">
        <div className="stage-card flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="min-h-0 flex-1 overflow-auto">
            <table className="table">
              <thead>
                <tr>
                  <th className="hidden w-10 sm:table-cell">
                    <Checkbox
                      size="sm"
                      checked={allChecked}
                      indeterminate={someChecked && !allChecked}
                      onChange={toggleAll}
                      title={t("全选当前筛选结果")}
                    />
                  </th>
                  {thSort("name", t("服务名称"))}
                  <th className="hidden lg:table-cell">{t("环境")}</th>
                  {thSort("state", t("状态"), "hidden sm:table-cell")}
                  <th className="hidden lg:table-cell">PID</th>
                  {thSort("uptime", t("运行时长"), "hidden md:table-cell")}
                  {thSort("port", t("端口"), "hidden sm:table-cell")}
                  {thSort("build", t("最近编译"), "hidden xl:table-cell")}
                  <th className="sticky right-0 z-20 bg-[var(--bg1)] text-right max-sm:w-[116px]">
                    {t("操作")}
                  </th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((r) => {
                  const running = r.state === "running" || r.state === "starting";
                  return (
                    <tr
                      key={r.key}
                      className="group cursor-pointer transition-colors hover:bg-[var(--bg2)]/60"
                      data-selected={selected.has(r.key) || undefined}
                      onClick={(e) => rowClick(e, r)}
                    >
                      <td className="hidden sm:table-cell" onClick={(e) => e.stopPropagation()}>
                        <Checkbox size="sm" checked={selected.has(r.key)} onChange={() => toggle(r.key)} title={t("选择 {key}", { key: r.key })} />
                      </td>
                      <td className="py-2.5!">
                        <div className="flex min-w-0 items-center gap-2">
                          <span
                            className={`dot dot-${r.state} flex-none sm:hidden`}
                            title={t("当前状态: {state}", { state: t(STATE_LABEL[r.state] ?? r.state) })}
                          />
                          <span className="truncate text-[14px] font-semibold tracking-tight text-[var(--txt)] group-hover:text-[var(--blu)] transition-colors">
                            {r.service || r.profile}
                          </span>
                          {!selectedProject && (
                            <span className="hidden flex-none rounded bg-[var(--bg2)] px-1.5 py-px font-mono text-[11px] text-[var(--mut)] sm:inline">
                              {r.project}
                            </span>
                          )}
                          <button
                            type="button"
                            className="flex-none rounded p-0.5 text-[var(--dim)] opacity-0 transition-all hover:bg-[var(--bg3)] hover:text-[var(--blu)] group-hover:opacity-100"
                            title={t("修改服务名称")}
                            onClick={(e) => {
                              e.stopPropagation();
                              setRenamingService({
                                project: r.project,
                                service: r.service || r.profile,
                                newName: r.service || r.profile,
                              });
                            }}
                          >
                            <Icon name="edit" size={11} />
                          </button>
                          <span
                            className="flex-none rounded px-1.5 py-px text-[10px] font-semibold sm:hidden"
                            style={{
                              color: `var(--${ENV_TONE[r.env_name] ?? "mut"})`,
                              background: `color-mix(in oklab, var(--${ENV_TONE[r.env_name] ?? "mut"}) 14%, transparent)`,
                            }}
                          >
                            {r.env_name || r.profile}
                          </span>
                        </div>
                        <div className="mt-0.5 flex items-center gap-2 font-mono text-[11px] text-[var(--dim)] sm:hidden">
                          <span className="truncate">{r.project}</span>
                          {r.port && <span>:{r.port}</span>}
                        </div>
                      </td>
                      <td className="hidden lg:table-cell" onClick={(e) => e.stopPropagation()}>
                        <select
                          className="input h-7 border-[var(--line)] bg-[var(--bg2)]/70 py-0! px-2! font-mono text-xs font-medium"
                          value={r.profile}
                          onChange={(e) => {
                            const val = e.target.value;
                            if (val === "__ADD__") {
                              openAddModal();
                            } else {
                              onOpen(r.project, val, "run");
                            }
                          }}
                          title={t("切换或添加该服务的运行环境")}
                        >
                          <option value={r.profile}>
                            {r.env_name || r.profile}
                          </option>
                          {targetProjects
                            .find((p) => p.project === r.project)
                            ?.profiles?.filter((s) => s.profile !== r.profile && (s.service === r.service || (!s.service && !r.service)))
                            .map((s) => (
                              <option key={s.profile} value={s.profile}>
                                {s.env_name || s.profile}
                              </option>
                            ))}
                          <option value="__ADD__">{t("+ 新增环境…")}</option>
                        </select>
                      </td>
                      <td className="hidden sm:table-cell">
                        <span
                          className={`inline-flex items-center gap-1.5 whitespace-nowrap rounded-full px-2 py-0.5 text-xs font-medium ${
                            r.state === "running"
                              ? "bg-[var(--grn-soft)] text-[var(--grn)]"
                              : r.state === "crashed"
                                ? "bg-[var(--red-soft)] text-[var(--red)]"
                                : r.state === "starting" || r.state === "stopping"
                                  ? "bg-[var(--amb-soft)] text-[var(--amb)]"
                                  : "text-[var(--mut)]"
                          }`}
                        >
                          <span className={`dot dot-${r.state}`} />
                          {t(STATE_LABEL[r.state] ?? r.state)}
                        </span>
                      </td>
                      <td className="mono hidden text-xs text-[var(--mut)] lg:table-cell">{r.pid ?? "—"}</td>
                      <td className="mono hidden text-xs text-[var(--mut)] md:table-cell">{uptime(liveUptimeMs(r, now))}</td>
                      <td className="mono hidden text-xs text-[var(--txt)] sm:table-cell">
                        {r.port ? (
                          r.state === "running" ? (
                            <a
                              href={`http://localhost:${r.port}`}
                              target="_blank"
                              rel="noopener noreferrer"
                              className="inline-flex items-center gap-1 font-semibold text-[var(--blu)] hover:underline"
                              onClick={(e) => e.stopPropagation()}
                              title={t("打开 http://localhost:{port}", { port: r.port })}
                            >
                              :{r.port}
                              <Icon name="open" size={10} />
                            </a>
                          ) : (
                            <span className="text-[var(--mut)]">:{r.port}</span>
                          )
                        ) : (
                          <span className="text-[var(--dim)]">—</span>
                        )}
                      </td>
                      <td className="hidden xl:table-cell">
                        {r.last_build ? (
                          <button
                            type="button"
                            className="inline-flex items-center gap-1.5 rounded-md px-1.5 py-0.5 transition-colors hover:bg-[var(--bg2)]"
                            title={t("点击直接查看该服务的编译日志")}
                            onClick={(e) => {
                              e.stopPropagation();
                              onOpen(r.project, r.profile, "build");
                            }}
                          >
                            <span
                              className={`mono inline-flex items-center gap-1 text-xs font-medium ${
                                r.last_build.success ? "text-[var(--grn)]" : "text-[var(--red)]"
                              }`}
                            >
                              <Icon name={r.last_build.success ? "check" : "x"} size={11} />
                              {r.last_build.kind}
                            </span>
                            <span className="mono text-[11px] text-[var(--dim)]">{formatDuration(r.last_build.duration_ms)}</span>
                          </button>
                        ) : (
                          <span className="text-[var(--dim)]">—</span>
                        )}
                      </td>
                      <td
                        className="sticky right-0 z-10 bg-[var(--bg1)] transition-colors group-hover:bg-[var(--bg2)]"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <div className="flex items-center justify-end gap-1">
                          {busy[r.key] && <span className="spinner mr-1 text-[var(--blu)]" />}

                          {/* 上下文主动作：运行中显示停止+重启，未运行显示启动，消除满屏高饱和噪音 */}
                          {running ? (
                            <>
                              <button
                                className="btn btn-sm btn-soft-red h-7 px-2!"
                                title={t("停止服务")}
                                disabled={!!busy[r.key]}
                                onClick={() => stop(r)}
                              >
                                <Icon name="stop" size={11} />
                                <span className="hidden sm:inline">{t("停止")}</span>
                              </button>
                              <button
                                className="btn btn-sm btn-ghost h-7 w-7 justify-center p-0! text-[var(--amb)]"
                                title={t("重启服务")}
                                disabled={!!busy[r.key]}
                                onClick={() => restart(r)}
                              >
                                <Icon name="restart" size={12} />
                              </button>
                            </>
                          ) : (
                            <button
                              className="btn btn-sm btn-soft-grn h-7 px-2.5!"
                              title={t("启动服务")}
                              disabled={!!busy[r.key]}
                              onClick={() => start(r)}
                            >
                              <Icon name="play" size={11} />
                              <span className="hidden sm:inline">{t("启动")}</span>
                            </button>
                          )}

                          <button
                            className="btn btn-sm btn-ghost hidden h-7 w-7 justify-center p-0! lg:inline-flex"
                            title={t("快速增量编译")}
                            disabled={!!busy[r.key]}
                            onClick={() => compile(r)}
                          >
                            <Icon name="compile" size={13} />
                          </button>
                          <button
                            className="btn btn-sm btn-ghost hidden h-7 w-7 justify-center p-0! xl:inline-flex"
                            title={t("全量完整编译")}
                            disabled={!!busy[r.key]}
                            onClick={() => compileFull(r)}
                          >
                            <Icon name="boxes" size={13} />
                          </button>
                          <button
                            className="btn btn-sm btn-ghost h-7 w-7 justify-center p-0!"
                            title={t("查看服务启动日志与配置")}
                            onClick={() => onOpen(r.project, r.profile, "run")}
                          >
                            <Icon name="logs" size={13} />
                          </button>
                          <button
                            className={`btn btn-sm btn-ghost h-7 justify-center ${
                              confirming === r.key ? "px-2! text-[var(--red)]!" : "w-7 p-0!"
                            }`}
                            title={confirming === r.key ? t("再次点击确认卸载") : t("卸载服务（停止并移除注册）")}
                            onClick={() => unregister(r)}
                          >
                            <Icon name="trash" size={13} className={confirming === r.key ? "animate-pulse" : ""} />
                            {confirming === r.key && <span className="hidden text-xs sm:inline">{t("确认?")}</span>}
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>

            {filtered.length === 0 && (
              <div className="flex flex-col items-center gap-3 p-12 text-center">
                <span className="flex h-14 w-14 items-center justify-center rounded-2xl bg-[var(--bg2)] text-[var(--dim)]">
                  <Icon name="server" size={26} />
                </span>
                <div className="text-sm font-medium text-[var(--mut)]">
                  {rows.length === 0 ? t("还没有注册任何服务") : t("没有匹配的服务")}
                </div>
                <p className="max-w-sm text-xs leading-5 text-[var(--dim)]">
                  {rows.length === 0
                    ? t("填入项目目录即可自动探测 Node / Rust / Maven 工程并生成 lifecycle.toml。")
                    : t("试试清空搜索或切换状态筛选。")}
                </p>
                <button className="btn btn-primary btn-sm" onClick={openAddModal}>
                  <Icon name="plus" />
                  {t("添加第一个服务")}
                </button>
              </div>
            )}
          </div>

          <div className="flex items-center gap-3 border-t border-[var(--line)] bg-[var(--bg1)]/80 px-3 py-1.5 text-[11px] text-[var(--dim)] sm:px-4">
            <span>{t("显示 {a}/{b}", { a: filtered.length, b: rows.length })}</span>
            <span className="hidden items-center gap-1 sm:flex">
              <span className="kbd">/</span> {t("搜索")}
            </span>
            <span className="hidden items-center gap-1 sm:flex">
              <span className="kbd">n</span> {t("新建")}
            </span>
            <span className="flex-1" />
            <span className="hidden md:inline">{t("点击行进入详情 · 筛选与排序已自动保存")}</span>
          </div>
        </div>
      </div>

      {renamingService && (
        <Modal
          title={t("修改服务名称")}
          icon="edit"
          tone="blu"
          width={440}
          onClose={() => setRenamingService(null)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setRenamingService(null)}>
                {t("取消")}
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={!renamingService.newName.trim() || renamingService.newName.trim() === renamingService.service}
                onClick={handleRenameService}
              >
                {t("保存服务名")}
              </button>
            </>
          }
        >
          <label className="block">
            <span className="field-label">{t("服务名称")}</span>
            <input
              className="input mono w-full"
              value={renamingService.newName}
              onChange={(e) => setRenamingService({ ...renamingService, newName: e.target.value })}
              placeholder={t("输入新的服务名")}
              autoFocus
            />
          </label>
          <p className="mt-2 text-xs text-[var(--dim)] leading-5">
            {t("重命名将同步更新 lifecycle.toml 中该服务名下的全部环境配置。")}
          </p>
        </Modal>
      )}

      {showRegister && (
        <RegisterModal
          kind="service"
          projects={projects}
          defaultProject={selectedProject}
          onClose={() => setShowRegister(false)}
          onSaved={(p, prof) => {
            setShowRegister(false);
            if (p && prof && onOpen) onOpen(p, prof);
          }}
        />
      )}

      {/* 悬浮批量操作条：overlay 不参与布局，勾选时表格行不会位移 */}
      <div
        role="toolbar"
        aria-label={t("批量操作")}
        aria-hidden={!selected.size}
        className={`absolute bottom-9 left-1/2 z-30 flex max-w-[calc(100%-1.5rem)] -translate-x-1/2 flex-wrap items-center justify-center gap-2 rounded-xl border border-[var(--blu)] bg-[var(--bg1)] px-3 py-2 text-sm shadow-[0_10px_30px_rgba(0,0,0,0.35)] transition-all duration-200 ${
          selected.size
            ? "translate-y-0 opacity-100"
            : "pointer-events-none invisible translate-y-3 opacity-0"
        }`}
      >
        <span className="flex items-center gap-1.5 rounded-full bg-[var(--blu-soft)] px-2.5 py-0.5 text-xs font-semibold text-[var(--blu)]">
          <Icon name="check" size={12} />
          {t("已选 {n} 个服务", { n: selected.size })}
        </span>
        <button className="btn btn-sm btn-success" onClick={() => bulk("start")} disabled={!selected.size}>
          <Icon name="play" size={12} />
          {t("批量启动")}
        </button>
        <button className="btn btn-sm btn-danger" onClick={() => bulk("stop")} disabled={!selected.size}>
          <Icon name="stop" size={12} />
          {t("批量停止")}
        </button>
        <button className="btn btn-sm btn-ghost" onClick={() => setSelected(new Set())} disabled={!selected.size}>
          {t("清除选择")}
        </button>
      </div>
    </div>
  );
}