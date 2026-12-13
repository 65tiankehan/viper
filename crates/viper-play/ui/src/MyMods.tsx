import { useState } from "react";
import { FilePickerField, formatCount, githubSourceError, githubSourceHint, modMonogram, send, type StoreModItem } from "./App";
import { getLanguage, t, tn, tx } from "./i18n";

export interface DevPendingUpload {
  id: string;
  name: string;
  version: string;
  description: string;
  file: string;
  size: number;
  thumbnailUrl: string | null;
  submittedAt: string;
  updatesModId: string | null;
}

export interface DevRejectedUpload {
  id: string;
  name: string;
  version: string;
  file: string;
  author: string;
  submittedAt: string;
  rejectedAt: string;
  reason: string;
  status: "rejected";
  updatesModId: string | null;
}

export interface DevAccount {
  devId: string;
  name: string;
  totalDownloads: number;
  mods: (StoreModItem & { downloads: number; discordUsername?: string | null; closedSource?: boolean; needsGithubSource?: boolean })[];
  pending: DevPendingUpload[];
  rejected?: DevRejectedUpload[];
}

interface Props {
  isNative: boolean;
  signedIn: boolean;
  loading: boolean;
  busy: boolean;
  error: string | null;
  account: DevAccount | null;
  tokenShown: string | null;
  thumbPath: string;
  setThumbPath: (p: string) => void;
  onUploadNew: () => void;
  onUploadVersion: (m: StoreModItem) => void;
  copyText: (key: string, text: string) => void;
  copiedKey: string | null;
}

function authorName(a: StoreModItem["author"]): string {
  return typeof a === "string" ? a : a?.name || "";
}

export function githubSourceRequiredNotice(): string {
  return t("mymods.source.requiredNotice");
}

function timeAgo(iso: string): string {
  const when = Date.parse(iso);
  if (!when) return "";
  const s = Math.max(0, (Date.now() - when) / 1000);
  const rtf = new Intl.RelativeTimeFormat(getLanguage(), { numeric: "always", style: "short" });
  if (s < 3600) return rtf.format(-Math.max(1, Math.round(s / 60)), "minute");
  if (s < 86400) return rtf.format(-Math.round(s / 3600), "hour");
  return rtf.format(-Math.round(s / 86400), "day");
}

