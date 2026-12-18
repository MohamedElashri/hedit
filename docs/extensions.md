# Extensions

Extensions add editing commands, file templates, language providers, syntax/theme
packs and scoped project or external-service integrations using Lua 5.4.
Install a JSON manifest or a versioned `.hedit-plugin` bundle through
**Settings > Extensions > Custom extensions > Install from file**. Commands run from the Command
Palette or a personal key binding; file templates appear under
**New File from Template…**.

Lua works in local buffers on macOS, Linux, and Windows x86-64 and ARM64.
It requires the sandbox support included in the application package. See
[building and testing extensions](../DEVELOPER_GUIDE.md#lua-extension-architecture-and-testing)
for custom builds and platform requirements.

## Declarative example

In **Settings > Extensions > Custom extensions > Install from file**, open
[markdown-task.json](../examples/extensions/markdown-task.json) and select
**Install**. Run **Insert Markdown task** from the Command Palette. The
insertion is one undoable edit. Type over the selected description and press
Tab to leave the snippet field. This example works on macOS, Windows, and Linux
and needs no Lua approval.

## Lua example

In **Settings > Extensions > Custom extensions > Install from file**, open
[markdown-quote.json](../examples/extensions/markdown-quote.json) and select
**Install**. Open **Review permissions…** for the command and choose **Allow
once** or **Approve command**. Select text and run **Quote selection as Markdown**
from the Command Palette. With previews enabled, review the proposal and choose
**Apply changes**. One Undo restores the original text and selections.

Choose the contract for the capability you need:

| Manifest API / SDK | Contract |
| --- | --- |
| API 1 | Declarative snippets, file templates, and [language and theme packs](plugin-services.md#language-and-theme-packs) |
| API 2 | Selection-only Lua transforms, described below |
| API 3 / SDK 1 | [Document edits](plugin-sdk.md), selections, declared inputs and reviewed package resources |
| API 4 / SDK 2 | [Providers](plugin-services.md), native result UI |
| API 5 / SDK 3 | [Scoped services](plugin-broker.md), workspace operations, reviewed native tools/LSP and fixed public HTTPS endpoints |

All versions remain supported. Each capability requires its own reviewed grant;
installing or signing a bundle does not approve its commands or external tools.

## Lua API

This section describes the API 2 selection-only contract.

A script returns a function receiving the selected text, language ID, and declared
settings. Return one UTF-8 replacement string without NUL characters:

```lua
return function(selection, language, settings)
  return "> " .. selection
end
```

hedit calls this function for each selected range and preserves the buffer's
line endings when applying edits. Each call receives a fresh settings table with
validated defaults and user overrides. Settings values are booleans, 32-bit
integers, or strings of at most 256 bytes.

Lua exposes `math`, `string`, `table`, `utf8`, and basic assertion, iteration,
conversion, and type functions. File access, networking, process execution,
module loading, dynamic code loading, and editor APIs are unavailable. A new
worker starts for each invocation; no state persists between invocations.

| Limit | Maximum |
| --- | --- |
| Selected ranges | 16 |
| Combined selected text | 64 KiB |
| Combined replacement text | 256 KiB |
| Lua allocations | 16 MiB |
| Instructions | 1,000,000 |
| Invocation deadline | 2 seconds; 400 ms for save hooks |


## Manifest fields

These fields describe API 1/2 manifests. Newer versions add the fields in their
SDK references and the [manifest schema](../schemas/plugin-manifest.schema.json).

| Field | Purpose |
| --- | --- |
| `api_version` | Use `2` for Lua or `1` for declarative commands. |
| `id` | Unique extension ID. |
| `commands` | One to 16 entries with `id`, `title`, and `action`. |
| `action` | For Lua, use `"kind": "lua"` and a `source` key from `scripts`. Declarative actions use `"kind": "insert_snippet"` or `"kind": "new_file"` and a text `body`. A new-file action also accepts a `language` ID. |
| `scripts` | For Lua, map a filename such as `quote.lua` to its Lua source string. |
| `permissions` | For Lua, declare `selection.read` and `selection.replace`. |
| `settings` | Optional map of keys to `label` and `default`. Defaults can be booleans, integers, or strings. hedit shows controls for these keys in Extensions. |
| `on_save` | Optional command flag. Set to `true` for a Lua command designed to process a full file. |
| `when` | Optional conditions. `languages` lists language IDs, `filename` matches a filename using `*` and `?`, and `selection` is a boolean. All supplied conditions must match. |

Use `extension-id.command-id` in the Command Palette or assign a shortcut in
**Settings → Key Bindings**. Snippets support `${1:default}`, `$1`, `$0`,
`${SELECTION}`, and `${FILE_BASENAME}`. Find templates under **New File from Template…**.

IDs start with a lowercase letter and use up to 48 ASCII lowercase letters,
digits, or hyphens. Use the same format before `.lua` in script names.
Each JSON manifest is limited to 32 KiB and each Lua script to 16 KiB.
Declarative bodies are limited to 2 KiB and 16 lines, with a 128 KiB expansion
limit. hedit loads up to 32 manifests.

## Permissions

| In **Settings → Extensions** | Effect |
| --- | --- |
| **Approve command** | Review one command in the exact installed copy. |
| **Allow once** | Authorize the next attempt in this window. |
| **Lua on Save** | Bind a persistently approved command to one language. It can replace the whole eligible local buffer on Save. Rebind after update or reapproval. |
| **Recent Lua activity** | See the latest 64 command outcomes and durations in this window. |
| Revoke or disable | Remove the applicable Lua approvals. |
| **Update…** | Review the new installed copy. Approve changed commands again. |
| **Uninstall…** | Remove the installed copy and its approvals. Keep the original download. |
| **Reset Lua approvals…** | Back up an unreadable approval file and clear grants for review. |

Save hooks skip remote, read-only, and paged buffers. If a hook fails, Save
writes the current editor text. See the [threat model](extension-security.md)
for consent, confinement, and validation.

## Develop and package

To keep Lua in ordinary files, replace `scripts` with `"script_files": ["quote.lua"]`
and put that file beside the manifest. For nested folders, use a map from logical
Lua names to source paths. The command's `action.source` still uses the logical
name, such as `quote.lua`.

```json
{
  "script_files": {"quote.lua": "src/commands/quote.lua"},
  "module_files": {"format.lua": "src/modules/format.lua"},
  "resource_files": {"defaults": "data/defaults.json"}
}
```

`module_files` and `resource_files` require API 3 or later. Paths are relative to
the manifest with forward slashes. Each directory name and filename stem uses
the extension ID character rules. The CLI reports invalid paths and unreadable
sources with their declared names. Symlinks and parent-directory segments are
rejected. The packer embeds the bytes under their logical names, so the same
bundle works after moving it away from the source directory.

```sh
hedit plugin check extension.json
hedit plugin test extension.json fixtures.json
hedit plugin pack extension.json extension.hedit-plugin --version X.Y.Z
```

Replace `X.Y.Z` with a version for the bundle. `check` validates a manifest and
its referenced source without executing it. `test` runs fixtures inside the same
sandbox used by editor commands. `pack` embeds declared source files in a
self-contained bundle for installation.

A fixture file is a JSON array. Each case names a command and its expected text;
optional `language` and `settings` fields override the declared defaults:

```json
[
  {"command": "markdown-quote.quote", "input": "hello", "expected": "> hello"}
]
```

Install the resulting bundle through **Install from file…**.

For signed releases, use `hedit plugin keygen publisher.key` once and add
`--publisher "Publisher name" --sign-key publisher.key` to the pack command.
Keep the private key outside the files you distribute. Share its printed
fingerprint through a separate channel so users can compare it before trusting
the key. Bundle updates show the release and changed scripts. Signed updates
must use the installed publisher’s key and increase the version. Lua permissions
remain a separate approval.

Provider API 4 / SDK 2 and declarative language/theme packs are described in the
[provider reference](plugin-services.md). The
[broker validation guide](plugin-broker.md#external-tools-and-validation)
describes native checks and deliberate capability limits.

### Package the PDF Viewer

API 6 reserves `hedit.pdf` for the first-party viewer. Its Settings entry is
compiled from `extensions/catalog.json`. Release builds compile the worker
from `extensions/pdf/Cargo.toml` with its lockfile and embed the final executable
and its API 6 manifest in the editor. The manifest binds the executable name,
target, size, and SHA-256 digest. Installation verifies the staged worker
against this manifest and requires user approval before launching it.

`scripts/package-pdf-viewer.py --build --output target/bundled-pdf` stages the
worker, manifest, and dependency notices. Set `HEDIT_BUNDLED_PDF` to that
directory when building and packaging the editor. For manual staging, pass
the final executables as `--artifact TARGET=PATH`. Apply any platform signing
before staging so the manifest records the shipped bytes. Run the native
viewer tests in `pdf-viewer.yml` for each target you ship.

For installation, see the [user guide](../USER_GUIDE.md#pdf-viewer).

## Native filter approval

For an SDK 3 native profile, open **Review resources…**. Select the executable
and check its filename, SHA-256, argument choices, and data scope. Selection
imports a private copy. Approve it separately to grant execution. To update the
copy, reimport and review. Remove tool access or revoke resources to stop use.

| Profile | Input and lifetime |
| --- | --- |
| Filter | Command-supplied text. Separate discover/read grants can add a read-only project copy. |
| Language server | A private project copy and an exact issued document URI. One process per approved source/document scope with finite CPU, traffic, and lifetime. |

Profiles use their own grants and private copies. See the
[broker contract](plugin-broker.md) for results and limits and the
[threat model](extension-security.md) for OS enforcement.

## Workspace recovery

For API 5 workspace edit plans, **Settings → Extensions → Workspace recovery…**
shows retained workspace edits. Select the original directory, inspect each file's
complete original and replacement text, then choose **Resume reviewed edit**,
**Restore originals**, or **Delete recovery history**. Deleting history keeps the
current files. Restoring is an explicit filesystem operation, not editor Undo.

Recovery works after uninstalling the originating extension and never runs its
source. Save affected dirty buffers first. Missing or conflicting files, damaged
journals, and unknown private data remain preserved for review. **Clean up
incomplete preparation** only accepts verified preparation data with no captured
originals. Nothing resumes automatically at startup. See the
[broker threat model](plugin-broker.md#workspace-edits-and-recovery) for limits.
