<div align="center">

<img src="assets/icon.webp" width="144" alt="Oxel's icon: a branching commit graph inside a gear">

# Oxel

**A fast, native desktop app for GitHub, with a full git client built in.**

[![CI](https://img.shields.io/github/actions/workflow/status/froziiik/Oxel/ci.yml?branch=main&event=push&logo=github&label=ci)](https://github.com/froziiik/Oxel/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush) [![Release](https://img.shields.io/github/v/release/froziiik/Oxel?include_prereleases&label=release&color=2f81f7)](https://github.com/froziiik/Oxel/releases) [![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-2f81f7)](#license) [![Written in Rust with GPUI](https://img.shields.io/badge/Rust-GPUI-d9512c?logo=rust)](https://www.gpui.rs)

[Features](FEATURES.md) · [Platforms](#platforms) · [Build it](#build-it) · [Privacy](#privacy) · [Contributing](#contributing)

[![macOS](https://img.shields.io/badge/macOS-24292f?style=for-the-badge&logo=apple&logoColor=white)](#platforms) [![Windows](https://img.shields.io/badge/Windows-24292f?style=for-the-badge&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAxNiAxNiIgZmlsbD0id2hpdGUiPjxwYXRoIGQ9Ik0wIDBoNy41djcuNUgwem04LjUgMEgxNnY3LjVIOC41ek0wIDguNWg3LjVWMTZIMHptOC41IDBIMTZWMTZIOC41eiIvPjwvc3ZnPg%3D%3D)](#platforms) [![Linux](https://img.shields.io/badge/Linux-24292f?style=for-the-badge&logo=linux&logoColor=white)](#platforms)

</div>

Oxel replaces the browser tab you keep open for GitHub. It looks and works like github.com, but pages come from a
cache on your computer, so they open at once and stay readable offline. It's written in Rust with
[GPUI](https://www.gpui.rs) and has no webview.

- **Quick.** With ten tabs open on an M2 Pro: 0.2 seconds to launch, 25 ms to open a cached page, 123 MB of memory.
- **One inbox** for all your accounts, with rules, snoozing and desktop alerts.
- **From issue to merged pull request** without leaving the app, apart from your editor.

**[See all features](FEATURES.md):** what's available, what's coming and what isn't planned.

![Oxel showing a pull request with reviewer feedback, deployment status, and checks](docs/screenshots/pull-request.webp)

<details>
<summary>See the notification inbox and repository browser</summary>

![Oxel’s inbox with notifications grouped by date and filters for repositories and review requests](docs/screenshots/inbox.webp)

![Oxel’s repository browser showing files, recent commits, and releases](docs/screenshots/repository.webp)

</details>

## Platforms

**[0.1.0-rc.6](https://github.com/froziiik/Oxel/releases/tag/v0.1.0-rc.6)** is the sixth preview for macOS, Windows and Linux. It adds Git LFS, organization hover cards and dependency checks. On Windows and Linux you can now play media and search PDFs in Oxel. All builds are under [Releases](https://github.com/froziiik/Oxel/releases). Compare the SHA-256 of your file with its entry in `SHA256SUMS`.

| System | Package | Good to know |
|---|---|---|
| macOS 13 or later | Universal DMG for Apple silicon and Intel | Signed with our own certificate and not notarized by Apple, so the first start needs **Open Anyway** |
| Windows x64 | Per-user installer | Not signed, so SmartScreen may warn at the first start. Disabled Git hooks use a separate filename |
| Linux x86_64 | Debian package or AppImage | Needs Vulkan. On Wayland, the global shortcut needs a desktop with the GlobalShortcuts portal |

All builds need Git. Oxel announces updates and installs them after a click: on the Mac from 0.1.0-rc.2 on, where only the first install needs **Open Anyway**, and on Windows and with the AppImage from 0.1.0-rc.6 on. If you use rc.5 on Windows or with the AppImage, download rc.6 manually. Debian packages still require manual updates. On macOS the Keychain item is now named `Oxel`. You may be asked once to allow access.

Videos and sound play inside Oxel. On Windows and Linux that covers H.264 video in MP4 and MOV files. For another video format, use **Show in File Explorer** or **Show in Files** and play it in your own player. HEIC pictures need macOS, or Windows with Microsoft's HEIF and HEVC extensions.

On Linux, use a recent distribution with Vulkan support. The Debian package installs its declared dependencies. The AppImage uses the host's shared libraries and needs FUSE for mounting. Make the downloaded file executable before opening it. Without a Secret Service keyring, sign-ins stay in memory until exit. If you start a keyring later, restart Oxel to use it.

## Build it

You need [stable Rust](https://rustup.rs) and git, and on

- **macOS:** Apple's command line tools (`xcode-select --install`).
- **Linux:** a C compiler, CMake, pkg-config and some development packages. [ci.yml](.github/workflows/ci.yml) has their
  names for Ubuntu.
- **Windows:** the Visual Studio Build Tools with "Desktop development with C++".

```bash
git clone https://github.com/froziiik/Oxel.git
cd Oxel
```

This builds the app and starts it. On a Mac it also signs it for your computer:

```bash
tools/run.sh --release
```

On Windows, run it in Git Bash, or use Cargo directly:

```bash
cargo run --release -p oxel
```

You sign in through github.com with a code, so Oxel never sees your password.

**To look around without an account,** start the fake GitHub server with its demo content:

```bash
cargo run -p testkit --bin demo -- 4810
```

Then start Oxel in a second terminal, with a cache of its own:

```bash
OXEL_HOME=/tmp/oxel-demo OXEL_GITHUB=http://127.0.0.1:4810 OXEL_FAKE_TOKENS=1:demo-1 tools/run.sh
```

On Windows, in PowerShell:

```powershell
$env:OXEL_HOME = "$env:TEMP\oxel-demo"
$env:OXEL_GITHUB = "http://127.0.0.1:4810"
$env:OXEL_FAKE_TOKENS = "1:demo-1"
cargo run -p oxel
```

`OXEL_READ_ONLY=1` blocks every change to GitHub, if you'd rather try your real account that way first.

## Privacy

Oxel has no server and no telemetry. It talks to GitHub directly, and loads the images that pages contain. Your sign-in
is kept in the system's own store: the macOS Keychain, Windows' Credential Manager, or the keyring on Linux. Without a
keyring it lasts until Oxel closes. The cache stays on your computer. Signing out deletes that account's cache.

## Contributing

Bug reports and ideas are welcome in the [issues](https://github.com/froziiik/Oxel/issues). Before you send a pull
request, run what CI runs:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

One rule shapes the code: pages never touch the network. They read from a local store, which a sync engine fills in the
background. [docs/](docs/README.md) explains the architecture, where everything is, and how to add things. If you work on the
interface, [docs/gpui-notes.md](docs/gpui-notes.md) will save you time.

## License

[GPL-3.0-or-later](LICENSE). GitHub's colors and icons come from [Primer](https://github.com/primer) (MIT), and the
other themes are credited in [tools/themes/CREDITS.md](tools/themes/CREDITS.md).

Oxel is an independent project. It isn't affiliated with or endorsed by GitHub.
