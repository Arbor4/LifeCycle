import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "./api.js";
import { pushToast } from "./toast.js";
import { copyText, downloadText } from "./clipboard.js";
import { probeMcp } from "./mcp.js";
import { useI18n } from "./i18n.js";
import Icon from "./Icon.jsx";
import Checkbox from "./Checkbox.jsx";
import Segmented from "./Segmented.jsx";
import Switch from "./Switch.jsx";
import CallRecords from "./CallRecords.jsx";
import Modal from "./Modal.jsx";

const GROUP_ICON = { 查询: "eye", 进程: "play", 编译: "compile", 配置: "settings", 分组: "group" };
const TONE_OF = { read: "blu", control: "grn", build: "amb", danger: "red" };

function matches(expose, tool) {
  if (expose.length === 0) return tool !== "reload_config";
  return expose.some((p) => (p.endsWith("*") ? tool.startsWith(p.slice(0, -1)) : p === tool));
}
const sameSet = (a, b) => a.size === b.size && [...a].every((x) => b.has(x));

export default function McpView() {
  const { t, lang } = useI18n();
  const [info, setInfo] = useState(null);
  const [conns, setConns] = useState(null);
  const [loadError, setLoadError] = useState(null);
  const [transport, setTransport] = useState("both");
  const [picked, setPicked] = useState(new Set());
  const [saving, setSaving] = useState(false);
  const [mode, setMode] = useState("http");
  const [selectedClientId, setSelectedClientId] = useState(null);
  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState(null);
  const [probeError, setProbeError] = useState(null);
  const [busyClient, setBusyClient] = useState(null);
  const [copied, setCopied] = useState(null);
  const [tab, setTab] = useState("connect");
  const [showGuide, setShowGuide] = useState(false);
  const [showPolicyPreview, setShowPolicyPreview] = useState(false);

  // HTTP 服务与远程访问表单状态
  const [httpDraft, setHttpDraft] = useState({
    enabled: true,
    host: "127.0.0.1",
    port: 39517,
    path: "/mcp",
    remote_access: false,
    allowed_hosts: "",
  });
  const [savingHttp, setSavingHttp] = useState(false);
  const [rotatingToken, setRotatingToken] = useState(false);

  const toolSummary = (tool) => (lang === "zh" ? tool.summary : t(`tool.${tool.name}`));
  const presetName = (p) => (lang === "zh" ? p.name : t(`preset.${p.id}`));
  const presetDesc = (p) => (lang === "zh" ? p.description : t(`preset.${p.id}.desc`));
  const clientNote = (c) => (lang === "zh" ? c.note : t(`client.${c.id}.note`));

  const load = useCallback(async () => {
    try {
      const [data, connData] = await Promise.all([
        api("/api/mcp"),
        api("/api/mcp/connections").catch(() => null),
      ]);
      setInfo(data);
      if (connData) setConns(connData);
      setLoadError(null);
      setTransport(data.policy.transport);
      if (data.http_config) {
        setHttpDraft({
          enabled: !!data.http_config.enabled,
          host: data.http_config.host || "127.0.0.1",
          port: data.http_config.port || data.main_port || 39517,
          path: data.http_config.path || "/mcp",
          remote_access: !!data.http_config.remote_access,
          allowed_hosts: (data.http_config.allowed_hosts || []).join(", "),
        });
      }
      setPicked(
        new Set(
          data.policy.expose.length
            ? data.policy.expose
            : data.tools.filter((x) => x.default_exposed).map((x) => x.name)
        )
      );
      setSelectedClientId((prev) =>
        prev && data.clients.some((c) => c.id === prev) ? prev : data.clients[0]?.id ?? null
      );
    } catch (e) {
      setLoadError(e.message);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const savedPicked = useMemo(
    () =>
      new Set(
        info
          ? info.policy.expose.length
            ? info.policy.expose
            : info.tools.filter((x) => x.default_exposed).map((x) => x.name)
          : []
      ),
    [info]
  );
  const ordered = useMemo(
    () => (info ? info.tools.filter((x) => picked.has(x.name)).map((x) => x.name) : []),
    [info, picked]
  );
  const effective = useMemo(() => ordered.filter((n) => matches(ordered, n)), [ordered]);
  const dirty = useMemo(
    () => !!info && (transport !== info.policy.transport || !sameSet(picked, savedPicked)),
    [info, transport, picked, savedPicked]
  );
  const grouped = useMemo(() => {
    const out = [];
    for (const x of info?.tools ?? []) {
      let g = out.find((y) => y.name === x.group);
      if (!g) out.push((g = { name: x.group, tools: [] }));
      g.tools.push(x);
    }
    return out;
  }, [info]);
  const policyPreview = JSON.stringify({ transport, expose: ordered }, null, 2);
  const probeDiff = useMemo(() => {
    if (!probe) return null;
    const seen = new Set(probe.tools.map((x) => x.name));
    return {
      missing: effective.filter((n) => !seen.has(n)),
      extra: probe.tools.map((x) => x.name).filter((n) => !effective.includes(n)),
    };
  }, [probe, effective]);

  const genericHttpSnippet = useMemo(() => {
    if (!info) return "";
    const token = info.http_config?.remote_access ? info.http_config?.bearer_token : "";
    return JSON.stringify(
      {
        type: "http",
        url: info.endpoint,
        ...(token ? { headers: { Authorization: `Bearer ${token}` } } : {}),
      },
      null,
      2
    );
  }, [info]);

  const stdioClients = useMemo(() => info?.clients ?? [], [info]);

  useEffect(() => {
    if (!stdioClients.length) return;
    if (!stdioClients.some((c) => c.id === selectedClientId)) {
      setSelectedClientId(stdioClients[0].id);
    }
  }, [stdioClients, selectedClientId]);

  const activeClient = useMemo(
    () => stdioClients.find((c) => c.id === selectedClientId) ?? stdioClients[0] ?? null,
    [stdioClients, selectedClientId]
  );

  function toggle(name) {
    setPicked((prev) => {
      const next = new Set(prev);
      next.has(name) ? next.delete(name) : next.add(name);
      return next;
    });
  }
  function toggleGroup(g) {
    const names = g.tools.map((x) => x.name);
    const all = names.every((n) => picked.has(n));
    setPicked((prev) => {
      const next = new Set(prev);
      for (const n of names) all ? next.delete(n) : next.add(n);
      return next;
    });
  }
  function applyPreset(p) {
    setPicked(new Set(p.expose));
    pushToast(t("已套用预设「{name}」，记得保存", { name: presetName(p) }), { kind: "info" });
  }
  function resetPolicy() {
    if (!info) return;
    setTransport(info.policy.transport);
    setPicked(new Set(savedPicked));
  }

  const runProbe = useCallback(async () => {
    if (!info) return;
    setProbing(true);
    setProbeError(null);
    try {
      const tok = info.http_config?.remote_access ? info.http_config?.bearer_token : "";
      setProbe(await probeMcp(info.endpoint, tok));
    } catch (e) {
      setProbe(null);
      setProbeError(e.message);
    } finally {
      setProbing(false);
    }
  }, [info]);

  const httpDirty = useMemo(() => {
    const c = info?.http_config;
    if (!c) return false;
    return (
      httpDraft.enabled !== !!c.enabled ||
      httpDraft.host.trim() !== (c.host || "127.0.0.1") ||
      Number(httpDraft.port) !== Number(c.port) ||
      httpDraft.path.trim() !== (c.path || "/mcp") ||
      httpDraft.remote_access !== !!c.remote_access ||
      httpDraft.allowed_hosts.trim() !== (c.allowed_hosts || []).join(", ")
    );
  }, [info, httpDraft]);

  function toggleRemoteAccess(next) {
    const mainPort = info?.main_port || 39517;
    setHttpDraft((prev) => {
      if (next) {
        return {
          ...prev,
          remote_access: true,
          host: prev.host === "127.0.0.1" || prev.host === "localhost" || !prev.host ? "0.0.0.0" : prev.host,
          port: Number(prev.port) === mainPort ? mainPort + 1 : prev.port,
        };
      }
      return {
        ...prev,
        remote_access: false,
        host: prev.host === "0.0.0.0" || prev.host === "::" ? "127.0.0.1" : prev.host,
        port: Number(prev.port) === mainPort + 1 ? mainPort : prev.port,
      };
    });
  }

  async function saveHttpConfig() {
    if (savingHttp) return;
    setSavingHttp(true);
    try {
      const allowed = httpDraft.allowed_hosts
        .split(/[\n,]/)
        .map((s) => s.trim())
        .filter(Boolean);
      const r = await api("/api/mcp/http-config", {
        method: "PUT",
        body: JSON.stringify({
          enabled: httpDraft.enabled,
          host: httpDraft.host.trim() || "127.0.0.1",
          port: Number(httpDraft.port) || 39517,
          path: httpDraft.path.trim() || "/mcp",
          remote_access: httpDraft.remote_access,
          allowed_hosts: allowed,
        }),
      });
      await load();
      if (r.http_runtime?.last_error) {
        pushToast(r.http_runtime.last_error, { kind: "error" });
      } else {
        pushToast(
          httpDraft.enabled ? t("Streamable HTTP 服务配置已保存并生效") : t("Streamable HTTP 服务已关闭"),
          { kind: "success" }
        );
      }
    } catch (e) {
      pushToast(e.message, { kind: "error" });
    } finally {
      setSavingHttp(false);
    }
  }

  async function rotateToken() {
    if (rotatingToken) return;
    setRotatingToken(true);
    try {
      await api("/api/mcp/http-config/rotate-token", { method: "POST" });
      await load();
      pushToast(t("Bearer Token 已轮换，请更新远程客户端配置"), { kind: "success" });
    } catch (e) {
      pushToast(e.message, { kind: "error" });
    } finally {
      setRotatingToken(false);
    }
  }

  async function save() {
    if (!info || picked.size === 0) return;
    setSaving(true);
    try {
      const r = await api("/api/mcp/whitelist", {
        method: "PUT",
        body: JSON.stringify({ transport, expose: ordered }),
      });
      pushToast(t("已保存 · {n} 个工具对 AI 可见", { n: r.effective.length }), { kind: "success" });
      await load();
      if (probe) runProbe();
    } catch (e) {
      pushToast(e.message, { kind: "error" });
    } finally {
      setSaving(false);
    }
  }

  async function copy(text, id) {
    if (await copyText(text)) {
      setCopied(id);
      setTimeout(() => setCopied(null), 1600);
      pushToast(t("已复制到剪贴板"), { kind: "success", duration: 2200 });
    } else {
      pushToast(t("复制失败，请手动选择文本"), { kind: "error" });
    }
  }

  const snippetOf = (c) => (mode === "http" ? c.snippet_http : c.snippet_stdio);

  async function writeClient(c, action) {
    setBusyClient(c.id);
    try {
      const r = await api("/api/mcp/client-config", {
        method: "POST",
        body: JSON.stringify({ client: c.id, mode, action }),
      });
      await load();
      if (action === "remove") {
        pushToast(t("已从 {name} 移除 LifeCycle", { name: r.name }), { kind: "success" });
      } else {
        pushToast(t("已写入 {name}：{path}", { name: r.name, path: r.path }), {
          kind: "success",
          duration: 15000,
          action: { label: t("撤销"), fn: () => writeClient(c, "remove") },
        });
      }
    } catch (e) {
      pushToast(t("{name}: {err}", { name: c.name, err: e.message }), { kind: "error" });
    } finally {
      setBusyClient(null);
    }
  }

  const stdioFullCmd = info ? `${info.stdio.command} ${info.stdio.args.join(" ")}`.trim() : "";

  return (
    <div className="view flex h-full min-h-0 flex-col bg-[var(--bg0)]">
      {/* 顶部标题栏：简洁清爽 + 测试连接 + MCP 指南 */}
      <div className="flex flex-wrap items-center gap-2 px-3 pt-3 pb-2.5 sm:px-5 sm:pt-4 sm:pb-3">
        <h1 className="flex items-center gap-2 text-base font-bold tracking-tight sm:text-lg">
          <Icon name="plug" size={16} className="text-[var(--cyn)]" />
          <span>MCP Server</span>
        </h1>
        {info && (
          <span className="mono rounded-full bg-[var(--bg2)] px-2 py-0.5 text-[11px] font-medium text-[var(--mut)]">
            {t("{a}/{b} 已接入", {
              a: info.clients.filter((c) => c.configured).length,
              b: info.clients.length,
            })}
          </span>
        )}
        <span className="flex-1" />
        <button
          type="button"
          className="btn btn-sm h-7 bg-[var(--bg1)]"
          onClick={() => setShowGuide(true)}
          title={t("查看 AI Prompt 模板与 7 大核心按钮映射")}
        >
          <Icon name="sparkles" size={12} className="text-[var(--blu)]" />
          <span>{t("MCP 指南")}</span>
        </button>
        {info && (
          <button className="btn btn-sm h-7 bg-[var(--bg1)]" disabled={probing} onClick={runProbe}>
            {probing ? <span className="spinner" /> : <Icon name="zap" size={12} className="text-[var(--amb)]" />}
            <span>{t("测试连接")}</span>
          </button>
        )}
      </div>

      {/* 主体抬升卡片：顶部三段式导航（接入方式 / 权限管理 / 调用记录） */}
      <div className="flex min-h-0 flex-1 flex-col px-2 pb-2 sm:px-5 sm:pb-4">
        <div className="stage-card flex min-h-0 flex-1 flex-col overflow-hidden">
          {/* 顶部分段切换条（对标参考图全宽三段式 Tab） */}
          <div className="flex-none border-b border-[var(--line)] bg-[var(--bg2)]/40 p-1.5">
            <div className="grid grid-cols-3 gap-1">
              {[
                { id: "connect", label: t("接入方式"), icon: "link" },
                {
                  id: "whitelist",
                  label: t("权限管理"),
                  icon: "shield",
                  badge: info ? `${effective.length}/${info.tools.length}` : null,
                },
                { id: "calls", label: t("调用记录"), icon: "diag" },
              ].map((item) => {
                const active = tab === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => setTab(item.id)}
                    className={`flex items-center justify-center gap-1.5 rounded-lg py-1.5 text-xs transition-all sm:text-[13px] ${
                      active
                        ? "bg-[var(--bg1)] font-semibold text-[var(--txt)] shadow-xs"
                        : "text-[var(--mut)] hover:bg-[var(--bg2)]/80 hover:text-[var(--txt)]"
                    }`}
                  >
                    <Icon name={item.icon} size={13} className={active ? "text-[var(--blu)]" : ""} />
                    <span>{item.label}</span>
                    {item.badge && (
                      <span className="mono hidden rounded-full bg-[var(--bg2)] px-1.5 py-px text-[10px] text-[var(--dim)] sm:inline">
                        {item.badge}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          </div>

          {loadError && (
            <div className="m-4 rounded-lg border border-[var(--red)] bg-[var(--red-soft)] px-3 py-2 text-sm text-[var(--red)]">
              {t("无法读取 MCP 配置：{err}", { err: loadError })}
            </div>
          )}

          {tab === "calls" ? (
            <div className="min-h-0 flex-1">
              <CallRecords />
            </div>
          ) : info ? (
            tab === "connect" ? (
              <div className="min-h-0 flex-1 overflow-y-auto p-4 sm:p-6">
                <div className="mx-auto max-w-4xl space-y-5">
                  {/* 接入类型：Streamable HTTP / 本地 stdio 下划线切换 + 快捷跳转调用记录 */}
                  <div>
                    <div className="text-xs font-semibold text-[var(--txt)]">{t("接入类型")}</div>
                    <div className="mt-2 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--line)]">
                      <div className="flex items-center gap-5">
                        {[
                          { id: "http", label: "Streamable HTTP" },
                          { id: "stdio", label: t("本地 stdio") },
                        ].map((m) => {
                          const active = mode === m.id;
                          return (
                            <button
                              key={m.id}
                              type="button"
                              onClick={() => setMode(m.id)}
                              className={`relative pb-2 text-[13px] transition-colors ${
                                active
                                  ? "font-semibold text-[var(--txt)]"
                                  : "text-[var(--mut)] hover:text-[var(--txt)]"
                              }`}
                            >
                              {m.label}
                              {active && (
                                <span className="absolute inset-x-0 bottom-0 h-0.5 rounded-full bg-[var(--txt)]" />
                              )}
                            </button>
                          );
                        })}
                      </div>
                      <button
                        type="button"
                        className="mb-1.5 flex items-center gap-1 text-xs text-[var(--mut)] transition-colors hover:text-[var(--blu)]"
                        onClick={() => setTab("calls")}
                      >
                        <Icon name="clock" size={12} />
                        <span>{t("查看 MCP 调用记录")}</span>
                      </button>
                    </div>
                  </div>

                  {/* Streamable HTTP 服务控制与远程访问配置（对标参考图） */}
                  {mode === "http" ? (
                    <div className="space-y-3.5">
                      {/* 1. HTTP 服务开关卡片 */}
                      <div className="flex items-center justify-between gap-4 rounded-xl border border-[var(--line)] bg-[var(--well)] px-4 py-3">
                        <div className="min-w-0">
                          <div className="flex items-center gap-2">
                            <span className="text-sm font-semibold text-[var(--txt)]">{t("Streamable HTTP 服务")}</span>
                            {info.http_runtime?.running ? (
                              <span className="badge badge-control">{t("运行中")}</span>
                            ) : info.http_runtime?.last_error ? (
                              <span className="badge badge-danger">{t("启动失败")}</span>
                            ) : (
                              <span className="rounded-md bg-[var(--bg2)] px-2 py-0.5 text-[11px] font-medium text-[var(--dim)]">
                                {t("已关闭")}
                              </span>
                            )}
                          </div>
                          <p className="mt-1 text-xs text-[var(--dim)]">
                            {t("启用后由 LifeCycle 托管 Streamable HTTP MCP 端点；保存后才会将上方配置应用到实际监听服务。")}
                          </p>
                        </div>
                        <Switch
                          checked={httpDraft.enabled}
                          onChange={(v) => setHttpDraft((prev) => ({ ...prev, enabled: v }))}
                          label={t("启用 Streamable HTTP 服务")}
                        />
                      </div>

                      {/* 2. 监听配置卡片 */}
                      <div className="rounded-xl border border-[var(--line)] bg-[var(--well)] p-4">
                        <div className="text-xs font-semibold text-[var(--txt)]">{t("监听配置")}</div>
                        <p className="mt-0.5 text-xs text-[var(--dim)]">
                          {t("推荐保留 127.0.0.1，仅允许同一台电脑上的 MCP 客户端连接。")}
                        </p>
                        <div className="mt-3 grid grid-cols-1 gap-3 sm:grid-cols-12">
                          <label className="block sm:col-span-6">
                            <span className="field-label">{t("监听地址")}</span>
                            <input
                              className="input mono h-9 w-full bg-[var(--bg1)] text-xs"
                              value={httpDraft.host}
                              onChange={(e) => setHttpDraft((prev) => ({ ...prev, host: e.target.value }))}
                              placeholder="127.0.0.1"
                            />
                          </label>
                          <label className="block sm:col-span-3">
                            <span className="field-label">{t("端口")}</span>
                            <input
                              type="number"
                              min={1}
                              max={65535}
                              className="input mono h-9 w-full bg-[var(--bg1)] text-xs"
                              value={httpDraft.port}
                              onChange={(e) => setHttpDraft((prev) => ({ ...prev, port: Number(e.target.value) }))}
                            />
                          </label>
                          <label className="block sm:col-span-3">
                            <span className="field-label">{t("MCP 路径")}</span>
                            <input
                              className="input mono h-9 w-full bg-[var(--bg1)] text-xs"
                              value={httpDraft.path}
                              onChange={(e) => setHttpDraft((prev) => ({ ...prev, path: e.target.value }))}
                              placeholder="/mcp"
                            />
                          </label>
                        </div>
                      </div>

                      {/* 3. 远程访问开关卡片 */}
                      <div className="rounded-xl border border-[var(--line)] bg-[var(--well)] p-4">
                        <div className="flex items-start justify-between gap-4">
                          <div className="min-w-0">
                            <div className="text-xs font-semibold text-[var(--txt)]">{t("远程访问")}</div>
                            <p className="mt-0.5 text-xs text-[var(--dim)]">
                              {t("仅当监听地址不是 127.0.0.1 或 ::1 时需要。开启后自动启用 Bearer Token 鉴权，并支持 Host / Origin 白名单。")}
                            </p>
                          </div>
                          <Switch
                            checked={httpDraft.remote_access}
                            onChange={toggleRemoteAccess}
                            label={t("开启远程访问")}
                          />
                        </div>

                        {httpDraft.remote_access ? (
                          <div className="mt-3 space-y-2.5 border-t border-[var(--line)] pt-3">
                            <label className="block">
                              <span className="field-label">{t("允许的 Host / Origin 白名单（可选，逗号分隔）")}</span>
                              <input
                                className="input mono h-9 w-full bg-[var(--bg1)] text-xs"
                                value={httpDraft.allowed_hosts}
                                onChange={(e) => setHttpDraft((prev) => ({ ...prev, allowed_hosts: e.target.value }))}
                                placeholder="192.168.1.10:39518, my-dev.local"
                              />
                            </label>
                          </div>
                        ) : (
                          <div className="mt-3 rounded-lg border border-[var(--line)]/70 bg-[var(--bg2)]/40 px-3 py-2 text-xs text-[var(--dim)]">
                            {t("未开启远程访问时，无需配置白名单与 Bearer Token。")}
                          </div>
                        )}
                      </div>

                      {/* 4. 保存并应用操作栏 */}
                      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--line)] bg-[var(--bg2)]/40 px-4 py-2.5">
                        <span className="text-xs text-[var(--mut)]">
                          {info.http_runtime?.last_error ? (
                            <span className="text-[var(--red)]">{info.http_runtime.last_error}</span>
                          ) : (
                            t("保存后会根据开关状态启动、重启或停止服务，并更新下方接入信息。")
                          )}
                        </span>
                        <button
                          type="button"
                          className="btn btn-primary btn-sm h-8 px-3.5!"
                          disabled={savingHttp || !httpDirty}
                          onClick={saveHttpConfig}
                        >
                          {savingHttp ? <span className="spinner" /> : <Icon name="save" size={12} />}
                          <span>{t("保存并应用")}</span>
                        </button>
                      </div>

                      {/* 5. 已生效的客户端接入信息（服务地址 + 远程访问时的 Bearer Token） */}
                      <div className="rounded-xl border border-[var(--line)] bg-[var(--well)] p-4 space-y-3">
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-2">
                            <span className={`dot ${info.http_runtime?.running ? "dot-running" : "dot-idle"}`} />
                            <span className="text-xs font-semibold text-[var(--txt)]">{t("已生效的客户端接入信息")}</span>
                          </div>
                          {conns && (
                            <span className="mono text-[11px] text-[var(--dim)]">
                              {t("活跃会话: HTTP {h} · stdio {s}", { h: conns.http, s: conns.stdio })}
                            </span>
                          )}
                        </div>

                        <div>
                          <div className="field-label">{t("服务地址")}</div>
                          <div className="flex items-center gap-2">
                            <div className="well mono flex h-9 min-w-0 flex-1 items-center overflow-x-auto bg-[var(--bg1)] px-3 text-xs text-[var(--txt)] select-all">
                              {info.endpoint}
                            </div>
                            <button
                              type="button"
                              className="btn h-9 w-9 flex-none justify-center bg-[var(--bg1)] p-0!"
                              title={t("复制服务地址")}
                              onClick={() => copy(info.endpoint, "endpoint")}
                            >
                              <Icon name={copied === "endpoint" ? "check" : "copy"} size={14} />
                            </button>
                          </div>
                        </div>

                        {info.http_config?.remote_access && (
                          <div>
                            <div className="flex items-center justify-between">
                              <span className="field-label">{t("Bearer Token")}</span>
                              <button
                                type="button"
                                className="btn btn-sm btn-ghost h-6 px-2! text-[11px]"
                                disabled={rotatingToken}
                                onClick={rotateToken}
                              >
                                {rotatingToken ? <span className="spinner" /> : <Icon name="refresh" size={11} />}
                                <span>{t("轮换 Token")}</span>
                              </button>
                            </div>
                            <div className="flex items-center gap-2">
                              <div className="well mono flex h-9 min-w-0 flex-1 items-center overflow-x-auto bg-[var(--bg1)] px-3 text-xs text-[var(--txt)] select-all">
                                {info.http_config.bearer_token}
                              </div>
                              <button
                                type="button"
                                className="btn h-9 w-9 flex-none justify-center bg-[var(--bg1)] p-0!"
                                title={t("复制 Bearer Token")}
                                onClick={() => copy(info.http_config.bearer_token, "bearer-token")}
                              >
                                <Icon name={copied === "bearer-token" ? "check" : "copy"} size={14} />
                              </button>
                            </div>
                            <p className="mt-1 text-[11px] text-[var(--dim)]">
                              {t("将此值作为客户端的 HTTP Authorization: Bearer 凭证。")}
                            </p>
                          </div>
                        )}

                        {/* 通用 HTTP 客户端配置（统一一份，不重复堆叠各客户端） */}
                        <div className="border-t border-[var(--line)] pt-3">
                          <div className="flex items-center justify-between">
                            <span className="text-xs font-semibold text-[var(--txt)]">{t("通用 HTTP 客户端配置")}</span>
                            <button
                              type="button"
                              className="btn btn-sm h-7 bg-[var(--bg1)] px-2.5!"
                              onClick={() => copy(genericHttpSnippet, "generic-http")}
                            >
                              <Icon name={copied === "generic-http" ? "check" : "copy"} size={12} />
                              <span>{copied === "generic-http" ? t("已复制") : t("复制")}</span>
                            </button>
                          </div>
                          <pre className="mono mt-2 overflow-auto rounded-lg border border-[var(--line)] bg-[var(--bg1)] p-3.5 text-xs leading-5 text-[var(--txt)]">
                            {genericHttpSnippet}
                          </pre>
                          <p className="mt-1.5 text-[11px] text-[var(--dim)]">
                            {t("客户端字段名称不同，请保留 URL 与 Authorization 值。")}
                          </p>
                        </div>
                      </div>
                    </div>
                  ) : (
                    <>
                      {/* 状态摘要 2 列卡片（stdio 模式） */}
                      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                        <div className="rounded-xl border border-[var(--line)] bg-[var(--well)] px-3.5 py-2.5">
                          <div className="text-[11px] font-medium text-[var(--dim)]">{t("运行方式")}</div>
                          <div className="mt-1 flex items-center gap-2">
                            <span className={`dot ${info.stdio.available ? "dot-running" : "dot-crashed"}`} />
                            <span className="mono text-sm font-semibold text-[var(--txt)]">
                              {info.stdio.kind === "bundled"
                                ? t("内置于 App (--mcp-stdio)")
                                : t("独立二进制 (lifecycle-mcp)")}
                            </span>
                          </div>
                        </div>
                        <div className="rounded-xl border border-[var(--line)] bg-[var(--well)] px-3.5 py-2.5">
                          <div className="text-[11px] font-medium text-[var(--dim)]">{t("可见工具与活跃连接")}</div>
                          <div className="mt-1 flex items-center justify-between gap-2">
                            <span className="mono text-sm font-semibold text-[var(--txt)]">
                              {t("{a}/{b} 工具", { a: effective.length, b: info.tools.length })}
                            </span>
                            {conns && (
                              <span className="mono text-xs text-[var(--mut)]">
                                {t("HTTP {h} · stdio {s}", { h: conns.http, s: conns.stdio })}
                              </span>
                            )}
                          </div>
                        </div>
                      </div>

                      <div className="space-y-3">
                        <div>
                          <div className="field-label">{t("命令路径")}</div>
                          <div className="flex items-center gap-2">
                            <input
                              type="text"
                              readOnly
                              value={info.stdio.command}
                              onFocus={(e) => e.target.select()}
                              className="input mono h-9 min-w-0 flex-1 bg-[var(--well)] text-xs text-[var(--txt)]"
                            />
                            <button
                              type="button"
                              className="btn h-9 w-9 flex-none justify-center p-0!"
                              title={t("复制命令路径")}
                              onClick={() => copy(info.stdio.command, "stdio-bin")}
                            >
                              <Icon name={copied === "stdio-bin" ? "check" : "copy"} size={14} />
                            </button>
                          </div>
                        </div>
                        <div>
                          <div className="flex items-center justify-between">
                            <span className="field-label">{t("完整启动命令")}</span>
                            <button
                              type="button"
                              className="btn btn-sm btn-ghost h-6 px-2! text-[11px]"
                              title={t("复制完整命令")}
                              onClick={() => copy(stdioFullCmd, "stdio-full")}
                            >
                              <Icon name={copied === "stdio-full" ? "check" : "copy"} size={12} />
                              <span>{copied === "stdio-full" ? t("已复制") : t("复制")}</span>
                            </button>
                          </div>
                          <div className="well mono max-h-32 overflow-y-auto px-3 py-2.5 text-xs leading-5 break-all whitespace-pre-wrap text-[var(--txt)] select-all">
                            {stdioFullCmd}
                          </div>
                          <p className="mt-1.5 text-xs text-[var(--dim)]">
                            {t("配置中已注入当前 PATH，确保从 GUI 客户端拉起时能找到 node / npm / cargo。")}
                            {!info.stdio.available && (
                              <span className="text-[var(--red)]"> {t("未找到可执行文件，请先构建。")}</span>
                            )}
                          </p>
                        </div>
                      </div>
                    </>
                  )}

                  {/* 探针测试结果（按需出现） */}
                  {(probe || probeError) && (
                    <div className="rounded-xl border border-[var(--line)] bg-[var(--well)] p-3.5">
                      {probe ? (
                        <>
                          <div className="flex items-center gap-2">
                            <span className="dot dot-running" />
                            <span className="text-xs font-semibold text-[var(--grn)]">{t("连接正常")}</span>
                            <span className="mono text-xs text-[var(--mut)]">{probe.ms}ms</span>
                            <span className="mono text-xs text-[var(--dim)]">
                              · {probe.serverInfo.name ?? "lifecycle"} {probe.serverInfo.version ?? ""} ({probe.protocol})
                            </span>
                            <span className="flex-1" />
                            <button className="btn btn-sm btn-ghost" onClick={() => setProbe(null)} aria-label={t("关闭")}>
                              <Icon name="x" size={12} />
                            </button>
                          </div>
                          {probeDiff && (probeDiff.missing.length > 0 || probeDiff.extra.length > 0) && (
                            <p className="mt-2 flex items-start gap-1.5 text-xs text-[var(--amb)]">
                              <Icon name="warn" size={12} className="mt-0.5 flex-none" />
                              <span>
                                {t("与当前白名单不一致（{a} 缺失 / {b} 多余）。已连接的客户端需重开会话才会刷新。", {
                                  a: probeDiff.missing.length,
                                  b: probeDiff.extra.length,
                                })}
                              </span>
                            </p>
                          )}
                        </>
                      ) : (
                        <div className="flex items-start gap-2 text-xs text-[var(--red)]">
                          <Icon name="warn" size={14} className="mt-0.5 flex-none" />
                          <div className="min-w-0 flex-1">
                            <div className="font-semibold">{t("连接失败")}</div>
                            <div className="mono mt-0.5 break-all text-[var(--mut)]">{probeError}</div>
                          </div>
                          <button className="btn btn-sm btn-ghost" onClick={() => setProbeError(null)} aria-label={t("关闭")}>
                            <Icon name="x" size={12} />
                          </button>
                        </div>
                      )}
                    </div>
                  )}

                  {/* 核心区：仅本地 stdio 模式展示多客户端横向标签（HTTP 已统一为上方通用配置） */}
                  {mode === "stdio" && (
                    <div className="border-t border-[var(--line)] pt-4">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="text-sm font-semibold text-[var(--txt)]">{t("MCP 配置")}</div>
                        <span className="badge badge-read">stdio</span>
                      </div>
                      <p className="mt-1 text-xs leading-5 text-[var(--dim)]">
                        {t("工具白名单和权限由 LifeCycle 统一控制并对所有 MCP 客户端立即生效；以下配置仅包含启动本地 stdio MCP 所需的参数。")}
                      </p>

                      {/* 横向客户端切换条 */}
                      <div className="mt-3 flex items-center gap-1 overflow-x-auto rounded-xl border border-[var(--line)] bg-[var(--bg2)]/60 p-1">
                        {stdioClients.map((c) => {
                          const isSel = activeClient?.id === c.id;
                          return (
                            <button
                              key={c.id}
                              type="button"
                              onClick={() => setSelectedClientId(c.id)}
                              className={`flex flex-none items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs whitespace-nowrap transition-all ${
                                isSel
                                  ? "bg-[var(--bg1)] font-semibold text-[var(--txt)] shadow-xs"
                                  : "text-[var(--mut)] hover:bg-[var(--bg1)]/50 hover:text-[var(--txt)]"
                              }`}
                            >
                              {c.configured && <span className="dot dot-running !h-1.5 !w-1.5" />}
                              <span>{c.name}</span>
                            </button>
                          );
                        })}
                      </div>

                      {/* 选中客户端的代码展示框 + 右上角浮动复制按钮 + 底部快捷写入/下载 */}
                      {activeClient && (
                        <div className="mt-3 space-y-2.5">
                          <div className="relative overflow-hidden rounded-xl border border-[var(--line)] bg-[var(--well)]">
                            <button
                              type="button"
                              className="btn btn-sm absolute right-2.5 top-2.5 z-10 h-7 bg-[var(--bg1)]/90 px-2!"
                              title={t("复制配置片段")}
                              onClick={() => copy(activeClient.snippet_stdio, `stdio-${activeClient.id}`)}
                            >
                              <Icon name={copied === `stdio-${activeClient.id}` ? "check" : "copy"} size={12} />
                              <span>{copied === `stdio-${activeClient.id}` ? t("已复制") : t("复制")}</span>
                            </button>
                            <pre className="mono max-h-72 overflow-auto p-4 pr-20 text-xs leading-5 text-[var(--txt)]">
                              {activeClient.snippet_stdio}
                            </pre>
                          </div>

                          {/* 客户端元信息与一键写入/下载栏 */}
                          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                              {activeClient.configured ? (
                                <span className="badge badge-control">
                                  <Icon name="check" size={10} />
                                  {t("已接入")}
                                </span>
                              ) : activeClient.exists ? (
                                <span className="badge badge-read">{t("已有配置")}</span>
                              ) : activeClient.installed ? (
                                <span className="badge badge-build">{t("未配置")}</span>
                              ) : null}

                              {activeClient.path && (
                                <span className="mono truncate text-[11px] text-[var(--dim)]" title={activeClient.path}>
                                  {activeClient.path}
                                </span>
                              )}
                            </div>

                            <div className="flex flex-none items-center gap-1.5">
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => {
                                  const ext =
                                    activeClient.id === "codex"
                                      ? "toml"
                                      : activeClient.id === "deepseek"
                                        ? "yaml"
                                        : "json";
                                  downloadText(
                                    `lifecycle-mcp-${activeClient.id}.${ext}`,
                                    activeClient.snippet_stdio,
                                    ext === "json" ? "application/json" : "text/plain"
                                  );
                                }}
                              >
                                <Icon name="download" size={12} />
                                <span>{t("下载")}</span>
                              </button>
                              {activeClient.can_write &&
                                (activeClient.configured ? (
                                  <button
                                    type="button"
                                    className="btn btn-sm btn-soft-red"
                                    disabled={busyClient === activeClient.id}
                                    onClick={() => writeClient(activeClient, "remove")}
                                  >
                                    <Icon name="trash" size={12} />
                                    <span>{t("移除配置")}</span>
                                  </button>
                                ) : (
                                  <button
                                    type="button"
                                    className="btn btn-sm btn-primary"
                                    disabled={busyClient === activeClient.id}
                                    onClick={() => writeClient(activeClient, "write")}
                                  >
                                    {busyClient === activeClient.id ? (
                                      <span className="spinner" />
                                    ) : (
                                      <Icon name="save" size={12} />
                                    )}
                                    <span>{t("一键写入配置")}</span>
                                  </button>
                                ))}
                            </div>
                          </div>

                          <p className="flex items-start gap-1.5 text-xs leading-5 text-[var(--dim)]">
                            <Icon name="info" size={12} className="mt-0.5 flex-none" />
                            <span>{clientNote(activeClient)}</span>
                          </p>
                        </div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            ) : (
              /* 权限管理 / 工具白名单 Tab */
              <>
                <div className="min-h-0 flex-1 overflow-y-auto p-4 sm:p-6">
                  <div className="mx-auto max-w-4xl space-y-4">
                    {/* 传输策略与快速预设 */}
                    <div className="rounded-xl border border-[var(--line)] bg-[var(--well)] p-3.5 sm:p-4">
                      <div className="flex flex-wrap items-start gap-4">
                        <div>
                          <div className="field-label">{t("传输方式")}</div>
                          <Segmented
                            value={transport}
                            onChange={setTransport}
                            options={[
                              { value: "http", label: "Streamable HTTP", icon: "link", title: t("连接常驻 Streamable HTTP 服务") },
                              { value: "stdio", label: "stdio", icon: "terminal", title: t("客户端拉起本地进程") },
                              { value: "both", label: t("两者"), icon: "grid", title: t("同时声明两种传输") },
                            ]}
                          />
                        </div>
                        <div className="min-w-[160px] flex-1">
                          <div className="field-label">{t("快速预设")}</div>
                          <div className="flex flex-wrap gap-1.5">
                            {info.presets.map((p) => (
                              <button key={p.id} className="btn btn-sm" title={presetDesc(p)} onClick={() => applyPreset(p)}>
                                {presetName(p)}
                              </button>
                            ))}
                          </div>
                        </div>
                      </div>
                      <p className="mt-3 flex items-start gap-1.5 text-xs leading-5 text-[var(--dim)]">
                        <Icon name="info" size={12} className="mt-0.5 flex-none" />
                        <span>{t("全局唯一白名单：保存到 {path}，对所有项目生效；新的 MCP 会话立即生效。", { path: info.policy_path })}</span>
                      </p>
                    </div>

                    {/* 工具列表 */}
                    <div className="rounded-xl border border-[var(--line)] bg-[var(--bg1)]">
                      <div className="flex flex-wrap items-center gap-2 border-b border-[var(--line)] px-3.5 py-2.5">
                        <Icon name="shield" size={15} className="text-[var(--grn)]" />
                        <h2 className="text-sm font-semibold">{t("工具白名单")}</h2>
                        <span className="mono text-xs text-[var(--mut)]">
                          {t("AI 可见 {a}/{b}", { a: effective.length, b: info.tools.length })}
                        </span>
                        <span className="flex-1" />
                        <button className="btn btn-sm btn-ghost" onClick={() => setPicked(new Set(info.tools.map((x) => x.name)))}>
                          {t("全选")}
                        </button>
                        <button className="btn btn-sm btn-ghost" onClick={() => setPicked(new Set())}>
                          {t("清空")}
                        </button>
                      </div>

                      {picked.size === 0 && (
                        <div className="mx-3.5 mt-3 flex items-start gap-2 rounded-lg border border-[var(--amb)] bg-[var(--amb-soft)] px-3 py-2 text-xs leading-5 text-[var(--amb)]">
                          <Icon name="warn" size={13} className="mt-0.5 flex-none" />
                          <span>{t("空白名单会回退到默认策略（除 reload_config 外全部开放）。请至少勾选一个工具后再保存。")}</span>
                        </div>
                      )}

                      <div className="p-2">
                        {grouped.map((g) => {
                          const names = g.tools.map((x) => x.name);
                          const all = names.every((n) => picked.has(n));
                          const some = names.some((n) => picked.has(n));
                          return (
                            <div key={g.name}>
                              <div className="mt-1 flex items-center gap-2 px-2 py-1">
                                <Checkbox
                                  size="sm"
                                  tone="vio"
                                  checked={all}
                                  indeterminate={some && !all}
                                  onChange={() => toggleGroup(g)}
                                  title={t("全选「{group}」", { group: t(g.name) })}
                                />
                                <Icon name={GROUP_ICON[g.name] ?? "grid"} size={12} className="text-[var(--dim)]" />
                                <span className="text-[11px] font-semibold uppercase tracking-wider text-[var(--dim)]">
                                  {t(g.name)}
                                </span>
                                <span className="text-[11px] text-[var(--dim)]">
                                  {names.filter((n) => picked.has(n)).length}/{names.length}
                                </span>
                              </div>
                              {g.tools.map((tool) => (
                                <div className="cb-row" key={tool.name}>
                                  <Checkbox
                                    size="lg"
                                    tone={TONE_OF[tool.risk]}
                                    checked={picked.has(tool.name)}
                                    onChange={() => toggle(tool.name)}
                                    title={toolSummary(tool)}
                                  />
                                  <div className="min-w-0 flex-1">
                                    <div className="flex flex-wrap items-center gap-2">
                                      <span className="mono text-[13px]">{tool.name}</span>
                                      <span className={`badge badge-${tool.risk}`}>{t(`risk.${tool.risk}`)}</span>
                                      {!tool.default_exposed && (
                                        <span className="text-[11px] text-[var(--dim)]">{t("默认不暴露")}</span>
                                      )}
                                    </div>
                                    <div className="truncate text-xs text-[var(--mut)]" title={toolSummary(tool)}>
                                      {toolSummary(tool)}
                                    </div>
                                  </div>
                                </div>
                              ))}
                            </div>
                          );
                        })}
                      </div>

                      <div className="border-t border-[var(--line)] px-3.5 py-2.5">
                        <button
                          type="button"
                          className="flex items-center gap-1.5 text-xs font-medium text-[var(--mut)] hover:text-[var(--txt)]"
                          onClick={() => setShowPolicyPreview((v) => !v)}
                        >
                          <Icon name={showPolicyPreview ? "down" : "right"} size={12} />
                          <span>{t("预览将写入的配置 JSON")}</span>
                        </button>
                        {showPolicyPreview && (
                          <pre className="well mono mt-2 whitespace-pre-wrap break-all p-3 text-xs leading-5 text-[var(--mut)]">
                            {policyPreview}
                          </pre>
                        )}
                      </div>
                    </div>
                  </div>
                </div>

                {dirty && (
                  <div className="flex flex-wrap items-center gap-2 border-t border-[var(--line)] bg-[var(--bg2)] px-3 py-2 sm:gap-3 sm:px-5 sm:py-2.5">
                    <span className="dot dot-starting" />
                    <span className="text-sm">{t("白名单有未保存的更改")}</span>
                    <span className="mono text-xs text-[var(--mut)]">{t("{n} 工具", { n: effective.length })}</span>
                    <span className="flex-1" />
                    <button className="btn btn-sm" onClick={resetPolicy}>
                      {t("放弃")}
                    </button>
                    <button className="btn btn-sm btn-primary" disabled={saving || picked.size === 0} onClick={save}>
                      {saving ? <span className="spinner" /> : <Icon name="save" size={12} />}
                      {t("保存白名单")}
                    </button>
                  </div>
                )}
              </>
            )
          ) : (
            !loadError && (
              <div className="flex flex-1 items-center justify-center text-[var(--dim)]">{t("加载中…")}</div>
            )
          )}
        </div>
      </div>

      {/* MCP 指南弹窗（AI Prompt 快捷复制 + 7 大核心按钮映射） */}
      {showGuide && (
        <Modal
          title={t("MCP 使用指南与 AI 话术")}
          icon="sparkles"
          tone="blu"
          width={680}
          onClose={() => setShowGuide(false)}
          footer={
            <button type="button" className="btn btn-primary" onClick={() => setShowGuide(false)}>
              {t("知道了")}
            </button>
          }
        >
          <div className="space-y-4">
            <p className="text-xs leading-5 text-[var(--mut)]">
              {t("任何外部 AI（Cursor、Claude Code、Codex、Windsurf 等）接入后，均可直接读取 LifeCycle 的系统指引，自动探测并配置服务的全部命令。")}
            </p>

            <div className="space-y-2">
              <div className="field-label">{t("你可以直接对 AI 说（点击复制）：")}</div>
              {[
                {
                  label: t("配置新项目 (Onboard)"),
                  text: t("给 LifeCycle 配置一下当前项目，自动探测技术栈，配置启动/快速/停止/重启/三档编译全部 7 个按钮命令，并验证编译。"),
                },
                {
                  label: t("补全 7 按钮命令 (Configure)"),
                  text: t("检查并为该服务配置完整的 7 大动作按钮命令：启动 (start_command)、快速启动 (fast_start_command)、停止、重启、快速编译、部分编译、全量编译及端口。"),
                },
                {
                  label: t("故障诊断与自愈 (Diagnose)"),
                  text: t("读取 LifeCycle 当前服务日志，排查为什么启动报错或编译失败，并帮我修复。"),
                },
              ].map((item, idx) => (
                <div
                  key={idx}
                  className="group flex cursor-pointer items-start justify-between gap-2 rounded-lg border border-[var(--line)] bg-[var(--well)] p-2.5 transition-colors hover:border-[var(--blu)]"
                  onClick={() => copy(item.text, `prompt-${idx}`)}
                  title={t("点击复制此 Prompt")}
                >
                  <div className="min-w-0">
                    <span className="text-[11px] font-semibold text-[var(--blu)]">{item.label}</span>
                    <div className="mt-0.5 text-xs leading-relaxed text-[var(--txt)]">{item.text}</div>
                  </div>
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost flex-none p-1 opacity-70 group-hover:opacity-100"
                  >
                    <Icon name={copied === `prompt-${idx}` ? "check" : "copy"} size={12} />
                  </button>
                </div>
              ))}
            </div>

            <div>
              <div className="field-label">{t("7 大核心按钮与 MCP 参数映射对照：")}</div>
              <div className="mt-1.5 overflow-hidden rounded-lg border border-[var(--line)] bg-[var(--well)] text-[11px]">
                <table className="w-full text-left">
                  <thead className="border-b border-[var(--line)] bg-[var(--bg2)]/60 text-[var(--dim)]">
                    <tr>
                      <th className="px-2.5 py-1.5 font-semibold">{t("UI 按钮")}</th>
                      <th className="px-2.5 py-1.5 font-semibold">{t("MCP 字段 (configure_service)")}</th>
                      <th className="px-2.5 py-1.5 font-semibold">{t("说明")}</th>
                    </tr>
                  </thead>
                  <tbody className="mono divide-y divide-[var(--line)]/60 text-[var(--txt)]">
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--grn)]">{t("启动")}</td>
                      <td className="px-2.5 py-1">start_command</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("正式启动服务并等待就绪")}</td>
                    </tr>
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--amb)]">{t("快速")}</td>
                      <td className="px-2.5 py-1">fast_start_command</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("跳过检查/轻量拉起")}</td>
                    </tr>
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--red)]">{t("停止")}</td>
                      <td className="px-2.5 py-1">stop_command</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("自定义停机脚本 (默认 SIGTERM)")}</td>
                    </tr>
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--amb)]">{t("重启")}</td>
                      <td className="px-2.5 py-1">restart_command</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("自定义重启命令")}</td>
                    </tr>
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--blu)]">{t("快速编译")}</td>
                      <td className="px-2.5 py-1">compile_quick</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("增量类型/语法检查 (最高频)")}</td>
                    </tr>
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--mut)]">{t("部分")}</td>
                      <td className="px-2.5 py-1">compile_partial</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("指定模块编译 (支持 {targets})")}</td>
                    </tr>
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--txt)]">{t("全量")}</td>
                      <td className="px-2.5 py-1">compile_full</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("完整构建/发布前编译")}</td>
                    </tr>
                    <tr>
                      <td className="px-2.5 py-1 font-semibold text-[var(--cyn)]">{t("端口")}</td>
                      <td className="px-2.5 py-1">ready_port</td>
                      <td className="px-2.5 py-1 text-[var(--dim)]">{t("服务监听端口 (用于就绪探针与自愈)")}</td>
                    </tr>
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        </Modal>
      )}
    </div>
  );
}
