import { useState } from "react";
import type { ModProfile } from "./App";

export interface ProfilesProps {
  profiles: ModProfile[];
  enabledModCount: number;
  onCreateProfile: (name: string) => void;
  onSaveProfile: (id: string) => void;
  onLoadProfile: (id: string) => void;
  onDeleteProfile: (id: string) => void;
}

function countBindings(p: ModProfile): number {
  let n = p.keyRemaps?.length ?? 0;
  for (const actions of Object.values(p.modKeys ?? {})) {
    for (const val of Object.values(actions ?? {})) {
      if (val && val.trim().toLowerCase() !== "none") n += 1;
    }
  }
  return n;
}

export function Profiles({
  profiles,
  enabledModCount,
  onCreateProfile,
  onSaveProfile,
  onLoadProfile,
  onDeleteProfile,
}: ProfilesProps) {
  const [creating, setCreating] = useState(false);
  const [draftName, setDraftName] = useState("");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const submitCreate = () => {
    const trimmed = draftName.trim();
    if (!trimmed) return;
    onCreateProfile(trimmed);
    setDraftName("");
    setCreating(false);
  };

  return (
    <div className="view profiles-view">
      <div className="view-header">
        <div>
          <h2>Profiles</h2>
          <p className="view-sub">
            Save and switch which mods are enabled and their key bindings. Account, beta, language, and log settings stay global.
          </p>
        </div>
      </div>

      <div className="profiles-list">
        {profiles.map((profile) => {
          const modsCount =
            (profile.enabledViperMods?.length ?? 0) + (profile.enabledViseMods?.length ?? 0);
          const keysCount = countBindings(profile);
          const isConfirmingDelete = confirmDeleteId === profile.id;
          return (
            <article key={profile.id} className="profile-card">
              <div className="profile-card-info">
                <h3 className="profile-card-name">{profile.name}</h3>
                <div className="profile-card-meta">
                  <span>
                    {modsCount} {modsCount === 1 ? "mod" : "mods"}
                  </span>
                  <span>·</span>
                  <span>
                    {keysCount} {keysCount === 1 ? "key binding" : "key bindings"}
                  </span>
                  {profile.updatedAt > 0 && (
                    <>
                      <span>·</span>
                      <span>Saved {new Date(profile.updatedAt).toLocaleDateString()}</span>
                    </>
                  )}
                </div>
              </div>
              <div className="profile-card-actions">
                <button
                  type="button"
                  className="btn-secondary btn-sm"
                  title="Overwrite this profile with your currently enabled mods and key bindings"
                  onClick={() => onSaveProfile(profile.id)}
                >
                  Save
                </button>
                <button
                  type="button"
                  className="btn-play btn-sm"
                  title="Switch enabled mods and key bindings to this profile"
                  onClick={() => onLoadProfile(profile.id)}
                >
                  Load
                </button>
                {isConfirmingDelete ? (
                  <button
                    type="button"
                    className="btn-ghost btn-xs btn-danger"
                    onClick={() => {
                      setConfirmDeleteId(null);
                      onDeleteProfile(profile.id);
                    }}
                  >
                    Confirm
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn-ghost btn-xs profile-delete-btn"
                    title="Delete profile"
                    aria-label={`Delete ${profile.name}`}
                    onClick={() => setConfirmDeleteId(profile.id)}
                  >
                    ×
                  </button>
                )}
              </div>
            </article>
          );
        })}

        {creating ? (
          <div className="profile-card profile-card-create-form">
            <div className="profile-card-info" style={{ flex: 1 }}>
              <input
                type="text"
                className="form-input profile-name-input"
                placeholder="Profile name (e.g. Free Roam, Drift, Multiplayer)…"
                value={draftName}
                autoFocus
                onChange={(e) => setDraftName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") submitCreate();
                  else if (e.key === "Escape") {
                    setCreating(false);
                    setDraftName("");
                  }
                }}
              />
              <div className="profile-card-meta">
                Will capture {enabledModCount} active {enabledModCount === 1 ? "mod" : "mods"} and all current key bindings
              </div>
            </div>
            <div className="profile-card-actions">
              <button
                type="button"
                className="btn-ghost btn-sm"
                onClick={() => {
                  setCreating(false);
                  setDraftName("");
                }}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn-play btn-sm"
                disabled={!draftName.trim()}
                onClick={submitCreate}
              >
                Save Profile
              </button>
            </div>
          </div>
        ) : (
          <button
            type="button"
            className="profile-card profile-card-add"
            onClick={() => setCreating(true)}
          >
            <span className="profile-add-plus" aria-hidden="true">
              +
            </span>
            <span className="profile-add-label">Save Current As New Profile</span>
          </button>
        )}
      </div>
    </div>
  );
}
