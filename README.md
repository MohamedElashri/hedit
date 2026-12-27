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

Open files and unsaved notes return when you reopen hedit. SSH workspaces
keep recovery on the remote host.

## Install

| Platform | Stable download | Requirements |
| --- | --- | --- |
| Linux | [DEB, RPM, AppImage, or tarball](https://github.com/MohamedElashri/hedit/releases/latest) | x86-64 or ARM64, X11 or Wayland, OpenGL |
| macOS | [Apple Silicon app ZIP](https://github.com/MohamedElashri/hedit/releases/latest) | macOS 11+ on Apple Silicon |
| Windows | [Portable x86-64 ZIP](https://github.com/MohamedElashri/hedit/releases/latest) | Windows 10+, OpenGL |

See the [installation guide](USER_GUIDE.md#installation) for the installer,
checksum verification, and platform-specific steps.

## Quick start

| To | Use |
| --- | --- |
| Open the current project | `hedit .` |
| Jump to a line and column | `hedit src/main.rs:12:5` |
| Find a file or run a command | **Ctrl+P** or **Ctrl+Shift+P**. Use **Cmd** on macOS. |
| Read the guide offline | **F1** |

## Looks

| Edit over SSH | Resume an unsaved note |
| :---: | :---: |
| [![Remote Explorer and an SSH recovery status](docs/images/ssh.png)](docs/images/ssh.png) | [![Unsaved Markdown note restored after restart](docs/images/recovery.gif)](docs/images/recovery.png) |
| [Host-side recovery](USER_GUIDE.md#ssh-remote-workspaces) | [Local session recovery](USER_GUIDE.md#recovery) |

| Stage selected changes | Preview Markdown |
| :---: | :---: |
| [![Git workspace with a syntax-colored diff](docs/images/git.png)](docs/images/git.png) | [![Markdown source and rendered tables, equation, and diagram](docs/images/markdown.png)](docs/images/markdown.png) |
| [File, hunk, and line staging](USER_GUIDE.md#source-control) | [Synchronized preview](USER_GUIDE.md#markdown-preview) |

| Search a project | Arrange editor groups |
| :---: | :---: |
| [![Project search with grouped matches](docs/images/search.png)](docs/images/search.png) | [![Two Rust files open in separate editor panes](docs/images/split-panes.png)](docs/images/split-panes.png) |
| [Search and replace](USER_GUIDE.md#finding-and-navigating) | [Split views and tabs](USER_GUIDE.md#views-and-layout) |

| Use an integrated shell | Choose a theme |
| :---: | :---: |
| [![Integrated terminal running a Rust project](docs/images/terminal.png)](docs/images/terminal.png) | [![Appearance settings with built-in theme previews](docs/images/themes.png)](docs/images/themes.png) |
| [Optional terminal](USER_GUIDE.md#integrated-terminal) | [Built-in and custom themes](USER_GUIDE.md#appearance) |

[User guide](USER_GUIDE.md) · [Build and contribute](DEVELOPER_GUIDE.md) ·
[Report an issue](https://github.com/MohamedElashri/hedit/issues)

## Support

Tips are optional and help maintain the project.

**[Leave a tip on Ko-fi](https://ko-fi.com/melashri)** · [Project website](https://melashri.net/software/hedit/)

## Licence

Free and open source under the [MIT licence](LICENSE).
