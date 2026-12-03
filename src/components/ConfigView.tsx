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
import { useI18n } from "../lib/i18n";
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

/** Settings: the Groq keys and the two models, away from the rename dialog. */
export function ConfigView() {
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
