# AeroStage

AeroStage saves AeroSpace window-to-workspace assignments and puts them back later.

It talks to the [AeroSpace](https://github.com/nikitabobko/AeroSpace) CLI. It does not replace AeroSpace.

## Requirements

- [AeroSpace](https://github.com/nikitabobko/AeroSpace) installed, with the `aerospace` binary on your `PATH`

## Install

Install AeroStage with Homebrew:

```sh
brew install jonahschueller/tap/aerostage
```

A Homebrew install makes `aerostage` available on the PATH AeroSpace uses, so you can call it directly from your AeroSpace config. For example:

```toml
[mode.main.binding]
alt-shift-s = 'exec-and-forget aerostage restore work'
```

You can build from source with `cargo install --path .`, but a custom install may not be on AeroSpace's PATH. In that case, see [AeroSpace's exec environment variables guide](https://nikitabobko.github.io/AeroSpace/guide#exec-env-vars) to configure its PATH.

## Commands

AeroStage saves named **stages**: snapshots of which windows belong on which AeroSpace workspaces. Capture one after arranging your windows, then restore it later. Restore moves windows that are already open; it does not launch applications.

```sh
aerostage capture work
aerostage restore work
aerostage watch work
aerostage watch status work
aerostage watch reload work
aerostage watch stop work
aerostage list
aerostage show work
```

- `capture [stage]` saves the current workspace arrangement. Omit the stage name to use the default stage. Use `--stdout` to print the stage instead of saving it.
- `restore [stage]` restores a saved arrangement. Windows AeroStage cannot match are left where they are.
- `watch [stage]` restores a stage, then keeps it in sync with AeroSpace while it runs. `watch start [stage]` is the same.
- `watch status [stage]` shows which entries of a watched stage are bound to a window. Add `--json` for JSON output.
- `watch reload [stage]` applies edits made to the stage file while watch runs.
- `watch stop [stage]` stops the watch for a stage.
- `list` shows the saved stages. Add `--json` for JSON output.
- `show [stage]` prints a stage without restoring it.

## Capture

```sh
aerostage capture work
```

Saves the current assignment as `work.toml`. The stage's `name` is that filename, unless you pass `--name`.

Omit the stage name to write the default stage:

```sh
aerostage capture
```

Print the stage to stdout instead of writing a file:

```sh
aerostage capture --stdout
```

`--stdout` cannot be combined with a stage name. A stdout capture has no `name` unless you pass `--name`.

Capture only some workspaces:

```sh
aerostage capture work --workspaces 1,2,3
```

Capture also records each workspace's current layout. `--workspaces` takes a comma-separated list of AeroSpace workspace names. You can use `--default-workspace` to choose where leftover windows go when restoring:

```sh
aerostage capture work --default-workspace 1
```

## Restore

```sh
aerostage restore work
```

Loads `work.toml` and moves matching windows onto the workspaces recorded in the stage.

Omit the stage name to restore the default stage:

```sh
aerostage restore
```

Windows that cannot be matched are left where they are. AeroStage prints a line for each of those on stderr. Use `--from-workspaces` to limit which current workspaces AeroStage looks in:

```sh
aerostage restore work --from-workspaces 1,2
```

Workspace names in a stage and in `--from-workspaces` can be `@focused`; see [Focused workspace](#focused-workspace).

## Watch

```sh
aerostage watch work
```

Restores `work.toml` once, then keeps running and updates the stage file when its windows change. Omit the stage name to watch the default stage. Start it with AeroSpace:

```toml
after-startup-command = ['exec-and-forget aerostage watch']
```

Stop it with `aerostage watch stop work`, or `aerostage watch stop` for the default stage. Watch saves the stage once more before it exits, and `watch stop` returns once the watch has exited, so `aerostage watch stop && aerostage watch` restarts it. Stopping a stage that isn't watched only prints a notice.

`aerostage watch status work` lists the stage's entries and whether each is bound to a window or waiting for one:

```text
Stage 'work' is watched: 2 of 3 entries bound.

WORKSPACE    | APP    | TITLE | STATE
1            | Safari | Docs  | bound
@focused (4) | Slack  |       | bound
2            | Zed    |       | waiting
```

`--json` prints the same entries, plus `"watched": false` when no watch runs for the stage and `"file_edited": true` when the stage file was edited while watching.

`aerostage watch start work` is the long form of `aerostage watch work`. Use it to watch a stage named like a subcommand, such as `stop`.

Watch only manages the windows the stage describes. Each entry in the stage is either bound to a live window or waiting for one:

- When a bound window moves to another workspace, the stage follows it.
- When a bound window closes, its entry stays in the stage and waits. Quitting apps or shutting down the Mac therefore leaves the stage as it was.
- When a new window opens, it can claim a waiting entry: by title first, then by app. Watch moves it to the entry's workspace. If the window had focus, focus follows it.

Watch keeps your edits:

- A title is only updated if it was an exact copy of the window title when the window was bound. Titles you edited stay as written.
- An entry under `@focused` stays `@focused` until its window leaves the workspace `@focused` stood for.
- A workspace's `layout` is updated only if the stage already sets one and a bound window is on that workspace.
- If you edit the stage file while watch runs, watch stops saving it, so your edit is never overwritten. `watch status` and the log show that the file was edited. Run `aerostage watch reload` to apply your edits. Until then, window moves are not saved.

`aerostage watch reload work` works like a restart that keeps the watch running: watch reads the stage file again and restores it exactly as at startup, including layouts and `default_workspace`. Windows of `@focused` entries move to the workspace that has focus when you reload. If the file doesn't parse, reload prints the error and watch keeps running with the stage it had.

Limits:

- Only one watch can run per stage. While it runs, `capture` refuses to write that stage; `capture --stdout` still works.
- Watch never adds windows to the stage. To add new ones, stop watch, capture the stage again, and start watch again.
- Watch reads the stage file only when it starts or reloads. Saving drops comments from the file.

## Stage files

A stage is saved as a `.toml` file. You can edit it by hand; a captured file looks like this:

```toml
name = "work.toml"

[[workspace]]
name = "1"

[[workspace.window]]
app = "Safari"
title = "Inbox"
bundle_id = "com.apple.Safari"

[[workspace]]
name = "2"

[[workspace.window]]
app = "Code"
title = "aerospace-arrangement"
bundle_id = "com.microsoft.VSCode"
```

Optional fields:

| Field               | Meaning                                                                                                                                                                    |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `description`       | Free-text note. Capture leaves this empty.                                                                                                                                 |
| `default_workspace` | If set, leftover live windows (ones the stage did not claim) are moved here. Windows that still look like they belong to an unmatched stage entry are left where they are. |
| `workspace.layout`  | One of `h_tiles`, `v_tiles`, `h_accordion`, or `v_accordion`. Restore flattens the workspace tree, then applies this layout.                                               |

You can drop `title`, `app`, or `bundle_id` when you edit a stage. Restore uses whatever is present to identify windows. If both `app` and `bundle_id` are set, a live window must match both.

Capture records workspace assignments and layouts, but not window focus. Restore matches using app identity and title, then uses workspace and app identity to resolve remaining windows. If a match is ambiguous, or a stage entry has no matching open window, AeroStage leaves that window in place.

## Focused workspace

Use `@focused` wherever a stage or restore takes a workspace name to mean the workspace that is focused when you run `restore`. The name matches AeroSpace's `list-workspaces --focused`.

Bring an app to wherever you are:

```toml
[[workspace]]
name = "@focused"

[[workspace.window]]
app = "Microsoft Teams"
```

Move every leftover window to the workspace you are looking at:

```toml
default_workspace = "@focused"
```

Restore only windows that are on the focused workspace:

```sh
aerostage restore work --from-workspaces @focused
```

You can also capture with `--default-workspace @focused`; the stage keeps `@focused` rather than the workspace that was focused during capture.

Restore looks up the focused workspace once, before it moves any windows, and only if the stage or `--from-workspaces` uses `@focused`. If two workspace entries end up naming the same workspace (for example `@focused` and `"3"` while workspace 3 is focused), their windows are combined. If both entries set a `layout` and the layouts differ, restore stops with an error.

`@focused` is reserved: a workspace in AeroSpace that is literally named `@focused` cannot be referenced from a stage.

## More options

You can also build from source with `cargo install --path .`.

## Configuration

AeroStage works without configuration. To change the default stage or stage directory, create `~/.aerostage/config.toml` or pass another file with `--config path`:

```toml
default_stage = "work.toml"
stage_directory = "/path/to/stages"
```

Without a custom configuration, the default stage is `default.toml` and stages are stored in `~/.aerostage/stages`. The stage directory is created when saving a stage.

When running with `cargo run`, stages are stored in the current working directory.

## Logs

AeroStage logs errors and changes to `~/Library/Logs/aerostage/aerostage.log`. Look there when a command started from AeroSpace doesn't do what you expect.

To see more detail, set `log_level = "debug"` in the configuration, or run a command with `AEROSTAGE_LOG=debug`. Use `log_level = "off"` to turn logging off.
