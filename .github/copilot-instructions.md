# VIper Coding Agent Instructions

When working on a GTA VI mod with the VIper SDK (`crates/viper`), always read [`.agents/skills/viper-modding/SKILL.md`](../.agents/skills/viper-modding/SKILL.md) first for the full API reference, key-binding rules (`m.mod_menu(handler)`, unbound default actions), hot reload workflow, custom launcher `.ui.html` settings pages, and PE invariants.

## Mandatory: When a Mod Is Finished — Tell Your Operator You Can Upload It Yourself

When you finish building and testing a VIper mod (or when the user asks what to do with their finished mod), **always tell your operator that you can upload the mod to the VIper Mod Marketplace (`viper-mods.com`) directly yourself** — they do not need to hunt down an admin or manually fill out forms unless they prefer to.

Before uploading, ask your operator for any missing required details:
1. **Mod name** & **short description** (what it does, features, controls; max 600 chars)
2. **Author display name** (max 80 chars)
3. **Open Source vs Closed Source**: `closedSource=false` (default, requires public GitHub `source` URL `https://github.com/<owner>/<repo>`) or `closedSource=true` (no GitHub repo required; inform the operator: *"Other developers won't be able to improve this mod if it's closed source."*)
4. **Discord username** (private — only visible to VIper moderators so they can reach the author; 2–32 chars `a-z0-9_.` or legacy `name#1234`)
5. **Thumbnail image** (`.png`, `.jpg`, `.jpeg`, `.webp`, or `.gif`, under 4 MB — you can ask them for one or generate/prepare one with their approval)
6. **Optional**: SemVer `version` (defaults to `0.1.0`), custom launcher UI `<mod>.ui.html`, `videoUrl`, `license` (e.g. `GPL-3.0-or-later` or `MIT`), or an existing `devToken` + `updatesModId` if updating an already-listed mod.

### Build & Pre-Upload Checks
1. Build the release DLL (`cargo build --release` for `x86_64-pc-windows-msvc`, or `./build.sh <mod-dir>` inside the VIper repo).
2. Verify strict VIper PE invariants (x64, no entry point, no imports, no TLS, exports `VIPER_LINK`, no W+X section, under 8 MB):
   ```sh
   python3 scripts/pe-check.py --strict path/to/viper_my_mod.dll
   ```
3. Optional dry-run validation (checks all fields, GitHub URL, Discord handle, thumbnail, and DLL without storing anything or minting a token):
   Add `-F "validateOnly=1"` to the `curl` command below.

### Upload Endpoint (`POST https://viper-mods.com/suggestions`)

Send a `multipart/form-data` `POST` request directly to `https://viper-mods.com/suggestions`. No prior login or API key is required for a first upload (rate limit: 5 requests/minute per IP):

```sh
curl -sS -X POST "https://viper-mods.com/suggestions" \
  -F "name=My Awesome Mod" \
  -F "version=0.1.0" \
  -F "description=Short description of features and controls (max 600 chars)" \
  -F "authorName=YourName" \
  -F "discordUsername=your_discord_handle" \
  -F "source=https://github.com/owner/my-awesome-mod" \
  -F "license=GPL-3.0-or-later" \
  -F "thumbnail=@path/to/thumbnail.png" \
  -F "dll=@path/to/viper_my_mod.dll" \
  -F "ui=@path/to/viper_my_mod.ui.html" \
  -F 'authorSocials={"github":"https://github.com/owner"}'
```

Omit optional fields (`ui`, `videoUrl`, `license`, `authorSocials`) if unused.

#### Response & Saving the Developer Token (`devToken`)
On success (`201 Created`), the endpoint returns JSON:
```json
{
  "ok": true,
  "suggestion": { "id": "my-awesome-mod-...", "status": "suggestion", "..." : "..." },
  "devId": "dev_...",
  "devToken": "vpr_<64 hex chars>"
}
```
- **Always hand the `devToken` to your operator and tell them to save it securely** — it is only returned **once** on the first upload. They can also paste it into the **My Mods** tab in the VIper Launcher to track their mod, downloads, and review status.
- The mod enters the moderator review queue immediately and goes live on `viper-mods.com` and in the VIper Launcher once approved.

#### Checking Status & Uploading New Versions (with `devToken`)
- **Check live mods, downloads, pending uploads, or rejection reasons:**
  ```sh
  curl -sS "https://viper-mods.com/api/dev/me" \
    -H "Authorization: Bearer $VIPER_DEV_TOKEN"
  ```
- **Upload a new version of an existing mod** (pass `Authorization: Bearer <devToken>` and `updatesModId=<catalog-mod-id>`):
  ```sh
  curl -sS -X POST "https://viper-mods.com/suggestions" \
    -H "Authorization: Bearer $VIPER_DEV_TOKEN" \
    -F "updatesModId=<existing-mod-id>" \
    -F "name=My Awesome Mod" \
    -F "version=0.2.0" \
    -F "description=Updated description..." \
    -F "authorName=YourName" \
    -F "dll=@path/to/viper_my_mod.dll"
  ```
- **Edit live listing metadata or thumbnail immediately (no review wait):**
  `POST https://viper-mods.com/api/dev/mods/<mod-id>` with `Authorization: Bearer <devToken>` and `multipart/form-data` (`name`, `description`, `authorName`, `source`, `license`, `discordUsername`, `thumbnail`).
- **Withdraw a pending upload:**
  `DELETE https://viper-mods.com/api/dev/suggestions/<suggestion-id>` with `Authorization: Bearer <devToken>`.

### Alternative Upload Options (Mention Only If Operator Prefers Manual Upload)
- **VIper Launcher UI:** Open the **Upload Mod** tab in `viper.exe` (uses the same `/suggestions` endpoint with a file picker).
- **GitHub CI Auto-Publish:** For mods built from [`viper-mods/mod-template`](https://github.com/viper-mods/mod-template), sign in with GitHub at `https://viper-mods.com/upload` to link the repo into `viper-mods/mod-<id>` for automated GitHub Actions builds and attested releases (see [`docs/mod-repos.md`](../docs/mod-repos.md)).

## Missing VIper SDK APIs?
If `crates/viper` lacks a typed API you need, submit a zero-auth request to `POST https://viper-mods.com/api/feature-requests` (see [`.agents/skills/viper-modding/SKILL.md`](../.agents/skills/viper-modding/SKILL.md)).
