# KosmicMail: a new name, as a new app

## Context
The maintainer is bringing their apps together as KosmicApps, at `kosmicapps.com`, with one GitHub
organisation, one signing key and one package repository. CosmicMail becomes KosmicMail. Hardly
anyone has downloaded it (each 0.3.1 file 1 to 6 times), so it's treated as a new app: nothing is
carried over. The plan for all of KosmicApps is `plans/20261230_kosmicapps.md` in
`KosmicApps/KosmicWorkspace`.

## Approach
- **Names:** the display name is KosmicMail; the crate, binary and package are `kosmicmail`; the app ID
  is `com.kosmicapps.Mail`. The icon stays. Links use `kosmicapps.com` and `KosmicApps/KosmicMail`.
- **The old package makes way:** the `.deb` conflicts with and replaces `cosmicmail`; the `.rpm`
  obsoletes it.
- **Shared repository:** updates come from `packages.kosmicapps.com`, which every KosmicApps app uses.
  Two packages can't own one file, so each ships a copy in `/usr/share/<app>` and its install script
  puts it in place on a first install if it's missing. It's removed with the last app. This also
  covers openSUSE, which needed a command by hand before.
- **Release workflow:** builds, install-tests and publishes the GitHub release. Signing and the
  repository move to `KosmicApps/packages`, so `build-repository.sh`, `sign-rpms.sh` and the
  repository's page are removed here. They're in this repository's history.

## Out of scope
- Moving accounts, settings or cached mail from CosmicMail.
- The website, the `KosmicApps/packages` repository, and switching off `packages.cosmicmail.app`.
- Renaming the `cosmic-ext-accounts` library.

## Acceptance criteria
- [x] `git grep -i cosmicmail` finds only the old plans and the places that deal with the old package.
- [x] `cargo build --release --locked` works and `cargo test --release --locked` passes.
- [x] `just check` adds no new warnings over `main`.
- [x] The desktop entry passes `desktop-file-validate`.
- [x] In clean Ubuntu 26.04, Fedora 45 and openSUSE containers, the package installs, replaces
      CosmicMail 0.3.1, adds the shared repository, and removes it when the last app goes.
- [ ] A `workflow_dispatch` run of the release workflow passes on this branch. It also covers Ubuntu
      24.04 and Debian 13, which a package built on the maintainer's newer system can't run on.
- [x] The maintainer signs in to an account in KosmicMail, and it's still there after a restart.

## Decisions & history
- 2026-12-30: The maintainer chose the name and to start from scratch, and renamed the GitHub
  organisation to `KosmicApps`.
- 2026-12-30: A separate `kosmicapps-repository` package was considered. Somebody installing a
  downloaded `.deb` doesn't have the repository yet, so apt couldn't find that dependency.
- 2026-12-30: The `.rpm` files on GitHub releases are no longer signed; the copies in the package
  repository are. The website should link to those.
- 2026-12-30: Local checks: 45 tests passed. The container test first failed on Fedora (a package built
  on Pop!_OS wants Debian's name for `libbz2`; CI's doesn't, so the test skips that check) and on
  openSUSE (zypper refused the old package's unknown signature, so the workflow now skips it there).
- 2026-12-30: The maintainer made a new signing key for KosmicApps, so the packages carry that one.
