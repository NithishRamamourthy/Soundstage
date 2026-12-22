# Releasing and one-click updates

## Making a release

Raise `"version"` in `app/package.json` and `app/src-tauri/Cargo.toml` and merge to `main`.
`.github/workflows/build.yml` builds, checks and publishes the GitHub release
`v<version>` with:

| Asset | What |
|---|---|
| `Soundstage-Setup.exe` | NSIS installer, per user |
| `Soundstage-portable.zip` | Portable copy |
| `SHA256SUMS.txt` | SHA-256 of the files above |
| `Soundstage-Setup.exe.sig` | Updater signature of the installer (signed builds only) |
| `latest.json` | Update manifest the installed app reads (signed builds only) |

## How one-click updates work

The installed app uses Tauri's updater plugin from Rust (`app/src-tauri/src/lib.rs`,
`updates.rs`). When the engine reports a newer release, the title-bar pill reads
**Update to vX.Y.Z**. Clicking it (or **Update and restart** in Settings > General) does this:

1. Fetches `https://github.com/NithishRamamourthy/Soundstage/releases/latest/download/latest.json`.
2. Asks the user to confirm.
3. Downloads the `Soundstage-Setup.exe` that `latest.json` names and shows progress in the
   pill.
4. Checks the download's minisign signature against the public key in
   `app/src-tauri/tauri.conf.json` (`plugins.updater.pubkey`). If the signature does not
   match, nothing is installed.
5. Stops the engines, runs the installer in passive mode (a progress bar, no questions, no
   administrator rights, the same per-user folder) and exits. The installer then opens the
   new version.

The installer is signed with a private key that only the repository owner holds. A
download that someone changed, or one signed with a different key, is refused.

When one-click updates don't apply, the app does what it did before: the pill and the
Settings button open the release page. That happens in these cases:

- **No public key in `tauri.conf.json`.** The build has no way to check a signature.
- **The portable copy.** Nothing installed it, so the installer can't update it in place.
  The app checks for the NSIS uninstaller (`uninstall.exe`) next to `Soundstage.exe`. The
  pill reads **Download vX.Y.Z** and the Settings row says to unzip the new version over the
  folder.
- **The release has no `latest.json` or signature, or the check, download or signature
  fails.** The app explains what went wrong and offers to open the release page.

## One-time setup for the owner

Do this once, on your own PC. Never commit the private key, paste it into an issue or
chat, or send it to anyone. Only the public key goes in the repository.

1. **Generate the key pair** in a terminal (Node.js is needed for `npx`):

   ```powershell
   npx @tauri-apps/cli signer generate -w "$HOME\.tauri\soundstage-updater.key"
   ```

   It asks for a password. Use a strong one and keep it in your password manager. It
   writes two files:
   - `soundstage-updater.key`: the **private key**. Keep it secret and back it up offline,
     for example in your password manager. If you lose it, installed copies can't take
     one-click updates until users install a release signed with a new key by hand.
   - `soundstage-updater.key.pub`: the **public key**. This one is safe to share.

2. **Add two repository secrets.** On GitHub, open the repository, then Settings > Secrets
   and variables > Actions > New repository secret:
   - `TAURI_SIGNING_PRIVATE_KEY`: the whole contents of `soundstage-updater.key`, one line
     of text.
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: the password from step 1.

3. **Put the public key in the app.** Copy the contents of `soundstage-updater.key.pub`
   (one line of base64) into `app/src-tauri/tauri.conf.json`:

   ```json
   "plugins": {
     "updater": {
       "pubkey": "<the one line from soundstage-updater.key.pub>",
       ...
   ```

   Commit that change, or send the public key so it can be committed for you. The public
   key only checks signatures, so it is fine to publish.

4. **Release.** Raise the version and merge as usual. With both the secret and the public
   key in place, CI signs the installer, uploads `Soundstage-Setup.exe.sig`, and the release
   job writes and uploads `latest.json`. The build log says "Signing the installer for
   one-click updates."

If only one of the two is set, CI still builds and releases. It leaves out the signature
and `latest.json` and logs a warning saying which part is missing.

### Which versions update themselves

A copy can only check a signature if its own build has the public key. So:

- **0.7.1 and earlier, and any release built before the public key was committed,** need
  one more manual update. Download and run the new `Soundstage-Setup.exe` from the release
  page. Their pill still opens that page.
- The **first signed release** is the first one built after steps 2 and 3. Once a user has
  installed it, every later signed release installs from the pill in one click.
- The portable zip always updates by hand.

## Changing or rotating the key

To replace the key, generate a new pair, update both secrets and `pubkey`, and release.
Copies that have the old public key will refuse updates signed with the new key, so
their users need one manual update again. Only rotate if the private key may have leaked.