export function MyMods(p: Props) {
  const [tokenInput, setTokenInput] = useState("");
  const [editId, setEditId] = useState<string | null>(null);
  const [fName, setFName] = useState("");
  const [fDesc, setFDesc] = useState("");
  const [fAuthor, setFAuthor] = useState("");
  const [fSource, setFSource] = useState("");
  const [fClosedSource, setFClosedSource] = useState(false);
  const [fLicense, setFLicense] = useState("");

  const editing = p.account?.mods.find((m) => m.id === editId) ?? null;
  const openEdit = (m: StoreModItem, focusSource = false) => {
    setEditId(m.id);
    setFName(m.name);
    setFDesc(m.description);
    setFAuthor(authorName(m.author));
    setFSource(m.source || "");
    setFClosedSource(Boolean(m.closedSource));
    setFLicense(m.license || "");
    p.setThumbPath("");
    if (focusSource) window.setTimeout(() => document.getElementById("dev-source")?.focus(), 0);
  };
  const fSourceError = fClosedSource ? null : githubSourceError(fSource);
  const saveEdit = () => {
    if (!editing || !fName.trim() || !fDesc.trim() || fSourceError) return;
    send({
      type: "dev_edit",
      id: editing.id,
      name: fName.trim(),
      description: fDesc.trim(),
      author_name: fAuthor.trim(),
      source: fClosedSource ? "" : fSource.trim(),
      closed_source: fClosedSource,
      license: fLicense.trim(),
      thumbnail_path: p.thumbPath.trim(),
    });
    setEditId(null);
  };

  const unauthorized = Boolean(p.error && p.error.startsWith("unauthorized"));

  if (!p.signedIn) {
    return (
      <div className="view guide-view">
        <div className="view-header">
          <div>
            <h2>{t("mymods.title")}</h2>
            <p className="view-sub">{t("mymods.signIn.subtitle")}</p>
          </div>
        </div>
        <section className="card dev-signin-card">
          <h3>{t("mymods.signIn.newHeading")}</h3>
          <p className="guide-text">{t("mymods.signIn.newText")}</p>
          <button type="button" className="btn-play btn-sm" onClick={p.onUploadNew}>
            {t("mymods.signIn.uploadFirst")}
          </button>
        </section>
        <section className="card dev-signin-card">
          <h3>{t("mymods.signIn.existingHeading")}</h3>
          <p className="guide-text">{tx("mymods.signIn.existingText", { prefix: <code>vpr_</code> })}</p>
          {p.error && <div className="card status-card error"><p className="status-primary">{p.error}</p></div>}
          <div className="dev-token-row">
            <input
              className="modal-input mono"
              type="password"
              placeholder="vpr_..."
              value={tokenInput}
              onChange={(e) => setTokenInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && tokenInput.trim()) send({ type: "dev_sign_in", token: tokenInput.trim() });
              }}
            />
            <button
              type="button"
              className="btn-secondary"
              disabled={!tokenInput.trim()}
              onClick={() => send({ type: "dev_sign_in", token: tokenInput.trim() })}
            >
              {t("mymods.signIn.button")}
            </button>
          </div>
        </section>
      </div>
    );
  }

  const a = p.account;
  const rejected = a?.rejected ?? [];
  return (
    <div className="view marketplace-view">
      <div className="view-header">
        <div>
          <h2>{t("mymods.title")}</h2>
          <p className="view-sub">
            {a ? (
              <>
                {tx("mymods.summary.signedInAs", { name: <strong>{a.name}</strong> })} · {tn("mymods.summary.live", a.mods.length)} ·{" "}
                {tn("mymods.summary.inReview", a.pending.length)}
                {rejected.length > 0 ? ` · ${tn("mymods.summary.rejected", rejected.length)}` : ""} ·{" "}
                {tx(
                  "mymods.summary.totalDownloads",
                  { count: <strong>{a.totalDownloads.toLocaleString(getLanguage())}</strong> },
                  a.totalDownloads,
                )}
              </>
            ) : p.loading ? (
              t("mymods.summary.loading")
            ) : (
              t("mymods.summary.account")
            )}
          </p>
        </div>
        <div className="view-actions">
          <button type="button" className="btn-secondary" onClick={p.onUploadNew}>
            {t("mymods.action.uploadNew")}
          </button>
          <button type="button" className="btn-ghost" disabled={p.loading} onClick={() => send({ type: "dev_refresh" })}>
            {p.loading ? t("mymods.action.refreshing") : t("mymods.action.refresh")}
          </button>
        </div>
      </div>

      {p.error && (
        <div className="card status-card error">
          <p className="status-primary">{unauthorized ? t("mymods.error.tokenInvalid") : t("mymods.error.loadFailed")}</p>
          <p className="status-secondary">{p.error}</p>
          {unauthorized && (
            <button type="button" className="btn-ghost btn-sm" onClick={() => send({ type: "dev_sign_out" })}>
              {t("mymods.action.signOut")}
            </button>
          )}
        </div>
      )}

      {a && a.mods.length === 0 && a.pending.length === 0 && rejected.length === 0 && (
        <div className="empty-state">{t("mymods.empty")}</div>
      )}

      {a && a.mods.length > 0 && (
        <>
          <div className="nav-section-label dev-section-label">{t("mymods.section.live")}</div>
          <div className="mod-grid">
            {a.mods.map((m) => (
              <article key={m.id} className="mod-poster-card" onClick={() => openEdit(m)}>
                <div className="mod-poster-media">
                  {m.thumbnailUrl ? (
                    <img src={m.thumbnailUrl} alt={t("mymods.card.thumbnailAlt", { name: m.name })} loading="lazy" />
                  ) : (
                    <div className="mod-thumb-fallback">
                      <span className="mod-thumb-monogram">{modMonogram(m.name)}</span>
                    </div>
                  )}
                  <div className="mod-poster-top">
                    <span className="installed-pill">v{m.version}</span>
                  </div>
                  <span className="dl-badge" title={tn("mymods.card.downloads", m.downloads)}>
                    <DownloadIcon />
                    {formatCount(m.downloads)}
                  </span>
                  <div className="mod-poster-scrim" />
                </div>
                <div className="mod-poster-footer">
                  <div className="mod-poster-title-wrap">
                    <h3>{m.name}</h3>
                    <span className="mod-poster-author">{t("mymods.card.clickToEdit")}</span>
                  </div>
                </div>
                {m.warning && m.warning.trim() && (
                  <div className="dev-warning-banner" role="status" onClick={(e) => e.stopPropagation()}>
                    <span>
                      {tx("app.marketplace.securityNotice", {
                        label: <strong>{t("app.marketplace.securityNotice.label")}</strong>,
                        warning: m.warning,
                      })}
                    </span>
                  </div>
                )}
                {m.needsGithubSource && (
                  <div className="dev-source-banner" role="alert" onClick={(e) => e.stopPropagation()}>
                    <span>{githubSourceRequiredNotice()}</span>
                    <button type="button" className="btn-play btn-sm" onClick={() => openEdit(m, true)}>
                      {t("mymods.source.addLink")}
                    </button>
                  </div>
                )}
              </article>
            ))}
          </div>
        </>
      )}

      {a && a.pending.length > 0 && (
        <>
          <div className="nav-section-label dev-section-label">{t("mymods.section.inReview")}</div>
          <div className="dev-pending-list">
            {a.pending.map((s) => {
              const target = s.updatesModId ? a.mods.find((m) => m.id === s.updatesModId) : null;
              return (
                <div key={s.id} className="card dev-pending-row">
                  <div className="dev-pending-thumb">
                    {s.thumbnailUrl ? <img src={s.thumbnailUrl} alt="" /> : <span>{modMonogram(s.name)}</span>}
                  </div>
                  <div className="dev-pending-main">
                    <strong>{s.name}</strong> <span className="mono">v{s.version}</span>
                    <div className="mod-meta">
                      <span>{target ? t("mymods.pending.newVersionOf", { name: target.name }) : t("mymods.pending.newMod")}</span>
                      <span>·</span>
                      <span>{t("mymods.pending.uploaded", { timeAgo: timeAgo(s.submittedAt) })}</span>
                      <span>·</span>
                      <span>{t("mymods.pending.waiting")}</span>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn-ghost btn-danger btn-sm"
                    disabled={p.busy}
                    onClick={() => {
                      if (window.confirm(t("mymods.pending.withdrawConfirm", { name: s.name, version: s.version }))) {
                        send({ type: "dev_withdraw", id: s.id });
                      }
                    }}
                  >
                    {t("mymods.pending.withdraw")}
                  </button>
                </div>
              );
            })}
          </div>
        </>
      )}

      {a && rejected.length > 0 && (
        <>
          <div className="nav-section-label dev-section-label">{t("mymods.section.rejected")}</div>
          <div className="dev-pending-list">
            {rejected.map((r) => {
              const target = r.updatesModId ? a.mods.find((m) => m.id === r.updatesModId) : null;
              return (
                <div key={r.id} className="card dev-pending-row dev-rejected-row">
                  <div className="dev-pending-thumb">
                    <span>{modMonogram(r.name)}</span>
                  </div>
                  <div className="dev-pending-main">
                    <div className="dev-rejected-head">
                      <strong>{r.name}</strong>
                      {r.version && <span className="mono">v{r.version}</span>}
                      <span className="dev-rejected-badge">{t("mymods.rejected.badge")}</span>
                    </div>
                    <div className="mod-meta">
                      <span>{target ? t("mymods.rejected.updateFor", { name: target.name }) : t("mymods.pending.newMod")}</span>
                      {r.rejectedAt && (
                        <>
                          <span>·</span>
                          <span>{t("mymods.rejected.when", { timeAgo: timeAgo(r.rejectedAt) })}</span>
                        </>
                      )}
                    </div>
                    <p className="dev-rejected-note">
                      {r.reason?.trim() ? r.reason : t("mymods.rejected.noNote")}
                    </p>
                  </div>
                  <button
                    type="button"
                    className="btn-ghost btn-sm"
                    disabled={p.busy}
                    onClick={() => send({ type: "dev_dismiss_rejected", id: r.id })}
                  >
                    {t("mymods.rejected.dismiss")}
                  </button>
                </div>
              );
            })}
          </div>
        </>
      )}

      <section className="card dev-token-card">
        <div>
          <strong>{t("mymods.token.heading")}</strong>
          <p className="guide-text">{t("mymods.token.text")}</p>
          {p.tokenShown && <code className="dev-token-value">{p.tokenShown}</code>}
        </div>
        <div className="view-actions">
          {p.tokenShown ? (
            <>
              <button type="button" className="btn-secondary btn-sm" onClick={() => p.copyText("dev-token", p.tokenShown || "")}>
                {p.copiedKey === "dev-token" ? t("mymods.token.copied") : t("mymods.token.copy")}
              </button>
              <button type="button" className="btn-ghost btn-sm" onClick={() => send({ type: "dev_show_token", show: false })}>
                {t("mymods.token.hide")}
              </button>
            </>
          ) : (
            <button type="button" className="btn-ghost btn-sm" onClick={() => send({ type: "dev_show_token", show: true })}>
              {t("mymods.token.show")}
            </button>
          )}
          <button
            type="button"
            className="btn-ghost btn-danger btn-sm"
            onClick={() => {
              if (window.confirm(t("mymods.token.signOutConfirm"))) {
                send({ type: "dev_sign_out" });
              }
            }}
          >
            {t("mymods.action.signOut")}
          </button>
        </div>
      </section>

      {editing && (
        <div className="modal-backdrop" onClick={() => setEditId(null)}>
          <div className="modal-card mod-inspect-modal dev-edit-modal" onClick={(e) => e.stopPropagation()}>
            <div className="mod-inspect-body">
            <div className="mod-inspect-head">
              <div>
                <h3>{t("mymods.edit.title", { name: editing.name })}</h3>
                <div className="mod-meta">
                  <span>v{editing.version}</span>
                  <span>·</span>
                  <span>{tn("mymods.card.downloads", editing.downloads)}</span>
                  <span>·</span>
                  <span>{t("mymods.edit.liveAtOnce")}</span>
                </div>
              </div>
            </div>
            {editing.warning && editing.warning.trim() && (
              <div className="dev-warning-banner in-modal" role="status">
                <span>
                  {tx("app.marketplace.securityNotice", {
                    label: <strong>{t("app.marketplace.securityNotice.label")}</strong>,
                    warning: editing.warning,
                  })}
                </span>
              </div>
            )}
            {editing.needsGithubSource && (
              <div className="dev-source-banner in-modal" role="alert">
                <span>{t("mymods.source.requiredNoticeInModal")}</span>
              </div>
            )}
            <div className="upload-grid">
              <div className="modal-field">
                <label htmlFor="dev-name">{t("mymods.edit.nameLabel")}</label>
                <input id="dev-name" className="modal-input" value={fName} onChange={(e) => setFName(e.target.value)} />
              </div>
              <div className="modal-field">
                <label htmlFor="dev-author">{t("mymods.edit.authorLabel")}</label>
                <input id="dev-author" className="modal-input" value={fAuthor} onChange={(e) => setFAuthor(e.target.value)} />
              </div>
              <div className="modal-field full">
                <label htmlFor="dev-desc">{t("mymods.edit.descriptionLabel")}</label>
                <textarea
                  id="dev-desc"
                  className="modal-input"
                  rows={3}
                  maxLength={600}
                  value={fDesc}
                  onChange={(e) => setFDesc(e.target.value)}
                />
              </div>
              <div className="modal-field full">
                <label>Source Availability *</label>
                <div className="source-mode-toggle" role="radiogroup" aria-label="Source Availability">
                  <button
                    type="button"
                    role="radio"
                    aria-checked={!fClosedSource}
                    className={`source-mode-btn ${!fClosedSource ? "active" : ""}`}
                    onClick={() => setFClosedSource(false)}
                  >
                    Open Source
                  </button>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={fClosedSource}
                    className={`source-mode-btn ${fClosedSource ? "active" : ""}`}
                    onClick={() => setFClosedSource(true)}
                  >
                    Closed Source
                  </button>
                </div>
                {fClosedSource && (
                  <div className="closed-source-notice" role="status">
                    Other developers won&apos;t be able to improve this mod if it&apos;s closed source.
                  </div>
                )}
              </div>
              {!fClosedSource && (
                <div className="modal-field">
                  <label htmlFor="dev-source">{t("mymods.edit.sourceLabel")}</label>
                  <input
                    id="dev-source"
                    className="modal-input"
                    type="url"
                    required
                    placeholder="https://github.com/owner/repo"
                    autoComplete="off"
                    spellCheck={false}
                    aria-invalid={Boolean(fSourceError)}
                    value={fSource}
                    onChange={(e) => setFSource(e.target.value)}
                  />
                  {fSourceError ? (
                    <span className="field-error">{fSourceError}</span>
                  ) : (
                    <span className="field-hint">{githubSourceHint()}</span>
                  )}
                </div>
              )}
              <div className="modal-field">
                <label htmlFor="dev-license">{t("mymods.edit.licenseLabel")}</label>
                <input id="dev-license" className="modal-input" value={fLicense} onChange={(e) => setFLicense(e.target.value)} />
              </div>
              <div className="modal-field full">
                <FilePickerField
                  label={t("mymods.edit.thumbLabel")}
                  target="dev_thumb"
                  accept=".png,.jpg,.jpeg,.webp"
                  emptyLabel={t("mymods.edit.thumbKeep")}
                  hint={t("mymods.edit.thumbHint")}
                  value={p.thumbPath}
                  isNative={p.isNative}
                  onChange={p.setThumbPath}
                />
              </div>
            </div>
            </div>
            <div className="modal-actions">
              <button
                type="button"
                className="btn-ghost"
                onClick={() => {
                  setEditId(null);
                  p.onUploadVersion(editing);
                }}
              >
                {t("mymods.edit.uploadVersion")}
              </button>
              <span style={{ flex: 1 }} />
              <button type="button" className="btn-ghost" onClick={() => setEditId(null)}>
                {t("mymods.edit.cancel")}
              </button>
              <button
                type="button"
                className="btn-play btn-sm"
                disabled={p.busy || !fName.trim() || !fDesc.trim() || Boolean(fSourceError)}
                onClick={saveEdit}
              >
                {p.busy ? t("mymods.edit.saving") : t("mymods.edit.save")}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export function DownloadIcon() {
  return (
    <svg viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden="true">
      <path
        d="M8 2.5V10M8 10L5 7M8 10L11 7M3 13H13"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}
