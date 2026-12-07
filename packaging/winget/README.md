# winget packaging

winget installs rustdeck with its **installer** (`packaging/windows/rustdeck.iss`,
Inno Setup), silently and per user, so there's no admin prompt. It goes under
`%LOCALAPPDATA%\Programs\rustdeck` with a Start-menu entry, starts at sign-in,
and shows up in Apps & features. The release also carries a plain zip for anyone
who'd rather not install.

The three `*.yaml` files are templates. `fill.sh VERSION URL SHA256 DATE OUTDIR`
fills them into the folder layout `microsoft/winget-pkgs` expects.

## Releasing a version

1. Set `version` in the workspace `Cargo.toml`, move CHANGELOG's *Unreleased*
   to a version heading, commit, and make sure `scripts/gate.sh` passes.
2. Optional dry run: Actions → **release** → *Run workflow*. It builds the installer, the zip
   and the manifests as workflow artifacts and creates no release.
3. Tag and push: `git tag vX.Y.Z && git push origin vX.Y.Z`. A tag with a
   suffix (`v1.0.0-rc1`, version `1.0.0-rc1`) makes a pre-release. The release
   workflow tests, builds with a static C runtime, builds the installer, zips,
   fills the manifests and opens a **draft** release with the installer, the
   zip and the manifests attached.
4. Review the draft and publish it. The manifest URLs only resolve once it's public.
5. Submit the manifests (`rustdeck-X.Y.Z-winget-manifests.zip`) as a pull
   request to `microsoft/winget-pkgs` under `manifests/e/evulnet/rustdeck/X.Y.Z/`
   (or with `wingetcreate submit`). Check first with
   `winget validate --manifest <dir>`. Microsoft's bots run the installer in a
   sandbox, and a reviewer merges.

Steps 3–5 publish things, so each one is a deliberate human action.
