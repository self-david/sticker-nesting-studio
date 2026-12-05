import { useCallback, useEffect, useRef, useState } from "react";
import type { AiKeyCheck, AiKeyInfo, AiStatus } from "../types";
import {
  aiAddKey,
  aiRemoveKey,
  aiReorderKeys,
  aiSetModels,
  aiStatus,
  aiTestKey,
  aiUpdateKey,
  isTauri,
} from "../lib/api";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useI18n } from "../lib/i18n";
import { fmtBytes } from "../lib/format";
import {
  publishConnect,
  publishDeploy,
  publishPreview,
  publishDomain,
  publishDomainCheck,
  publishDomains,
  publishDomainUse,
  publishOpenCloudflare,
  publishOrderLink,
  publishSave,
  publishStatus,
  publishZones,
  type PublishDomain,
  type PublishStatus,
  type PublishZone,
} from "../lib/publish";
import {
  checkForUpdate,
  forgetUpdateCheck,
  getVersion,
  installUpdate,
  type Update,
} from "../lib/updater";

interface KeyRowProps {
  info: AiKeyInfo;
  index: number;
  total: number;
  busy: boolean;
  check: AiKeyCheck | null;
  testing: boolean;
  onTest: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onMove: (index: number, delta: number) => void;
  onRemove: (id: string) => void;
}

function KeyRow({
  info,
  index,
  total,
  busy,
  check,
  testing,
  onTest,
  onRename,
  onMove,
  onRemove,
}: KeyRowProps) {
  const { t } = useI18n();
  const [draft, setDraft] = useState(info.name);

  useEffect(() => {
    setDraft(info.name);
  }, [info.name]);

  return (
    <li className="ai-key-row">
      <span className="ai-key-order">{index + 1}</span>
      <input
        className="text-input ai-key-name"
        value={draft}
        disabled={busy}
        aria-label={t("ai.keyNamePlaceholder")}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={() => {
          const name = draft.trim();
          if (name && name !== info.name) onRename(info.id, name);
          else setDraft(info.name);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") (e.target as HTMLInputElement).blur();
        }}
      />
      <span className="ai-key-hint">{info.hint}</span>
      <button
        className={`ai-key-check${check ? ` is-${check.status}` : ""}`}
        onClick={() => onTest(info.id)}
        disabled={busy || testing}
        title={check?.message || t("ai.keyTest")}
      >
        {testing
          ? t("ai.keyTesting")
          : !check
            ? t("ai.keyTest")
            : check.status === "ok"
              ? t("ai.checkOk")
              : check.status === "limited"
                ? t("ai.checkLimited", { s: Math.ceil(check.wait) })
                : check.status === "invalid"
                  ? t("ai.checkInvalid")
                  : t("ai.checkError")}
      </button>
      <div className="ai-key-actions">
        <button
          className="icon-btn"
          disabled={busy || index === 0}
          title={t("ai.keyUp")}
          onClick={() => onMove(index, -1)}
        >
          ↑
        </button>
        <button
          className="icon-btn"
          disabled={busy || index === total - 1}
          title={t("ai.keyDown")}
          onClick={() => onMove(index, 1)}
        >
          ↓
        </button>
        <button
          className="icon-btn"
          disabled={busy}
          title={t("ai.keyRemove")}
          onClick={() => onRemove(info.id)}
        >
          ✕
        </button>
      </div>
    </li>
  );
}

interface ModelFieldProps {
  label: string;
  /** The name saved in ai.json: the source of truth for the input. */
  value: string;
  disabled: boolean;
  /** Resolves `true` when the new name was stored; `false` puts the old one back. */
  onSave: (value: string) => Promise<boolean>;
}

function ModelField({ label, value, disabled, onSave }: ModelFieldProps) {
  const [draft, setDraft] = useState(value);

  useEffect(() => {
    setDraft(value);
  }, [value]);

  // Empty is a valid choice: Rust puts that role back on its default model.
  const commit = async () => {
    const next = draft.trim();
    if (next === value) {
      setDraft(value);
      return;
    }
    if (!(await onSave(next))) setDraft(value);
  };

  return (
    <label className="field">
      <span className="field-label">{label}</span>
      <input
        className="text-input"
        value={draft}
        disabled={disabled}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => setDraft(e.target.value)}
        onBlur={() => void commit()}
        onKeyDown={(e) => {
          if (e.key === "Enter") (e.target as HTMLInputElement).blur();
        }}
      />
    </label>
  );
}

