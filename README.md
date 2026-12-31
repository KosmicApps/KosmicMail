<div align="center">
  <img src="resources/logo.svg" width="160" alt="KosmicMail logo: an open blue envelope holding a letter, with an @ on the front" />
  <h1>KosmicMail</h1>
  <p><strong>A fast, private mail client for the COSMIC™ desktop.</strong></p>
  <p>
    <a href="https://kosmicapps.com">Website</a> ·
    <a href="https://github.com/KosmicApps/KosmicMail/releases">Releases</a> ·
    <a href="https://kosmicapps.com/privacy/">Privacy</a> ·
    <a href="https://github.com/KosmicApps/KosmicMail/issues">Issues</a>
  </p>
</div>

---

KosmicMail is a native mail client for [COSMIC](https://system76.com/cosmic), built in Rust with
libcosmic. It connects straight to your mail provider. There are no KosmicMail servers in the
middle, no tracking and no analytics, and your passwords are stored encrypted on your own device.

## Features

- **Any IMAP account:** iCloud, Fastmail, your own server, or any provider with IMAP and SMTP.
- **Google and Microsoft sign-in:** sign in through your browser, with no password stored for these accounts.
- **Send-as addresses:** send from aliases and custom-domain addresses. Replies automatically use the address the mail was sent to.
- **All your folders:** your own folders sync alongside Inbox, Drafts, Sent, Archive, Junk and Trash, nested as on the server.
- **Rules:** sort new mail as it arrives, by sender, recipient, subject, text or attachments. Rules run on your computer while KosmicMail is running, including in the tray.
- **Threads, search and keyboard shortcuts** for moving through mail quickly.
- **Background checks:** new-mail notifications keep coming while the window is closed.
- **Private by default:** remote images stay blocked until you allow them, and sender photos from Gravatar are off unless you turn them on.
- **Native to COSMIC:** follows your desktop's theme, accent colour and layout.

## Install

Download the package for your system from the latest
[release](https://github.com/KosmicApps/KosmicMail/releases/latest). Packages are built for x86_64
and for Arm (aarch64).

**Pop!_OS, Ubuntu and Debian** (Pop!_OS 24.04 or newer, Debian 13 or newer): download the `.deb`, then

```sh
sudo apt install ./kosmicmail_*.deb
```

**Fedora and openSUSE** (Fedora 44 or newer, openSUSE Tumbleweed): download the `.rpm`, then

```sh
sudo dnf install ./kosmicmail-*.rpm        # Fedora
sudo zypper install ./kosmicmail-*.rpm     # openSUSE
```

**Anything else:** download `KosmicMail-x86_64.AppImage`, make it executable and run it.

Each release lists the files' checksums in `SHA256SUMS`. KosmicMail appears in your app launcher
once it's installed.

### Updates

Installing the `.deb` or `.rpm` also adds the KosmicApps package repository, so new versions arrive
with your normal updates (`sudo apt update && sudo apt full-upgrade`, `sudo dnf upgrade` or
`sudo zypper update`).
Packages are signed with the key at <https://packages.kosmicapps.com/kosmicapps.asc> (fingerprint
`EF99 9463 904C E983 5979 A1B7 9128 CFF7 7CD6 A9E2`).

To add the repository first and install from it instead:

```sh
# Pop!_OS, Ubuntu and Debian
sudo curl -fsSLo /etc/apt/sources.list.d/kosmicapps.sources https://packages.kosmicapps.com/kosmicapps.sources
sudo apt update && sudo apt install kosmicmail

# Fedora
sudo dnf config-manager addrepo --from-repofile=https://packages.kosmicapps.com/kosmicapps.repo
sudo dnf install kosmicmail

# openSUSE
sudo zypper addrepo https://packages.kosmicapps.com/kosmicapps.repo
sudo zypper install kosmicmail
```

### If you used CosmicMail

KosmicMail is the new name of CosmicMail, and starts afresh: it doesn't bring over your accounts or
settings, so add your accounts again. Installing it removes the old app. On Pop!_OS, Ubuntu and
Debian, run `sudo apt purge cosmicmail` afterwards to remove the old app's package repository too.

### Build from source

You need a recent Rust toolchain from [rustup](https://rustup.rs) and [just](https://github.com/casey/just).
On Pop!_OS, Ubuntu or Debian, install the build dependencies with:

```sh
sudo apt install just clang libclang-dev cmake m4 pkg-config libssl-dev \
  libxkbcommon-dev libfontconfig-dev libfreetype-dev libharfbuzz-dev \
  libwayland-dev libexpat1-dev libsqlite3-dev
```

Then build and install:

```sh
git clone https://github.com/KosmicApps/KosmicMail.git
cd KosmicMail
just build-release
sudo just install
```

The first build takes a while, because it compiles the Servo engine used to display HTML mail.

| Command | What it does |
| --- | --- |
| `just` | Builds a release binary (same as `just build-release`) |
| `just run` | Builds and runs KosmicMail, with full backtraces |
| `sudo just install` | Installs the app, desktop entry, icon and metadata under `/usr` |
| `sudo just uninstall` | Removes them again |
| `just check` | Runs clippy with pedantic lints |
| `just vendor` / `just build-vendored` | Vendors dependencies and builds offline, for packagers |

## Setting up accounts

Open **Settings → Mail accounts** and choose a provider.

- **Google and Microsoft:** sign in through your browser. KosmicMail receives its access tokens directly from Google or Microsoft.
- **iCloud:** choose *Custom IMAP/SMTP account* and use an [app-specific password](https://support.apple.com/102654), not your Apple Account password.
  - IMAP: `imap.mail.me.com`, port `993`
  - SMTP: `smtp.mail.me.com`, port `587`, STARTTLS on
  - Username: your full `@icloud.com` address
- **Other providers:** choose *Custom IMAP/SMTP account* and enter the server details your provider gives you. IMAP must use TLS on connect (usually port 993).

To send from aliases, open **Settings → Send-as addresses** and list extra addresses for each account,
separated by commas. They then appear in the composer's **From** menu.

Credentials are stored in an encrypted file. Its key is kept in your desktop's secret storage through
the Secret portal, so sign-in stops working if that storage is locked. If an account won't connect,
start KosmicMail from a terminal: lines starting with `mail:` say why.

## Privacy

KosmicMail talks only to your mail provider, to Google or Microsoft when you sign in with them, and to
Gravatar if you turn on sender photos. Read the full [privacy policy](https://kosmicapps.com/privacy/).

## Contributing

Bug reports and pull requests are welcome on [GitHub](https://github.com/KosmicApps/KosmicMail/issues).
For a faster edit-compile loop, use [rust-analyzer](https://rust-analyzer.github.io/), disable LTO in
the release profile, and try the [mold](https://github.com/rui314/mold) linker and
[sccache](https://github.com/mozilla/sccache).

### Translations

KosmicMail is translated with [Fluent](https://projectfluent.org/). Translation files live in
[`i18n`](./i18n). To add a language, copy [`i18n/en`](./i18n/en) to a folder named with the language's
[ISO 639-1 code](https://en.wikipedia.org/wiki/List_of_ISO_639-1_codes) and translate each
[message](https://projectfluent.org/fluent/guide/hello.html). Messages you leave out fall back to English.

### Packaging

`just deb` and `just rpm` build the release packages into `dist/` (install the tools first with
`cargo install cargo-deb cargo-generate-rpm`). Tagging a release builds them in CI on Ubuntu 24.04,
so they run on every supported system.

To package KosmicMail yourself, vendor dependencies with `just vendor`, build with
`just build-vendored`, and set `rootdir` and `prefix` when installing:

```sh
just vendor
just build-vendored
just rootdir=debian/kosmicmail prefix=/usr install
```

## Credits and license

KosmicMail is a fork of [cosmic-ext-mail](https://github.com/cosmic-ext-orbit/cosmic-ext-mail) by
Eduardo Flores, and builds on the [cosmic-ext-accounts](https://github.com/cosmic-ext-orbit/cosmic-ext-accounts)
library. It is free software under the [GNU General Public License v3.0](./LICENSE).

COSMIC is a trademark of System76. KosmicMail is an independent project and is not affiliated with
or endorsed by System76.
