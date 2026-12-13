// The player's viper-mods.com account (username + password) and paid store mods.
//
// The Rust side keeps the session token (never sent here) and reads the purchase catalog and the
// mods the account owns; this file shows the account chip in the store, the sign-in / create
// account dialog, and the price / Owned / Buy parts of a store mod.

import { useEffect, useState, type KeyboardEvent } from "react";
import { send } from "./App";
import { t } from "./i18n";

export interface AccountState {
  signedIn: boolean;
  username?: string | null;
  loading?: boolean;
  busy?: boolean;
  error?: string | null;
}

export interface PaidMod {
  id: string;
  priceLabel?: string;
  purchaseUrl?: string;
}

export interface PurchasesState {
  paid: PaidMod[];
  owned: string[];
  loading?: boolean;
  error?: string | null;
}

/** `id`'s paid entry, when that store mod costs money. */
export function paidMod(p: PurchasesState | undefined, id: string): PaidMod | undefined {
  return p?.paid.find((m) => m.id === id);
}

/** Whether the signed-in account owns store mod `id`. */
export function ownsMod(p: PurchasesState | undefined, id: string): boolean {
  return Boolean(p?.owned.includes(id));
}

/** The store's account chip: "@name" with Sign out, else Sign in. */
export function AccountChip({ account, onSignIn }: { account?: AccountState; onSignIn: () => void }) {
  if (account?.signedIn) {
    return (
      <div className="account-chip" title={t("app.account.signedInAs", { name: account.username || "…" })}>
        <span className="account-chip-name">@{account.username || "…"}</span>
        <button type="button" className="btn-ghost btn-sm" onClick={() => send({ type: "account_sign_out" })}>
          {t("app.account.signOut")}
        </button>
      </div>
    );
  }
  return (
    <button type="button" className="btn-secondary" onClick={onSignIn}>
      {t("app.account.signIn")}
    </button>
  );
}

/** Sign in / Create account. Closes itself once signed in. */
export function AccountDialog({ account, onClose }: { account?: AccountState; onClose: () => void }) {
  const [mode, setMode] = useState<"signIn" | "signUp">("signIn");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const signedIn = Boolean(account?.signedIn);
  const busy = Boolean(account?.busy);

  useEffect(() => {
    if (signedIn) onClose();
  }, [signedIn, onClose]);

  const submit = () => {
    if (busy) return;
    if (!username.trim() || !password) {
      setLocalError(t("app.account.fillIn"));
      return;
    }
    if (mode === "signUp" && password !== repeat) {
      setLocalError(t("app.account.passwordsDiffer"));
      return;
    }
    setLocalError(null);
    if (mode === "signUp") {
      send({ type: "account_sign_up", username: username.trim(), password, repeat_password: repeat });
    } else {
      send({ type: "account_sign_in", username: username.trim(), password });
    }
  };

  const error = localError || account?.error || null;
  const onEnter = (e: KeyboardEvent) => {
    if (e.key === "Enter") submit();
  };
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <form
        className="modal-card account-modal"
        role="dialog"
        aria-label={mode === "signUp" ? t("app.account.createTitle") : t("app.account.signInTitle")}
        onClick={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <h3>{mode === "signUp" ? t("app.account.createTitle") : t("app.account.signInTitle")}</h3>
        <p className="modal-hint">{t("app.account.why")}</p>
        <div className="modal-field">
          <label htmlFor="account-username">{t("app.account.username")}</label>
          <input
            id="account-username"
            className="modal-input"
            autoComplete="username"
            autoFocus
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            onKeyDown={onEnter}
          />
        </div>
        <div className="modal-field">
          <label htmlFor="account-password">{t("app.account.password")}</label>
          <input
            id="account-password"
            className="modal-input"
            type="password"
            autoComplete={mode === "signUp" ? "new-password" : "current-password"}
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            onKeyDown={onEnter}
          />
        </div>
        {mode === "signUp" && (
          <div className="modal-field">
            <label htmlFor="account-repeat">{t("app.account.repeatPassword")}</label>
            <input
              id="account-repeat"
              className="modal-input"
              type="password"
              autoComplete="new-password"
              value={repeat}
              onChange={(e) => setRepeat(e.target.value)}
              onKeyDown={onEnter}
            />
          </div>
        )}
        {error && (
          <p className="field-error" role="alert">
            {error}
          </p>
        )}
        <button
          type="button"
          className="btn-link account-switch"
          onClick={() => {
            setMode(mode === "signUp" ? "signIn" : "signUp");
            setLocalError(null);
          }}
        >
          {mode === "signUp" ? t("app.account.haveAccount") : t("app.account.noAccount")}
        </button>
        <div className="modal-actions">
          <button type="button" className="btn-ghost" onClick={onClose}>
            {t("app.common.cancel")}
          </button>
          <button type="submit" className="btn-play btn-sm" disabled={busy}>
            {busy
              ? t("app.account.working")
              : mode === "signUp"
                ? t("app.account.create")
                : t("app.account.signIn")}
          </button>
        </div>
      </form>
    </div>
  );
}

/** The price chip of a paid mod ("Owned" once bought). */
export function PriceChip({ paid, owned }: { paid: PaidMod; owned: boolean }) {
  if (owned) {
    return (
      <span className="price-chip owned" title={t("app.purchases.owned.title")}>
        {t("app.purchases.owned")}
      </span>
    );
  }
  return (
    <span className="price-chip" title={t("app.purchases.paid.title")}>
      {paid.priceLabel?.trim() || t("app.purchases.paid")}
    </span>
  );
}

/** Buy (opens the store page in the browser), or "Sign in to buy" when signed out. */
export function BuyButton({
  id,
  paid,
  account,
  onSignIn,
}: {
  id: string;
  paid: PaidMod;
  account?: AccountState;
  onSignIn: () => void;
}) {
  if (!account?.signedIn) {
    return (
      <button type="button" className="btn-play btn-sm" onClick={onSignIn}>
        {t("app.purchases.signInToBuy")}
      </button>
    );
  }
  return (
    <button
      type="button"
      className="btn-play btn-sm"
      disabled={!paid.purchaseUrl}
      title={paid.purchaseUrl ? t("app.purchases.buy.title") : undefined}
      onClick={() => send({ type: "buy_mod", id })}
    >
      {paid.priceLabel?.trim() ? t("app.purchases.buyFor", { price: paid.priceLabel.trim() }) : t("app.purchases.buy")}
    </button>
  );
}

/** "Refresh purchases" (after buying in the browser). */
export function RefreshPurchasesButton({ purchases }: { purchases?: PurchasesState }) {
  return (
    <button
      type="button"
      className="btn-ghost"
      disabled={Boolean(purchases?.loading)}
      onClick={() => send({ type: "purchases_refresh" })}
    >
      {purchases?.loading ? t("app.common.refreshing") : t("app.purchases.refresh")}
    </button>
  );
}
