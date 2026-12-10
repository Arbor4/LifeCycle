import { useEffect, useMemo, useState } from "react";
import { api } from "./api.js";
import { pushToast } from "./toast.js";
import { formatDuration, formatElapsed, liveUptimeMs, STATE_LABEL, uptime } from "./format.js";
import { useI18n } from "./i18n.js";
import Icon from "./Icon.jsx";
import Modal from "./Modal.jsx";
import LogPanel from "./LogPanel.jsx";
import ConfigPanel from "./ConfigPanel.jsx";

const STATE_COLOR = {
  running: "var(--grn)",
  crashed: "var(--red)",
  starting: "var(--amb)",
  stopping: "var(--amb)",
  idle: "var(--mut)",
};

export default function ServicePane({
  project,
  profile,
  status,
  projectProfiles = [],
  allServices = [],
  maxLines = 5000,
  paneTab = "run",
  onPaneTabChange,
  busyKind = null,
  busyStartedAt = null,
  buildResult = null,
  onDismissBuildResult,
  errorMessage = null,
  focused = false,
  isSplit = false,
  isSecondary = false,
  onFocus,
  onClosePane,
  onSwitchService,
  onAddProfile,
  onRefresh,
  onStart,
  onStartFast,
  onStop,
  onRestart,
  onCompileQuick,
  onOpenPartial,
  onCompileFull,
  onCompilePackage,
  onCancelCompile,
  onRunAction,
  onOpenOutput,
  onOpenConfig,
  onReload,
}) {
  const { t } = useI18n();
  const [now, setNow] = useState(Date.now());
  const [showEnvDropdown, setShowEnvDropdown] = useState(false);
  const [showActionsMenu, setShowActionsMenu] = useState(false);
  const [showServicePicker, setShowServicePicker] = useState(false);

  const [renaming, setRenaming] = useState(false);
  const [newServiceName, setNewServiceName] = useState("");
  const [savingRename, setSavingRename] = useState(false);

  const [renamingEnv, setRenamingEnv] = useState(false);
  const [newEnvName, setNewEnvName] = useState("");
  const [savingEnv, setSavingEnv] = useState(false);

  const remoteCompile = status?.compiling ?? null;
  const isBusy = !!busyKind || !!remoteCompile;
  const running = status?.state === "running" || status?.state === "starting";
  const packaging = busyKind === "package" || remoteCompile?.kind === "package";
  const compiling = !packaging && (busyKind === "compile" || !!remoteCompile);
  const activeCompileStart = remoteCompile?.started_at_ms ?? busyStartedAt ?? null;

  useEffect(() => {
    if (!running && !compiling && !packaging) return undefined;
    setNow(Date.now());
    const tm = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(tm);
  }, [running, compiling, packaging]);

  const groupedActions = useMemo(() => {
    const map = status?.actions ?? {};
    const groups = new Map();
    for (const [name, cfg] of Object.entries(map)) {
      const g = cfg.group?.trim() || "Lifecycle";
      if (!groups.has(g)) groups.set(g, []);
      groups.get(g).push({ name, ...cfg });
    }
    return Array.from(groups.entries());
  }, [status?.actions]);
  const actionCount = Object.keys(status?.actions ?? {}).length;

  if (!status) {
    return (
      <div
        className="flex min-w-0 flex-1 flex-col items-center justify-center gap-2 bg-[var(--bg0)] p-6 text-xs text-[var(--dim)]"
        onMouseDown={onFocus}
      >
        <Icon name="server" size={24} className="opacity-40" />
        <div>{t("请从左侧服务列表选择一个服务")}</div>
      </div>
    );
  }

  const currentServiceName = status.service || status.profile;
  const currentEnv = status.env_name || status.profile;
  const stateColor = STATE_COLOR[status.state] ?? "var(--mut)";

  function handleOpenPort(e, port) {
    e.preventDefault();
    const url = `http://localhost:${port}`;
    if ("__TAURI_INTERNALS__" in window) {
      api("/api/open-url", { method: "POST", body: JSON.stringify({ url }) }).catch((err) =>
        pushToast(err.message, { kind: "error" })
      );
    } else {
      window.open(url, "_blank", "noopener");
    }
  }

  async function handleSaveRename(e) {
    e?.preventDefault();
    const trimmed = newServiceName.trim();
    if (!trimmed || trimmed === currentServiceName || savingRename) return;
    setSavingRename(true);
    try {
      await api(`/api/projects/${encodeURIComponent(project)}/services/${encodeURIComponent(currentServiceName)}/rename`, {
        method: "POST",
        body: JSON.stringify({ name: trimmed }),
      });
      pushToast(t("服务名已修改为「{name}」", { name: trimmed }), { kind: "success" });
      setRenaming(false);
      if (onRefresh) await onRefresh();
    } catch (err) {
      pushToast(err.message, { kind: "error" });
    } finally {
      setSavingRename(false);
    }
  }

  async function handleSaveEnv(e) {
    e?.preventDefault();
    const trimmed = newEnvName.trim();
    if (!trimmed || trimmed === currentEnv || savingEnv) return;
    setSavingEnv(true);
    try {
      await api(`/api/projects/${encodeURIComponent(project)}/profiles/${encodeURIComponent(status.profile)}`, {
        method: "PUT",
        body: JSON.stringify({ env_name: trimmed }),
      });
      pushToast(t("环境名已修改为「{name}」", { name: trimmed }), { kind: "success" });
      setRenamingEnv(false);
      if (onRefresh) await onRefresh();
    } catch (err) {
      pushToast(err.message, { kind: "error" });
    } finally {
      setSavingEnv(false);
    }
  }

  const gbtn =
    "flex h-9 w-9 flex-none items-center justify-center rounded-lg transition-colors text-[var(--mut)] hover:bg-[var(--bg3)] hover:text-[var(--txt)] disabled:opacity-35 disabled:pointer-events-none";

  return (
    <div
      className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-[var(--bg0)]"
      onMouseDown={onFocus}
    >
      {/* 分屏模式下的焦点顶部指示线 */}
      {isSplit && (
        <div
          className={`h-[2px] flex-none transition-colors ${
            focused ? "bg-[var(--blu)]" : "bg-transparent"
          }`}
        />
      )}

      <div className="flex min-h-0 flex-1">
        {/* 左侧 IDEA 风格竖排运行与编译工具条（零 emoji，全部矢量大图标） */}
        <div data-tip-pos="right" className="flex w-12 flex-none flex-col items-center gap-1 border-r border-[var(--line)] bg-[var(--bg1)] py-2">
          {running ? (
            <>
              <button
                type="button"
                className={`${gbtn} !text-[var(--red)] hover:!bg-[var(--red-soft)]`}
                disabled={isBusy}
                onClick={onStop}
                title={t("停止当前服务")}
              >
                <Icon name="stop" size={16} />
              </button>
              <button
                type="button"
                className={`${gbtn} !text-[var(--amb)] hover:!bg-[var(--amb-soft)]`}
                disabled={isBusy}
                onClick={onRestart}
                title={t("重启服务 (⌘R)")}
              >
                <Icon name="restart" size={16} />
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                className={`${gbtn} !text-[var(--grn)] hover:!bg-[var(--grn-soft)]`}
                disabled={isBusy}
                onClick={onStart}
                title={t("启动服务并等待就绪检测")}
              >
                <Icon name="play" size={16} />
              </button>
              <button
                type="button"
                className={`${gbtn} !text-[var(--amb)] hover:!bg-[var(--amb-soft)]`}
                disabled={isBusy}
                onClick={onStartFast}
                title={t("快速启动（跳过就绪检查，直接拉起）")}
              >
                <Icon name="zap" size={16} />
              </button>
            </>
          )}

          <div className="my-1 h-px w-6 bg-[var(--line)]" />

          {compiling || packaging ? (
            <button
              type="button"
              className={`${gbtn} !bg-[var(--red-soft)] !text-[var(--red)]`}
              onClick={onCancelCompile}
              title={
                packaging
                  ? t("取消打包 ({dur})", { dur: activeCompileStart ? formatElapsed(activeCompileStart, now) : "…" })
                  : t("取消编译 ({dur})", { dur: activeCompileStart ? formatElapsed(activeCompileStart, now) : "…" })
              }
            >
              <span className="spinner !h-4 !w-4" />
            </button>
          ) : (
            <>
              <button
                type="button"
                className={`${gbtn} !text-[var(--blu)] hover:!bg-[var(--blu-soft)]`}
                disabled={isBusy}
                onClick={onCompileQuick}
                title={t("增量快速编译 (⌘B)")}
              >
                <Icon name="compile" size={16} />
              </button>
              <button
                type="button"
                className={gbtn}
                disabled={isBusy}
                onClick={onOpenPartial}
                title={t("指定模块部分编译")}
              >
                <Icon name="grid" size={16} />
              </button>
              <button
                type="button"
                className={gbtn}
                disabled={isBusy}
                onClick={onCompileFull}
                title={t("全量完整编译")}
              >
                <Icon name="boxes" size={16} />
              </button>
              <button
                type="button"
                className={`${gbtn} ${status.compile_package ? "!text-[var(--vio)] hover:!bg-[var(--vio-soft)]" : ""}`}
                disabled={isBusy || !status.compile_package}
                onClick={onCompilePackage}
                title={
                  status.compile_package
                    ? t("打包产物（compile.package）")
                    : t("未配置打包命令（compile.package）")
                }
              >
                <Icon name="pkg" size={16} />
              </button>
            </>
          )}

          {actionCount > 0 && (
            <div className="relative">
              <button
                type="button"
                className={`${gbtn} relative ${showActionsMenu ? "!bg-[var(--vio-soft)] !text-[var(--vio)]" : ""}`}
                disabled={isBusy}
                onClick={() => setShowActionsMenu((v) => !v)}
                title={t("自定义任务 ({n} 项)", { n: actionCount })}
              >
                <Icon name="terminal" size={16} className="text-[var(--vio)]" />
                <span className="mono absolute right-0.5 top-0.5 rounded-full bg-[var(--bg3)] px-1 text-[9px] leading-3 text-[var(--txt)]">
                  {actionCount}
                </span>
              </button>
              {showActionsMenu && (
                <div
                  className="absolute left-full top-0 z-50 ml-1.5 max-h-80 w-72 overflow-y-auto rounded-xl border border-[var(--line2)] bg-[var(--bg1)] p-1.5 shadow-xl"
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
                          onClick={() => {
                            setShowActionsMenu(false);
                            onRunAction(actItem.name);
                          }}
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
                          <Icon name="play" size={12} className="flex-none text-[var(--blu)]" />
                        </button>
                      ))}
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}

          <button
            type="button"
            className={gbtn}
            onClick={onOpenOutput}
            title={t("打开打包产物 / 安装包文件夹")}
          >
            <Icon name="folder" size={16} className="text-[var(--amb)]" />
          </button>

          <div className="mt-auto flex flex-col items-center gap-1 pt-2">
            <div className="mb-1 h-px w-6 bg-[var(--line)]" />
            <button
              type="button"
              className={gbtn}
              onClick={onOpenConfig}
              title={t("在文件管理器中打开当前服务的配置文件")}
            >
              <Icon name="config" size={15} />
            </button>
            <button
              type="button"
              className={gbtn}
              onClick={onReload}
              title={t("重新读取配置文件，无需重启")}
            >
              <Icon name="refresh" size={15} />
            </button>
          </div>
        </div>

        {/* 右侧窗格主体：单行紧凑顶条 + 全高日志/配置 */}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <div className="flex min-h-[42px] flex-none flex-wrap items-center gap-x-2.5 gap-y-1.5 border-b border-[var(--line)] bg-[var(--bg1)] px-3 py-1.5">
            {/* 服务身份（分屏副窗格支持下拉快速切换对比服务） */}
            <div className="relative flex min-w-0 items-center gap-1.5">
              {isSecondary && allServices.length > 1 ? (
                <>
                  <button
                    type="button"
                    className="flex items-center gap-1.5 rounded-md border border-[var(--line)] bg-[var(--bg2)] px-2 py-1 text-xs font-semibold text-[var(--txt)] transition-colors hover:border-[var(--blu)]"
                    onClick={() => setShowServicePicker((v) => !v)}
                    title={t("切换右侧对照窗格显示的服务")}
                  >
                    <span className={`dot dot-${status.state}`} />
                    <span className="max-w-[160px] truncate">{project} / {currentServiceName}</span>
                    <Icon name="chev" size={12} className="text-[var(--dim)]" />
                  </button>
                  {showServicePicker && (
                    <div
                      className="absolute left-0 top-full z-40 mt-1 max-h-72 w-64 overflow-y-auto rounded-lg border border-[var(--line2)] bg-[var(--bg1)] p-1 shadow-xl"
                      onMouseLeave={() => setShowServicePicker(false)}
                    >
                      <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--dim)]">
                        {t("选择对照服务")}
                      </div>
                      {allServices.map((item) => {
                        const isCur = item.project === project && item.profile === profile;
                        return (
                          <button
                            key={`${item.project}/${item.profile}`}
                            type="button"
                            className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors ${
                              isCur ? "bg-[var(--blu-soft)] font-semibold text-[var(--blu)]" : "text-[var(--txt)] hover:bg-[var(--bg2)]"
                            }`}
                            onClick={() => {
                              setShowServicePicker(false);
                              onSwitchService?.(item.project, item.profile);
                            }}
                          >
                            <span className={`dot dot-${item.state} flex-none`} />
                            <span className="min-w-0 flex-1 truncate">
                              {item.project} / {item.service || item.profile}
                            </span>
                            <span className="mono text-[10px] uppercase text-[var(--dim)]">{item.env_name || item.profile}</span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </>
              ) : (
                <>
                  <span className="mono hidden text-xs text-[var(--dim)] sm:inline">{project} /</span>
                  <span className="max-w-[180px] shrink-0 truncate text-[13.5px] font-bold tracking-tight text-[var(--txt)]" title={currentServiceName}>
                    {currentServiceName}
                  </span>
                  <button
                    type="button"
                    className="rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--blu)]"
                    title={t("修改服务名称")}
                    onClick={() => {
                      setNewServiceName(currentServiceName);
                      setRenaming(true);
                    }}
                  >
                    <Icon name="edit" size={12} />
                  </button>
                </>
              )}

              {/* 环境切换 */}
              <div className="relative">
                <button
                  type="button"
                  className="flex items-center gap-1 rounded-md border border-[var(--line)] bg-[var(--bg2)] px-1.5 py-0.5 font-mono text-[11px] font-semibold text-[var(--txt)] transition-colors hover:border-[var(--blu)]"
                  onClick={() => setShowEnvDropdown((v) => !v)}
                  title={t("切换或重命名环境")}
                >
                  <span>{currentEnv}</span>
                  <Icon name="chev" size={11} className="text-[var(--dim)]" />
                </button>
                {showEnvDropdown && (
                  <div
                    className="absolute left-0 top-full z-40 mt-1 min-w-[175px] rounded-lg border border-[var(--line2)] bg-[var(--bg1)] p-1 shadow-xl"
                    onMouseLeave={() => setShowEnvDropdown(false)}
                  >
                    <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--dim)]">
                      {t("切换环境")}
                    </div>
                    {projectProfiles.map((p) => {
                      const pEnv = p.env_name || p.profile;
                      const isActive = p.profile === status.profile;
                      return (
                        <button
                          key={p.profile}
                          type="button"
                          className={`flex w-full items-center justify-between rounded px-2 py-1.5 text-left text-xs transition-colors ${
                            isActive ? "bg-[var(--blu-soft)] font-semibold text-[var(--blu)]" : "text-[var(--txt)] hover:bg-[var(--bg2)]"
                          }`}
                          onClick={() => {
                            setShowEnvDropdown(false);
                            if (!isActive) onSwitchService?.(project, p.profile);
                          }}
                        >
                          <div className="flex items-center gap-1.5 min-w-0">
                            <span className={`dot dot-${p.state}`} />
                            <span className="truncate">{p.service || p.profile}</span>
                            <span className="mono rounded bg-[var(--bg2)] px-1 text-[10px] text-[var(--mut)]">{pEnv}</span>
                          </div>
                          {isActive && <Icon name="check" size={12} className="flex-none" />}
                        </button>
                      );
                    })}
                    <div className="my-1 border-t border-[var(--line)]" />
                    <button
                      type="button"
                      className="flex w-full items-center gap-1.5 rounded px-2 py-1 text-left text-xs text-[var(--mut)] hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                      onClick={() => {
                        setShowEnvDropdown(false);
                        setNewEnvName(currentEnv);
                        setRenamingEnv(true);
                      }}
                    >
                      <Icon name="edit" size={12} />
                      <span>{t("重命名当前环境")}</span>
                    </button>
                    {onAddProfile && (
                      <button
                        type="button"
                        className="flex w-full items-center gap-1.5 rounded px-2 py-1 text-left text-xs text-[var(--blu)] hover:bg-[var(--blu-soft)]"
                        onClick={() => {
                          setShowEnvDropdown(false);
                          onAddProfile(project);
                        }}
                      >
                        <Icon name="plus" size={12} />
                        <span>{t("添加新环境 / 服务")}</span>
                      </button>
                    )}
                  </div>
                )}
              </div>
            </div>

            {/* 状态 & 紧凑关键指标 */}
            <span
              className="inline-flex items-center gap-1.5 rounded-full border border-[var(--line)] bg-[var(--bg2)] px-2 py-0.5 text-[11.5px] font-medium"
              style={{ color: stateColor }}
            >
              <span className={`dot dot-${status.state}`} />
              {t(STATE_LABEL[status.state] ?? status.state)}
            </span>

            {(compiling || packaging) && (
              <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--blu)]/35 bg-[var(--blu-soft)] px-2 py-0.5 text-[11.5px] font-medium text-[var(--blu)]">
                <span className="spinner !h-3 !w-3" />
                <span>
                  {packaging ? t("打包中") : t("编译中")}{" "}
                  <span className="mono">{activeCompileStart ? formatElapsed(activeCompileStart, now) : "0s"}</span>
                </span>
              </span>
            )}

            <div className="hidden items-center gap-2.5 text-[11.5px] text-[var(--mut)] md:flex">
              {status.port ? (
                status.state === "running" ? (
                  <a
                    href={`http://localhost:${status.port}`}
                    target="_blank"
                    rel="noopener noreferrer"
                    onClick={(e) => handleOpenPort(e, status.port)}
                    className="mono inline-flex items-center gap-0.5 font-semibold text-[var(--blu)] hover:underline"
                    title={t("在浏览器中打开 http://localhost:{port}", { port: status.port })}
                  >
                    :{status.port}
                    <Icon name="open" size={10} />
                  </a>
                ) : (
                  <span className="mono text-[var(--dim)]">:{status.port}</span>
                )
              ) : null}

              {running && (
                <span className="mono text-[var(--dim)]" title={`PID ${status.pid ?? "—"}`}>
                  {uptime(liveUptimeMs(status, now))}
                </span>
              )}

              {status.last_build && !isSplit && (
                <span className="hidden items-center gap-1 xl:inline-flex">
                  <span
                    className="mono inline-flex items-center gap-0.5 font-medium"
                    style={{ color: status.last_build.success ? "var(--grn)" : "var(--red)" }}
                  >
                    <Icon name={status.last_build.success ? "check" : "x"} size={11} />
                    {status.last_build.kind}
                  </span>
                  <span className="mono text-[11px] text-[var(--dim)]">
                    {formatDuration(status.last_build.duration_ms)}
                  </span>
                </span>
              )}
            </div>

            <span className="flex-1" />

            {/* 右侧：窗格内视图切换（启动日志 / 编译日志 / 配置） */}
            <div className="flex items-center gap-1">
              <div className="flex items-center rounded-lg border border-[var(--line)] bg-[var(--bg0)] p-0.5">
                {[
                  { id: "run", label: t("启动日志"), icon: "play", color: "text-[var(--grn)]" },
                  { id: "build", label: t("编译日志"), icon: "compile", color: "text-[var(--vio)]" },
                  { id: "config", label: t("配置"), icon: "config", color: "text-[var(--blu)]" },
                ].map((tabItem) => {
                  const active = paneTab === tabItem.id;
                  return (
                    <button
                      key={tabItem.id}
                      type="button"
                      className={`flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs transition-colors ${
                        active
                          ? "bg-[var(--bg3)] font-semibold text-[var(--txt)] shadow-xs"
                          : "text-[var(--mut)] hover:text-[var(--txt)]"
                      }`}
                      onClick={() => onPaneTabChange(tabItem.id)}
                    >
                      <Icon name={tabItem.icon} size={12} className={active ? tabItem.color : ""} />
                      <span>{tabItem.label}</span>
                    </button>
                  );
                })}
              </div>

              {onClosePane && (
                <button
                  type="button"
                  className="ml-1 flex h-7 w-7 items-center justify-center rounded-md text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--txt)]"
                  onClick={onClosePane}
                  title={t("关闭分屏窗格")}
                >
                  <Icon name="x" size={14} />
                </button>
              )}
            </div>
          </div>

          {errorMessage && (
            <div className="flex flex-none items-start gap-2 border-b border-[var(--red)]/35 bg-[var(--red-soft)] px-3 py-1.5 text-xs text-[var(--red)]">
              <Icon name="warn" size={14} className="mt-0.5 flex-none" />
              <span className="min-w-0 break-all">{errorMessage}</span>
            </div>
          )}

          <div className="min-h-0 flex-1">
            {paneTab === "config" ? (
              <ConfigPanel
                project={project}
                profile={profile}
                current={status}
                onRefresh={onRefresh}
                onRunAction={onRunAction}
                onOpenOutput={onOpenOutput}
              />
            ) : (
              <LogPanel
                project={project}
                profile={profile}
                maxLines={maxLines}
                source={paneTab === "build" ? "build" : "run"}
                onSourceChange={(s) => onPaneTabChange(s)}
                hideSourceTabs
                currentPort={status.port}
                onRestart={onRestart}
                buildResult={buildResult}
                onDismissBuildResult={onDismissBuildResult}
              />
            )}
          </div>
        </div>
      </div>

      {renaming && (
        <Modal
          title={t("重命名服务")}
          icon="edit"
          tone="blu"
          width={400}
          onClose={() => setRenaming(false)}
          subtitle={t("修改服务名称不会改变底层代码，仅更新配置分组标识。")}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setRenaming(false)}>
                {t("取消")}
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={savingRename || !newServiceName.trim() || newServiceName.trim() === currentServiceName}
                onClick={handleSaveRename}
              >
                {savingRename ? <span className="spinner" /> : <Icon name="check" size={13} />}
                {t("确认修改")}
              </button>
            </>
          }
        >
          <form onSubmit={handleSaveRename}>
            <label className="field-label">{t("新服务名称")}</label>
            <input
              className="input mono w-full"
              value={newServiceName}
              onChange={(e) => setNewServiceName(e.target.value)}
              placeholder={t("例如：gateway / api / web")}
              autoFocus
            />
          </form>
        </Modal>
      )}

      {renamingEnv && (
        <Modal
          title={t("重命名环境")}
          icon="edit"
          tone="blu"
          width={400}
          onClose={() => setRenamingEnv(false)}
          subtitle={t("更改当前 profile 的环境展示名（例如 dev / test / staging / prod）。")}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setRenamingEnv(false)}>
                {t("取消")}
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={savingEnv || !newEnvName.trim() || newEnvName.trim() === currentEnv}
                onClick={handleSaveEnv}
              >
                {savingEnv ? <span className="spinner" /> : <Icon name="check" size={13} />}
                {t("确认修改")}
              </button>
            </>
          }
        >
          <form onSubmit={handleSaveEnv}>
            <label className="field-label">{t("新环境名称")}</label>
            <input
              className="input mono w-full"
              value={newEnvName}
              onChange={(e) => setNewEnvName(e.target.value)}
              placeholder={t("例如：dev / test / prod")}
              autoFocus
            />
          </form>
        </Modal>
      )}
    </div>
  );
}
