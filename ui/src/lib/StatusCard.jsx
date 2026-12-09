import { useEffect, useState } from "react";
import { api } from "./api.js";
import { pushToast } from "./toast.js";
import { formatDuration, formatElapsed, liveUptimeMs, STATE_LABEL, uptime } from "./format.js";
import { useI18n } from "./i18n.js";
import Icon from "./Icon.jsx";
import Modal from "./Modal.jsx";

const STATE_COLOR = {
  running: "var(--grn)",
  crashed: "var(--red)",
  starting: "var(--amb)",
  stopping: "var(--amb)",
  idle: "var(--mut)",
};

export default function StatusCard({ status, project, profiles = [], onRefresh, onSelect, onAddProfile }) {
  const { t } = useI18n();
  const [now, setNow] = useState(Date.now());
  const [renaming, setRenaming] = useState(false);
  const [newServiceName, setNewServiceName] = useState("");
  const [savingRename, setSavingRename] = useState(false);
  const [renamingEnv, setRenamingEnv] = useState(false);
  const [newEnvName, setNewEnvName] = useState("");
  const [savingEnv, setSavingEnv] = useState(false);
  const [showEnvDropdown, setShowEnvDropdown] = useState(false);

  useEffect(() => {
    const t2 = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t2);
  }, []);

  const currentServiceName = status.service || status.profile;
  const currentEnv = status.env_name || status.profile;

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

  const color = STATE_COLOR[status.state] ?? "var(--mut)";
  return (
    <div className="min-w-0 flex-1">
      <div className="flex flex-wrap items-center gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <span
            className="max-w-[260px] shrink-0 truncate text-lg font-bold tracking-tight text-[var(--txt)]"
            title={currentServiceName}
          >
            {currentServiceName}
          </span>
          <button
            type="button"
            className="shrink-0 rounded p-1 text-[var(--dim)] transition-colors hover:bg-[var(--bg2)] hover:text-[var(--blu)]"
            title={t("修改服务名称")}
            onClick={() => {
              setNewServiceName(currentServiceName);
              setRenaming(true);
            }}
          >
            <Icon name="edit" size={13} />
          </button>
          {/* 环境切换下拉框 */}
          <div className="relative">
            <button
              type="button"
              className="flex items-center gap-1 rounded-md border border-[var(--line)] bg-[var(--bg1)] px-2 py-0.5 font-mono text-xs font-semibold text-[var(--txt)] shadow-xs transition-all hover:border-[var(--blu)] hover:text-[var(--blu)]"
              title={t("当前环境: {env}，点击切换或管理环境", { env: currentEnv })}
              onClick={() => setShowEnvDropdown((v) => !v)}
            >
              <span>{currentEnv}</span>
              <Icon name="down" size={11} className="text-[var(--dim)]" />
            </button>

            {showEnvDropdown && (
              <div
                className="absolute left-0 top-full z-30 mt-1 min-w-[180px] rounded-lg border border-[var(--line)] bg-[var(--bg1)] p-1 shadow-lg"
                onMouseLeave={() => setShowEnvDropdown(false)}
              >
                <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--dim)]">
                  {t("切换环境")}
                </div>
                {profiles.map((p) => {
                  const pEnv = p.env_name || p.profile;
                  const isActive = p.profile === status.profile;
                  return (
                    <button
                      key={p.profile}
                      type="button"
                      className={`flex w-full items-center justify-between rounded px-2 py-1 text-left text-xs transition-colors ${
                        isActive
                          ? "bg-[var(--blu-soft)] font-semibold text-[var(--blu)]"
                          : "text-[var(--txt)] hover:bg-[var(--bg2)]"
                      }`}
                      onClick={() => {
                        setShowEnvDropdown(false);
                        if (onSelect && p.profile !== status.profile) {
                          onSelect(project, p.profile);
                        }
                      }}
                    >
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span className={`dot dot-${p.state} flex-none`} />
                        <span className="truncate mono">{pEnv}</span>
                      </div>
                      {p.port && <span className="mono text-[10px] text-[var(--dim)]">:{p.port}</span>}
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
          <span
            className="mono hidden max-w-[180px] shrink-0 truncate rounded bg-[var(--bg2)] px-2 py-0.5 text-xs text-[var(--mut)] sm:inline"
            title={project}
          >
            {project}
          </span>
        </div>
        <span
          className="inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-xs font-medium"
          style={{ borderColor: "var(--line)", background: "var(--bg1)", color }}
        >
          <span className={`dot dot-${status.state}`} />
          {t(STATE_LABEL[status.state] ?? status.state)}
        </span>
        {status.compiling && (
          <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--blu)]/35 bg-[var(--blu-soft)] px-2 py-0.5 text-xs font-medium text-[var(--blu)]">
            <span className="spinner !h-3 !w-3" />
            <span>
              {status.compiling.kind === "package" ? t("打包中") : t("编译中")}{" "}
              <span className="mono">{formatElapsed(status.compiling.started_at_ms, now)}</span>
            </span>
          </span>
        )}
      </div>

      {/* 单行紧凑元信息条（PID / 运行时长 / 端口 / 编译 / 命令） */}
      <div className="mt-1 hidden flex-wrap items-center gap-x-3.5 gap-y-1 text-xs text-[var(--mut)] sm:flex">
        <span>
          PID <span className="mono text-[var(--txt)]">{status.pid ?? "—"}</span>
        </span>
        <span>
          {t("运行时长")} <span className="mono text-[var(--txt)]">{uptime(liveUptimeMs(status, now))}</span>
        </span>
        <span>
          {t("端口")}{" "}
          {status.port ? (
            status.state === "running" ? (
              <a
                href={`http://localhost:${status.port}`}
                target="_blank"
                rel="noopener noreferrer"
                onClick={(e) => handleOpenPort(e, status.port)}
                className="mono inline-flex items-center gap-1 font-semibold text-[var(--blu)] hover:underline"
                title={t("在浏览器中打开 http://localhost:{port}", { port: status.port })}
              >
                :{status.port}
                <Icon name="open" size={10} />
              </a>
            ) : (
              <span className="mono text-[var(--txt)]">:{status.port}</span>
            )
          ) : (
            <span className="mono text-[var(--txt)]">—</span>
          )}
        </span>
        {status.last_build && (
          <span className="inline-flex items-center gap-1">
            <span className="mono inline-flex items-center gap-1 font-medium" style={{ color: status.last_build.success ? "var(--grn)" : "var(--red)" }}>
              <Icon name={status.last_build.success ? "check" : "x"} size={11} />
              {status.last_build.kind}
            </span>
            <span className="mono text-[11px] text-[var(--dim)]">
              {formatDuration(status.last_build.duration_ms)}
            </span>
          </span>
        )}
        {status.command && (
          <span
            className="mono hidden max-w-[320px] truncate rounded border border-[var(--line)] bg-[var(--bg1)]/80 px-1.5 py-px text-[11px] text-[var(--dim)] xl:inline-block"
            title={status.command}
          >
            $ {status.command}
          </span>
        )}
      </div>

      {/* 修改服务名称弹窗 */}
      {renaming && (
        <Modal
          title={t("修改服务名称")}
          icon="edit"
          tone="blu"
          width={400}
          onClose={() => setRenaming(false)}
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
                {savingRename ? <span className="spinner" /> : <Icon name="save" size={12} />}
                {t("保存服务名")}
              </button>
            </>
          }
        >
          <label className="block">
            <span className="field-label">{t("服务名称")}</span>
            <input
              className="input mono w-full"
              value={newServiceName}
              onChange={(e) => setNewServiceName(e.target.value)}
              placeholder={t("输入新的服务名称")}
              autoFocus
            />
          </label>
          <p className="mt-2 text-xs text-[var(--dim)] leading-5">
            {t("重命名将同步更新 lifecycle.toml 中该服务在全部环境（dev/test/prod）下的配置。")}
          </p>
        </Modal>
      )}

      {renamingEnv && (
        <Modal
          title={t("修改环境名称")}
          icon="tag"
          tone="blu"
          width={400}
          onClose={() => setRenamingEnv(false)}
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
                {savingEnv ? <span className="spinner" /> : <Icon name="save" size={12} />}
                {t("保存环境名")}
              </button>
            </>
          }
        >
          <label className="block">
            <span className="field-label">{t("环境名称")}</span>
            <input
              className="input mono w-full"
              value={newEnvName}
              onChange={(e) => setNewEnvName(e.target.value)}
              placeholder="dev / test / prod"
              autoFocus
            />
          </label>
          <p className="mt-2 text-xs leading-5 text-[var(--dim)]">
            {t("环境名写入 lifecycle.toml 的 env_name，用于区分同一服务的不同环境配置。")}
          </p>
        </Modal>
      )}
    </div>
  );
}