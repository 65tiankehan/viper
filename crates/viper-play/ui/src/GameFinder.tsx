import { useState } from "react";
import { send } from "./App";
import { t } from "./i18n";

/**
 * Picking the game: the .exe picker, the folder picker, and a field for a pasted path (the game's
 * folder, its .exe, or any file in that folder). The launcher searches what it gets for
 * game_scarlett_master.exe (also when the folder or exe is dropped onto the window).
 */
export function GameFinder(props: {
  isNative: boolean;
  finding?: boolean;
  error?: string | null;
  onPickExe: () => void;
  compact?: boolean;
}) {
  const [path, setPath] = useState("");
  const submit = () => {
    const p = path.trim();
    if (!p) return;
    if (props.isNative) send({ type: "game_path", path: p });
    else props.onPickExe();
  };
  return (
    <div className={`game-finder ${props.compact ? "compact" : ""}`}>
      <div className="cta-row">
        <button type="button" className="btn-choose-exe" onClick={props.onPickExe}>
          <svg viewBox="0 0 16 16" width="16" height="16" fill="none" aria-hidden="true">
            <path
              d="M4 2.5H9.5L12.5 5.5V13.5H4V2.5ZM9.2 2.5V5.8H12.5"
              stroke="currentColor"
              strokeWidth="1.6"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
          <span>{t("app.play.chooseExe")}</span>
        </button>
        <button
          type="button"
          className="btn-secondary"
          onClick={() => (props.isNative ? send({ type: "pick_game_folder" }) : props.onPickExe())}
        >
          <svg viewBox="0 0 16 16" width="15" height="15" fill="none" aria-hidden="true">
            <path
              d="M2.5 4.5C2.5 3.7 3.2 3 4 3H6.5L8 4.6H12C12.8 4.6 13.5 5.3 13.5 6.1V11.5C13.5 12.3 12.8 13 12 13H4C3.2 13 2.5 12.3 2.5 11.5V4.5Z"
              stroke="currentColor"
              strokeWidth="1.5"
              strokeLinejoin="round"
            />
          </svg>
          <span>{t("app.gameFinder.selectFolder")}</span>
        </button>
      </div>
      <form
        className="game-finder-path"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <input
          className="modal-input mono"
          type="text"
          spellCheck={false}
          autoComplete="off"
          value={path}
          placeholder={t("app.gameFinder.pastePlaceholder")}
          aria-label={t("app.gameFinder.pastePlaceholder")}
          onChange={(e) => setPath(e.target.value)}
        />
        <button type="submit" className="btn-secondary" disabled={!path.trim() || props.finding}>
          {props.finding ? <span className="btn-spinner" aria-hidden="true" /> : t("app.gameFinder.use")}
        </button>
      </form>
      {props.finding ? (
        <span className="modal-hint">{t("app.gameFinder.finding")}</span>
      ) : props.error ? (
        <span className="game-finder-error" role="alert">
          {props.error}
        </span>
      ) : (
        <span className="modal-hint">{t("app.gameFinder.dropHint")}</span>
      )}
    </div>
  );
}