/** Settings card: asks GitHub for a newer release and installs it in place. */
function UpdateCard() {
  const { t } = useI18n();
  const [version, setVersion] = useState("");
  const [update, setUpdate] = useState<Update | null>(null);
  // The instance behind the state above, so it can be closed from a callback
  // instead of from inside a state updater.
  const liveUpdate = useRef<Update | null>(null);
  const [state, setState] = useState<"idle" | "checking" | "current" | "available" | "installing">(
    "idle",
  );
  const [percent, setPercent] = useState(0);
  const [error, setError] = useState<string | null>(null);

  const look = useCallback(async (force: boolean) => {
    setState("checking");
    setError(null);
    try {
      if (force) forgetUpdateCheck();
      const found = await checkForUpdate();
      // An Update holds a resource on the Rust side until it is installed, so
      // the previous answer is released before this one takes its place.
      if (liveUpdate.current && liveUpdate.current !== found) void liveUpdate.current.close();
      liveUpdate.current = found;
      setUpdate(found);
      setState(found ? "available" : "current");
    } catch (err) {
      setError(String(err));
      setState("idle");
    }
  }, []);

  useEffect(() => {
    if (!isTauri) return;
    let cancelled = false;
    getVersion()
      .then((next) => {
        if (!cancelled) setVersion(next);
      })
      // The version is only a label: a failure leaves it empty.
      .catch(() => {});
    void look(false);
    return () => {
      cancelled = true;
    };
  }, [look]);

  const install = async () => {
    if (!update) return;
    setState("installing");
    setError(null);
    setPercent(0);
    try {
      await installUpdate(update, setPercent);
    } catch (err) {
      setError(String(err));
      setState("available");
    }
  };

  return (
    <section className="config-card">
      <h2>{t("update.title")}</h2>
      <span className="muted small">{t("update.note")}</span>
      <div className="ai-key-add">
        <span className="ai-key-hint">{t("update.current", { version: version || "—" })}</span>
        <button
          className="ghost-btn"
          onClick={() => void look(true)}
          disabled={state === "checking" || state === "installing"}
        >
          {state === "checking" ? t("update.checking") : t("update.check")}
        </button>
        {update && state !== "installing" && (
          <button className="primary-btn" onClick={() => void install()}>
            {t("update.install")}
          </button>
        )}
      </div>
      {state === "current" && <span className="muted small">{t("update.none")}</span>}
      {state === "available" && update && (
        <span className="ai-status">{t("update.available", { version: update.version })}</span>
      )}
      {state === "installing" && (
        <span className="ai-status warn">{t("update.installing", { percent })}</span>
      )}
      {error && <span className="err">{t("update.error", { message: error })}</span>}
    </section>
  );
}

type PhaseState = "ok" | "warn" | "bad";

/** One line of the status strip: is this phase fine, pending or failing? */
function Phase({ label, state, text }: { label: string; state: PhaseState; text: string }) {
  return (
    <li className={`publish-phase ${state}`}>
      <span className="publish-phase-dot" aria-hidden="true">
        {state === "ok" ? "✓" : state === "bad" ? "✕" : "•"}
      </span>
      <span className="publish-phase-label">{label}</span>
      <span className="publish-phase-text">{text}</span>
    </li>
  );
}

/**
 * Settings card: the whole publishing flow on Cloudflare Pages, in the four
 * steps it takes: connect, domain, publish and the group links. It is written
 * for a first-timer: every button opens the right Cloudflare page, and every
 * field says exactly what to copy and where to paste it.
 */
