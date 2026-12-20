# winget manifests

`1.7.4/` holds the winget manifests of Razdor (package `indicozy.Razdor`, portable, x64), in the 1.28.0 schema.

- The first version is submitted by hand, from the first release whose build has the winget check in
  `src/update/managed.rs` (`1.7.4/` is only a template: that build would still update itself): the three files of a version folder are copied into a fork of
  microsoft/winget-pkgs under `manifests/i/indicozy/Razdor/<version>/`, and a pull request is opened to
  microsoft/winget-pkgs from that fork. Check the files with `winget validate` before submitting.
- After that, CI does the updates: the `winget` job of `.github/workflows/release.yml` runs
  vedantmgoyal9/winget-releaser for each release tag and opens the version-update PR from the owner's fork.
  It needs the secret `WINGET_TOKEN` (a classic PAT with `public_repo`) in the environment `winget`; without
  it the job does nothing.
- The installer hash is the SHA-256 of `Razdor-<version>.exe` from that release's `SHA256SUMS`.
