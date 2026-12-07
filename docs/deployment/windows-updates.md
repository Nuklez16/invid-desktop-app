# Windows x64 updates

Invid Desktop 0.1.1 adds a signed startup updater. The Windows app checks `https://updates.invid.au/windows-x64/latest.json` before opening the login pane. When a newer version is available, it downloads and verifies the installer, shows progress, and reopens after installation. If the check fails or the feed is unavailable, the installed app opens normally. Users on 0.1.0 need to install an updater-enabled version manually once.

## Connect the update domain

In the Cloudflare account that manages the `invid.au` zone, create a dedicated R2 bucket named `invid-desktop-updates`. In **R2 → invid-desktop-updates → Settings → Custom Domains**, add `updates.invid.au` and select **Connect Domain**. Cloudflare creates the DNS record and provisions TLS. The bucket is public through this hostname and should contain only desktop update artifacts.

The feed lives at `windows-x64/latest.json`. Each installer uses a versioned path under `windows-x64/` that includes its SHA-256 hash. Keep the manifest uncached and allow anonymous HTTPS access to both paths. See the [Cloudflare custom domain instructions](https://developers.cloudflare.com/r2/buckets/public-buckets/#connect-a-bucket-to-a-custom-domain).

## Configure GitHub Actions

Create an R2 S3 API token with **Object Read & Write** access to this bucket only. Set these values in the private desktop repository’s GitHub Actions settings.

| Kind | Name | Value |
| --- | --- | --- |
| Variable or secret | `UPDATE_R2_ACCOUNT_ID` | Cloudflare account ID for the bucket |
| Secret | `UPDATE_R2_ACCESS_KEY_ID` | Bucket-scoped S3 access key ID |
| Secret | `UPDATE_R2_SECRET_ACCESS_KEY` | Bucket-scoped S3 secret access key |
| Secret | `TAURI_SIGNING_PRIVATE_KEY` | Tauri updater signing key, already configured |

Keep a secure backup of the updater signing key. The public verification key is embedded in the Windows configuration. Future updates must be signed with the matching private key to reach existing installations. Updater signing verifies the downloaded package in the app. Windows Authenticode publisher signing is a separate setup. See [Tauri updater signing](https://v2.tauri.app/plugin/updater/#signing-updates).

## Publish

1. Bump the npm, Cargo and Tauri versions together and update both lockfiles. Merge the release to `master`.
2. Run **Windows x64 installer** from `master` with **Publish this master build to the Windows update feed** enabled. Builds triggered by a push to `master` also produce a signed artifact for review.
3. The publishing job verifies the installer checksum, uploads the installer, then publishes the manifest, reading each back through the R2 API. It then requests the public feed and raises a warning, without failing, if the hostname refuses the runner (bot protection can answer 403 to CI addresses). Publication rejects older versions and any different installer for an already published version.
4. Download the NSIS installer from the workflow’s build artifact for distribution. Verify the first rollout on Windows with an older updater-enabled version installed.

The feed publication and the GitHub release are separate. The feed can serve signed updates to installed apps without exposing the private source repository.

## Installer artwork

The NSIS installer uses `src-tauri/installer/header.bmp` (150x57) and `sidebar.bmp` (164x314): 24-bit bitmaps drawn from the brand mark on the panel colour with the accent rule. NSIS draws its own wizard, so the pages keep the Windows look; only these images, the icon and the per-user install mode are set in `tauri.conf.json`.