function PublishCard({
  onOrder,
}: {
  /** Adds the stickers a site group link asks for, with their quantities. */
  onOrder: (items: { stickerId: string; qty: number }[]) => void;
}) {
  const { t, locale } = useI18n();
  const [status, setStatus] = useState<PublishStatus | null>(null);
  const [accountId, setAccountId] = useState("");
  const [project, setProject] = useState("");
  const [title, setTitle] = useState("");
  const [domain, setDomain] = useState("");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState<
    "save" | "deploy" | "domain" | "domainAdd" | "domainUse" | "check" | "preview" | null
  >(null);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [orderText, setOrderText] = useState("");
  const [orderBusy, setOrderBusy] = useState(false);
  const [cloudflareBusy, setCloudflareBusy] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [zones, setZones] = useState<PublishZone[]>([]);
  const [zoneChoice, setZoneChoice] = useState("");
  const [subdomain, setSubdomain] = useState("stickers");
  const [zoneError, setZoneError] = useState<string | null>(null);
  const [domains, setDomains] = useState<PublishDomain[]>([]);
  const [newDomain, setNewDomain] = useState("");
  const [failed, setFailed] = useState<"account" | "domain" | "publish" | "link" | null>(null);
  const [linkOk, setLinkOk] = useState(false);

  const applyStatus = (next: PublishStatus) => {
    setStatus(next);
    setAccountId(next.accountId);
    setProject(next.project);
    setTitle(next.title);
    setDomain(next.domain);
    setError(null);
  };

  useEffect(() => {
    if (!isTauri) return;
    let cancelled = false;
    publishStatus()
      .then((next) => {
        if (cancelled) return;
        applyStatus(next);
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // The Cloudflare window reports the token the moment it is created; the
  // backend stores it and reads the Account ID from `GET /accounts`.
  useEffect(() => {
    if (!isTauri) return;
    let disposed = false;
    const offToken = listen<string>("cloudflare-token", (event) => {
      if (disposed) return;
      void (async () => {
        setConnecting(true);
        setError(null);
        try {
          const next = await publishConnect(event.payload);
          applyStatus(next);
          setFailed(null);
          setNote(next.accountId ? t("publish.connected") : t("publish.connectedNoAccount"));
          // A new token may finally see the domains: reload the list here, since
          // the account id does not change and the effect would not run again.
          void loadZones(next.domain);
        } catch (err) {
          setFailed("account");
          setError(String(err));
        } finally {
          if (!disposed) setConnecting(false);
        }
      })();
    });
    const offAccount = listen<string>("cloudflare-account", (event) => {
      if (!disposed) setAccountId(event.payload);
    });
    return () => {
      disposed = true;
      void offToken.then((off) => off());
      void offAccount.then((off) => off());
    };
  }, []);

  const openCloudflare = async () => {
    setCloudflareBusy(true);
    setError(null);
    try {
      await publishOpenCloudflare();
      setNote(t("publish.cloudflareOpened"));
    } catch (err) {
      setError(String(err));
    } finally {
      setCloudflareBusy(false);
    }
  };

  // One save for both steps: the same settings the deploy uses.
  const persist = async (): Promise<PublishStatus> => {
    const next = await publishSave({ accountId, project, title, domain, apiToken: token });
    setToken("");
    applyStatus(next);
    return next;
  };

  const save = async () => {
    setBusy("save");
    setNote(null);
    try {
      await persist();
      setFailed(null);
      setNote(t("publish.saved"));
    } catch (err) {
      setFailed("account");
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // Build + upload: Pages keeps the files it already has, so a re-deploy only
  // stores the new stickers and the pages that mention them.
  const deploy = async () => {
    setBusy("deploy");
    setNote(null);
    try {
      await persist();
      const report = await publishDeploy();
      applyStatus(await publishStatus());
      setFailed(null);
      setNote(
        t("publish.deployed", {
          pages: report.pages,
          stickers: report.stickers,
          images: report.images,
          size: fmtBytes(report.bytes),
        }),
      );
    } catch (err) {
      setFailed("publish");
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // Builds the site and serves it on a local port so it can be checked before
  // publishing.
  const preview = async () => {
    setBusy("preview");
    setNote(null);
    try {
      const url = await publishPreview();
      setPreviewUrl(url);
      await browse(url);
      setFailed(null);
      setNote(t("publish.previewOpen"));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // The domains the token can see; an old token without `Zone:Read` says so
  // here and offers to create a new one.
  const loadZones = async (currentDomain: string) => {
    try {
      const list = await publishZones();
      setZones(list);
      setZoneError(null);
      const current = currentDomain;
      const match = list.find(
        (zone) => current === zone.name || current.endsWith(`.${zone.name}`),
      );
      if (match && current) {
        setZoneChoice(match.id);
        setSubdomain(current === match.name ? "" : current.slice(0, -(match.name.length + 1)));
      }
    } catch (err) {
      setZones([]);
      setZoneError(String(err));
    }
  };

  // The domains already attached to the project: the list the card offers.
  const loadDomains = async () => {
    try {
      setDomains(await publishDomains());
    } catch {
      setDomains([]);
    }
  };

  useEffect(() => {
    if (!isTauri || !status?.hasToken) return;
    void loadZones(status?.domain ?? "");
    void loadDomains();
  }, [status?.hasToken, status?.accountId, status?.project]);

  const applyDomain = async () => {
    const zone = zones.find((item) => item.id === zoneChoice);
    const target = zone
      ? subdomain.trim()
        ? `${subdomain.trim().toLowerCase()}.${zone.name}`
        : zone.name
      : domain.trim().toLowerCase();
    if (!target) return;
    setBusy("domain");
    setNote(null);
    try {
      const saved = await publishSave({ accountId, project, title, domain: target, apiToken: "" });
      applyStatus(saved);
      const result = await publishDomain(target, zone?.id ?? "");
      applyStatus(await publishStatus());
      void loadDomains();
      setFailed(null);
      setNote(result.message);
    } catch (err) {
      setFailed("domain");
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // A domain is often approved minutes after it was connected, so this asks
  // Cloudflare again: the site switches to it without publishing.
  const checkDomain = async () => {
    setBusy("check");
    setNote(null);
    try {
      const report = await publishDomainCheck();
      applyStatus(await publishStatus());
      void loadDomains();
      setFailed(null);
      setNote(report.message);
    } catch (err) {
      setFailed("domain");
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // Adds a domain typed in the small form: one input, one button. The zone is
  // only passed when it is picked, so Cloudflare can also create the CNAME.
  const addDomain = async () => {
    const target = newDomain.trim().toLowerCase();
    if (!target) return;
    const zone = zones.find(
      (item) => target === item.name || target.endsWith(`.${item.name}`),
    );
    setBusy("domainAdd");
    setNote(null);
    try {
      const result = await publishDomain(target, zone?.id ?? "");
      applyStatus(await publishStatus());
      setNewDomain("");
      void loadDomains();
      setFailed(null);
      setNote(result.message);
    } catch (err) {
      setFailed("domain");
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // Chooses one of the saved domains for the site, with no deploy.
  const useDomain = async (target: string) => {
    setBusy("domainUse");
    setNote(null);
    try {
      const result = await publishDomainUse(target);
      applyStatus(await publishStatus());
      setFailed(null);
      setNote(result.message);
    } catch (err) {
      setFailed("domain");
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // Reads a group link built by the site; the app owns the sheet it becomes.
  const readOrder = async () => {
    if (!orderText.trim()) return;
    setOrderBusy(true);
    setNote(null);
    try {
      const draft = await publishOrderLink(orderText.trim());
      if (draft.missing.length > 0) {
        setNote(t("publish.orderPartial", { n: draft.missing.length }));
      }
      onOrder(draft.items.map((item) => ({ stickerId: item.stickerId, qty: item.qty })));
      setOrderText("");
      setLinkOk(true);
      setFailed(null);
    } catch (err) {
      setLinkOk(false);
      setFailed("link");
      setError(String(err));
    } finally {
      setOrderBusy(false);
    }
  };

  const host = `${project.trim() || "mi-proyecto"}.pages.dev`;
  const locked = busy !== null;
  const connected = Boolean(status?.hasToken && status.accountId);
  const pickedZone = zones.find((zone) => zone.id === zoneChoice);
  const fqdn = pickedZone
    ? subdomain.trim()
      ? `${subdomain.trim().toLowerCase()}.${pickedZone.name}`
      : pickedZone.name
    : domain.trim().toLowerCase();

  // A real link: the system browser, never a webview stuck inside the app.
  const browse = async (url: string) => {
    if (!url) return;
    try {
      if (isTauri) await openUrl(url);
      else window.open(url, "_blank", "noopener");
    } catch (err) {
      setError(String(err));
    }
  };

  const accountState: PhaseState =
    failed === "account" ? "bad" : status?.hasToken && status.accountId ? "ok" : "warn";
  const domainState: PhaseState =
    failed === "domain" || zoneError ? "bad" : status?.domainOk ? "ok" : "warn";
  const publishState: PhaseState =
    failed === "publish" ? "bad" : status?.lastAt ? "ok" : "warn";
  const linkState: PhaseState = failed === "link" ? "bad" : linkOk ? "ok" : "warn";

  return (
    <section className="config-card">
      <h2>{t("publish.title")}</h2>
      <span className="muted small">{t("publish.note")}</span>

      <ul className="publish-phases">
        <Phase
          label={t("publish.phaseAccount")}
          state={accountState}
          text={
            accountState === "bad"
              ? t("publish.phaseError")
              : accountState === "ok"
                ? t("publish.phaseAccountOk")
                : t("publish.phaseAccountWait")
          }
        />
        <Phase
          label={t("publish.phaseDomain")}
          state={domainState}
          text={
            domainState === "bad"
              ? t("publish.phaseError")
              : status?.domainOk
                ? t("publish.phaseDomainOk", { domain: status.domain })
                : t("publish.phaseDomainWait")
          }
        />
        <Phase
          label={t("publish.phasePublish")}
          state={publishState}
          text={
            publishState === "bad"
              ? t("publish.phaseError")
              : status?.lastAt
                ? t("publish.phasePublishOk", {
                    when: new Date(status.lastAt).toLocaleString(locale),
                  })
                : t("publish.phasePublishWait")
          }
        />
        <Phase
          label={t("publish.phaseLink")}
          state={linkState}
          text={
            linkState === "bad"
              ? t("publish.phaseError")
              : linkOk
                ? t("publish.phaseLinkOk")
                : t("publish.phaseLinkWait")
          }
        />
      </ul>

      {!connected && (
        <div className="publish-step">
          <span className="publish-step-num">1</span>
          <div className="publish-step-body">
            <strong>{t("publish.step1")}</strong>
            <span className="muted small">{t("publish.step1Note")}</span>
            <div className="publish-actions">
              <button
                className="primary-btn publish-cta"
                onClick={() => void openCloudflare()}
                disabled={locked || cloudflareBusy}
              >
                {cloudflareBusy ? t("publish.cloudflareOpening") : t("publish.cloudflareLogin")}
              </button>
            </div>
            <span className="publish-tip">{t("publish.cloudflareNote")}</span>
            {connecting && <span className="ai-status">{t("publish.connecting")}</span>}
          </div>
        </div>
      )}

      {connected && (
      <>
      <div className="publish-step">
        <span className="publish-step-num">1</span>
        <div className="publish-step-body">
          <strong>{t("publish.address")}</strong>
          <div className="publish-actions">
            <input
              className="text-input"
              value={project}
              placeholder={t("publish.projectPlaceholder")}
              spellCheck={false}
              autoComplete="off"
              disabled={locked}
              onChange={(e) => setProject(e.target.value)}
            />
            <span className="publish-url">{`https://${host}`}</span>
          </div>
          {zones.length > 0 && (
            <div className="publish-actions">
              <select
                className="text-input"
                value={zoneChoice}
                disabled={locked}
                onChange={(e) => setZoneChoice(e.target.value)}
              >
                <option value="">{t("publish.zoneNone", { host })}</option>
                {zones.map((zone) => (
                  <option key={zone.id} value={zone.id}>
                    {zone.name}
                  </option>
                ))}
              </select>
              {pickedZone && (
                <>
                  <input
                    className="text-input"
                    value={subdomain}
                    placeholder={t("publish.subPlaceholder")}
                    spellCheck={false}
                    autoComplete="off"
                    disabled={locked}
                    onChange={(e) => setSubdomain(e.target.value)}
                  />
                  <button
                    className="ghost-btn"
                    onClick={() => void applyDomain()}
                    disabled={locked || !project.trim()}
                  >
                    {busy === "domain" ? t("publish.domainBusy") : t("publish.connectDomain")}
                  </button>
                  <span className="publish-url">{`https://${fqdn}`}</span>
                </>
              )}
            </div>
          )}
          <div className="publish-domain">
            <strong className="small">{t("publish.domainsTitle")}</strong>
            <div className="publish-actions">
              <input
                className="text-input"
                value={newDomain}
                placeholder={t("publish.domainAddPlaceholder")}
                spellCheck={false}
                autoComplete="off"
                disabled={locked}
                onChange={(e) => setNewDomain(e.target.value)}
              />
              <button
                className="ghost-btn"
                onClick={() => void addDomain()}
                disabled={locked || !newDomain.trim() || !project.trim()}
              >
                {busy === "domainAdd" ? t("publish.domainAddBusy") : t("publish.domainAdd")}
              </button>
            </div>
            <div className="publish-actions">
              <span className="muted small">{t("publish.domainUse")}</span>
              <select
                className="text-input"
                value={status?.domain ?? ""}
                disabled={locked || domains.length === 0}
                onChange={(e) => void useDomain(e.target.value)}
              >
                <option value="">{t("publish.domainDefault", { host })}</option>
                {domains.map((item) => (
                  <option key={item.name} value={item.name}>
                    {`${item.name} · ${item.status === "active" ? t("publish.domainActive") : item.status}`}
                  </option>
                ))}
                {status?.domain && !domains.some((item) => item.name === status.domain) && (
                  <option value={status.domain}>{status.domain}</option>
                )}
              </select>
            </div>
            {domains.length === 0 && (
              <span className="publish-tip">{t("publish.domainNoneYet")}</span>
            )}
          </div>
          {status?.domain && (
            <div className="publish-actions">
              <span className={`publish-pill ${status.domainOk ? "ok" : "wait"}`}>
                {status.domainOk
                  ? t("publish.domainLive", { domain: status.domain })
                  : t("publish.domainPending", { domain: status.domain })}
              </span>
              <button
                className="ghost-btn"
                onClick={() => void checkDomain()}
                disabled={locked}
              >
                {busy === "check" ? t("publish.domainChecking") : t("publish.domainCheck")}
              </button>
              {!status.domainOk && (
                <span className="publish-tip">{t("publish.domainPendingHint")}</span>
              )}
            </div>
          )}
          {zoneError && (
            <div className="publish-actions">
              <span className="publish-tip">{zoneError}</span>
              <button className="publish-link" onClick={() => void openCloudflare()}>
                {t("publish.reconnect")}
              </button>
            </div>
          )}
        </div>
      </div>

      <div className="publish-step">
        <span className="publish-step-num">2</span>
        <div className="publish-step-body">
          <div className="publish-step-head">
            <strong>{t("publish.step3")}</strong>
            <span
              className={`publish-pill ${
                busy === "deploy" ? "busy" : status?.lastAt ? "ok" : "wait"
              }`}
            >
              {busy === "deploy"
                ? t("publish.stateDeploying")
                : status?.lastAt
                  ? t("publish.stateLive")
                  : t("publish.stateDraft")}
            </span>
          </div>
          <span className="muted small">{t("publish.step3Note")}</span>
          <div className="publish-actions">
            <button className="primary-btn publish-cta" onClick={() => void deploy()} disabled={locked}>
              {busy === "deploy"
                ? t("publish.deploying")
                : status?.lastAt
                  ? t("publish.redeploy")
                  : t("publish.deploy")}
            </button>
            {status?.siteUrl && (
              <button className="publish-link" onClick={() => void browse(status.siteUrl)}>
                {t("publish.openSite")} ↗
              </button>
            )}
            <button
              className="ghost-btn"
              onClick={() => void preview()}
              disabled={locked}
            >
              {busy === "preview" ? t("publish.previewing") : t("publish.preview")}
            </button>
            {previewUrl && (
              <button className="publish-link" onClick={() => void browse(previewUrl)}>
                {t("publish.previewOpen")} ↗
              </button>
            )}
          </div>
          {!status?.siteUrl && <span className="publish-tip">{t("publish.notPublished")}</span>}
          {status?.siteUrl && <span className="publish-url">{status.siteUrl}</span>}
          {status && status.lastAt > 0 && (
            <span className="muted small">
              {t("publish.last", { when: new Date(status.lastAt).toLocaleString(locale) })}
            </span>
          )}
        </div>
      </div>

      <div className="publish-step">
        <span className="publish-step-num">3</span>
        <div className="publish-step-body">
          <strong>{t("publish.step4")}</strong>
          <span className="muted small">{t("publish.step4Note")}</span>
          {status?.siteUrl && (
            <div className="publish-links">
              <button
                className="publish-link"
                onClick={() => void browse(`${status.siteUrl.replace(/\/$/, "")}/stickers/`)}
              >
                {t("publish.buildGroup")} ↗
              </button>
            </div>
          )}
          <div className="publish-actions">
            <input
              className="text-input publish-order"
              value={orderText}
              placeholder={t("publish.orderPlaceholder")}
              spellCheck={false}
              onChange={(e) => setOrderText(e.target.value)}
            />
            <button
              className="primary-btn"
              onClick={() => void readOrder()}
              disabled={orderBusy || !orderText.trim()}
            >
              {orderBusy ? t("publish.orderLoading") : t("publish.orderApply")}
            </button>
          </div>
        </div>
      </div>

      </>
      )}

      <details className="publish-help">
        <summary>{t("publish.advanced")}</summary>
        <div className="publish-actions">
          <input
            className="text-input"
            value={accountId}
            placeholder={t("publish.accountPlaceholder")}
            spellCheck={false}
            autoComplete="off"
            disabled={locked}
            onChange={(e) => setAccountId(e.target.value)}
          />
          <input
            className="text-input"
            type="password"
            value={token}
            placeholder={status?.hasToken ? t("publish.tokenSaved") : t("publish.tokenPlaceholder")}
            autoComplete="off"
            spellCheck={false}
            disabled={locked}
            onChange={(e) => setToken(e.target.value)}
          />
          <button className="ghost-btn" onClick={() => void save()} disabled={locked}>
            {busy === "save" ? t("publish.saving") : t("publish.save")}
          </button>
        </div>
      </details>

      {note && <span className="ai-status">{note}</span>}
      {error && <span className="err">{t("publish.error", { message: error })}</span>}
    </section>
  );
}

/** Settings: the Groq keys and the two models, away from the rename dialog. */
export function ConfigView({
  onOrder,
}: {
  onOrder: (items: { stickerId: string; qty: number }[]) => void;
}) {
  const { t } = useI18n();
  const [status, setStatus] = useState<AiStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [nameInput, setNameInput] = useState("");
  const [keyInput, setKeyInput] = useState("");
  const [adding, setAdding] = useState(false);
  const [busyKey, setBusyKey] = useState(false);
  const [checks, setChecks] = useState<Record<string, AiKeyCheck>>({});
  const [testingId, setTestingId] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauri) return;
    let cancelled = false;
    aiStatus()
      .then((next) => {
        if (!cancelled) setStatus(next);
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const keys = status?.keys ?? [];
  const locked = adding || busyKey;

  const applyStatus = (next: AiStatus) => {
    setStatus(next);
    setError(null);
  };

  const addKey = async () => {
    const key = keyInput.trim();
    if (!key) return;
    setAdding(true);
    setError(null);
    try {
      applyStatus(await aiAddKey(nameInput, key));
      setKeyInput("");
      setNameInput("");
    } catch (err) {
      setError(String(err));
    } finally {
      setAdding(false);
    }
  };

  const testKey = async (id: string) => {
    setTestingId(id);
    try {
      const check = await aiTestKey(id);
      setChecks((prev) => ({ ...prev, [id]: check }));
    } catch (err) {
      setChecks((prev) => ({
        ...prev,
        [id]: { status: "error", message: String(err), wait: 0, ms: 0 },
      }));
    } finally {
      setTestingId(null);
    }
  };

  const renameKey = async (id: string, name: string) => {
    setBusyKey(true);
    try {
      applyStatus(await aiUpdateKey(id, { name }));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyKey(false);
    }
  };

  const removeKey = async (id: string) => {
    setBusyKey(true);
    try {
      applyStatus(await aiRemoveKey(id));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyKey(false);
    }
  };

  // The order of the list is the order the run uses.
  const moveKey = async (index: number, delta: number) => {
    const target = index + delta;
    if (target < 0 || target >= keys.length) return;
    const ids = keys.map((k) => k.id);
    [ids[index], ids[target]] = [ids[target], ids[index]];
    setBusyKey(true);
    try {
      applyStatus(await aiReorderKeys(ids));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyKey(false);
    }
  };

  // One request per field, and the answer is the whole saved state, so a failure
  // leaves the input on the name that is really in ai.json.
  const saveModel = async (field: "model" | "textModel", value: string) => {
    setBusyKey(true);
    setError(null);
    try {
      applyStatus(await aiSetModels({ [field]: value }));
      return true;
    } catch (err) {
      setError(String(err));
      return false;
    } finally {
      setBusyKey(false);
    }
  };

  return (
    <div className="config-page">
      <div className="config-inner">
        <header className="config-head">
          <h1>{t("config.title")}</h1>
          <p className="muted small">{t("config.subtitle")}</p>
        </header>

        {!isTauri && <div className="notice">{t("browser.warning")}</div>}
        {error && <span className="err">{error}</span>}

        <section className="config-card">
          <div className="ai-field-head">
            <h2>
              {t("ai.keysTitle")} · {keys.length}
            </h2>
            {keys.length > 1 && <span className="muted small">{t("ai.keysOrder")}</span>}
          </div>

          {status === null && <span className="ai-status warn">{t("ai.loading")}</span>}
          {status !== null && keys.length === 0 && (
            <span className="ai-status warn">{t("ai.keysNone")}</span>
          )}

          {keys.length > 0 && (
            <ul className="ai-key-list">
              {keys.map((info, index) => (
                <KeyRow
                  key={info.id}
                  info={info}
                  index={index}
                  total={keys.length}
                  busy={busyKey}
                  check={checks[info.id] ?? null}
                  testing={testingId === info.id}
                  onTest={(id) => void testKey(id)}
                  onRename={(id, name) => void renameKey(id, name)}
                  onMove={(i, delta) => void moveKey(i, delta)}
                  onRemove={(id) => void removeKey(id)}
                />
              ))}
            </ul>
          )}

          <div className="ai-key-add">
            <input
              className="text-input ai-key-name"
              value={nameInput}
              placeholder={t("ai.keyNamePlaceholder")}
              autoComplete="off"
              disabled={locked}
              onChange={(e) => setNameInput(e.target.value)}
            />
            <input
              className="text-input"
              type="password"
              value={keyInput}
              placeholder={t("ai.keyPlaceholder")}
              autoComplete="off"
              spellCheck={false}
              disabled={locked}
              onChange={(e) => setKeyInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void addKey();
              }}
            />
            <button
              className="primary-btn"
              onClick={() => void addKey()}
              disabled={locked || !keyInput.trim()}
            >
              + {t("ai.keyAdd")}
            </button>
          </div>
        </section>

        <UpdateCard />

        <PublishCard onOrder={onOrder} />

        {status !== null && (
          <section className="config-card">
            <h2>{t("ai.modelsTitle")}</h2>
            <span className="muted small">{t("ai.modelsNote")}</span>
            <div className="ai-model-grid">
              <ModelField
                label={t("ai.visionModel")}
                value={status.model}
                disabled={busyKey}
                onSave={(value) => saveModel("model", value)}
              />
              <ModelField
                label={t("ai.textModel")}
                value={status.textModel}
                disabled={busyKey}
                onSave={(value) => saveModel("textModel", value)}
              />
            </div>
          </section>
        )}
      </div>
    </div>
  );
}
