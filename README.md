<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/hedit-lockup-dark.svg">
    <img src="assets/hedit-lockup-light.svg" width="280" alt="hedit">
  </picture>
</p>
<p align="center"><strong>A native editor that remembers your work.</strong></p>
<p align="center">Code, technical notes, large logs, and remote projects. Free and open source.</p>
<p align="center">
  <a href="https://github.com/MohamedElashri/hedit/releases/latest"><img src="https://img.shields.io/github/v/release/MohamedElashri/hedit?label=Download%20stable&amp;style=for-the-badge&amp;color=196f55" alt="Download the latest stable release"></a>
  <a href="https://ko-fi.com/melashri"><img src="https://img.shields.io/badge/Ko--fi-Leave%20a%20tip-913F51?style=for-the-badge&amp;logo=ko-fi&amp;logoColor=white" alt="Leave a tip on Ko-fi"></a>
</p>
<p align="center">
  <a href="https://github.com/MohamedElashri/hedit/actions/workflows/ci.yml?query=branch%3Amain"><img src="https://github.com/MohamedElashri/hedit/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI on main"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-196f55" alt="MIT licence"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="https://melashri.net/hedit/">Documentation</a> ·
  <a href="https://melashri.net/hedit/plugins/">Plugin development</a> ·
  <a href="CHANGELOG.md">Release notes</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/screenshot-dark.png">
    <img src="docs/images/screenshot-light.png" width="1000" alt="Hedit editing a Rust sensor-analysis project, with folders, file tabs, syntax highlighting, and recovery status">
  </picture>
</p>

hedit is a native text editor for developers and researchers moving between code,
technical notes, logs, and SSH servers. Open files and unsaved notes return when
you reopen the app. Experimental SSH workspaces keep recovery on the remote host.

## Install

Choose your platform's archive from the release's **Assets**, together with its
matching `.sha256` checksum. No compiler is needed for a stable download.

| Platform | Stable download | Requirements |
| --- | --- | --- |
| Linux | [DEB, RPM, AppImage, or tarball](https://github.com/MohamedElashri/hedit/releases/latest) | x86-64 or ARM64; X11/Wayland and OpenGL |
| macOS | [Universal app ZIP](https://github.com/MohamedElashri/hedit/releases/latest) | macOS 11+; Apple Silicon or Intel |
| Windows | [Portable x86-64 ZIP](https://github.com/MohamedElashri/hedit/releases/latest) | Windows 10+; OpenGL-capable driver |

For DEB/RPM/AppImage instructions, see [Linux packages](USER_GUIDE.md#linux-packages).

On Linux and macOS, the installer can choose and authenticate a package.
It pins the final release from before provenance was published. Signed releases
need a GitHub CLI that supports `gh attestation verify`.

```sh
curl -fsSL https://raw.githubusercontent.com/MohamedElashri/hedit/main/install.sh | sh
```

It installs under `~/.local` on Linux or `~/Applications` on macOS. Add
`~/.local/bin` to `PATH` for the command. On Windows, verify and extract the ZIP,
then run **hedit.exe**. macOS builds are not notarized; Windows builds are unsigned.
See [installation and verification](USER_GUIDE.md#installation) for details.

## Quick start

Open a project, jump to a source location, or keep a note from the terminal:

```sh
hedit .
hedit src/main.rs:12:5
printf 'keep this note\n' | hedit -
```

**Ctrl+P** finds files; **Ctrl+Shift+P** runs commands (**Cmd** on macOS).
**F1** opens the offline guide. Enable **Settings → Terminal** for an integrated shell.

## Looks

Real Hedit views from a small sample project. Open a screenshot for the full-size view.

**Edit remotely, with recovery on the host.** This view uses a disposable OpenSSH
server, with execution restricted and an edited file awaiting a separate Save.

[![An SSH workspace showing a remote Rust project and host recovery status](docs/images/ssh.png)](docs/images/ssh.png)

**Pick up an unfinished note.** Type a note without saving a file, close its tab,
reopen the session, and recover it from Closed Files. This demo uses a completed
recovery checkpoint. [Recovery behavior](USER_GUIDE.md#recovery).

[![An unsaved note recovered from Closed Files after reopening the session](docs/images/recovery.gif)](docs/images/recovery.png)

| Review only the changes you want | Keep notes beside their rendered document |
| :---: | :---: |
| [![Git workspace with a syntax-colored diff](docs/images/git.png)](docs/images/git.png) | [![Markdown source beside rendered tables, a diagram, and an equation](docs/images/markdown.png)](docs/images/markdown.png) |
| [File, hunk, and line staging](USER_GUIDE.md#source-control) | [Synchronized Markdown preview](USER_GUIDE.md#markdown-preview) |

| Find a change across the project | Keep related files in view |
| :---: | :---: |
| [![Project-wide search with grouped source matches](docs/images/search.png)](docs/images/search.png) | [![Two Rust files open in independent editor panes](docs/images/split-panes.png)](docs/images/split-panes.png) |
| [Project search and replacement](USER_GUIDE.md#finding-and-navigating) | [Independent editor panes](USER_GUIDE.md#views-and-layout) |

| Run a shell without leaving your project | Choose colors that suit your work |
| :---: | :---: |
| [![Integrated terminal running the sample Rust project](docs/images/terminal.png)](docs/images/terminal.png) | [![Appearance settings with built-in theme previews](docs/images/themes.png)](docs/images/themes.png) |
| [Opt-in terminal](USER_GUIDE.md#integrated-terminal) | [Built-in and custom themes](USER_GUIDE.md#appearance) |

[Documentation](https://melashri.net/hedit/) · [Offline user guide](USER_GUIDE.md) ·
[Plugin development](https://melashri.net/hedit/plugins/) · [Build and contribute](DEVELOPER_GUIDE.md) ·
[Report an issue](https://github.com/MohamedElashri/hedit/issues)

## Support

Tips are optional and help maintain the project.

**[Leave a tip on Ko-fi](https://ko-fi.com/melashri)** · [Project website](https://melashri.net/software/hedit/)

## Licence

Free and open source under the [MIT licence](LICENSE).
