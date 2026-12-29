# OpenIDEA Mise

Mise integration for OpenIDEA. The plugin provides a project task center,
installed-tool and environment inspection, dynamic run configurations, Mise TOML
navigation and debugging for supported Mise tasks.

The plugin targets OpenIDEA Plugin API 1.26 (OpenIDEA v0.1.63) and runs as a
sandboxed `wasm32-wasip2` component.

## Features

- Browse, search and run `mise` tasks from the Mise tool window.
- Inspect installed tools and the environment reported by the current project.
  Tools are grouped by the configuration that selected them, with distinct
  nested-project, project, inherited, global, system, and unselected-installed
  sections.
- Follow Mise's parent, global, local, environment-specific, and nested
  configuration hierarchy from the active editor directory. The Configuration
  tab shows the files reported by `mise config ls --json` and the effective
  source of tasks and tools.
- Visualize task dependencies, post-dependencies, wait-for edges, missing tasks,
  and cycles.
- Complete and navigate task names in Mise TOML files, with task hover,
  Rename/Find Usages indexing, Run gutter actions, Shell script injection, and
  a quick fix that converts TOML 1.1 multiline task environments to dotted
  keys understood by TOML 1.0-only language servers.
- Show Mise-aware Structure entries, live diagnostics, and semantic highlighting
  while editing unsaved TOML documents.
- Recognize Mise File Tasks under `mise-tasks`, `.mise-tasks`, `mise/tasks`,
  `.mise/tasks`, and `.config/mise/tasks`, including `#MISE` metadata completion,
  dependency navigation, diagnostics, highlighting, and Run gutter actions.
- Apply the official Mise icon dynamically to recognized configuration files,
  File Task folders, and File Task sources in the project tree.
- Use generated Run Configurations named exactly after each task. The Tasks
  view deliberately exposes Run only; debugging is done from the generated
  configuration in OpenIDEA's Run/Debug selector. The plugin keeps the API 1.4
  `run-configurations` export for compatibility and also supplies the API 1.9+
  Launch Configuration export with environment and debugger metadata. Direct
  Node.js, Python and .NET commands, plus supported File Tasks, can attach the
  native OpenIDEA debugger. Per-task debugger overrides cover wrappers that
  cannot be inferred safely.

Environment variables whose names look sensitive are masked by default. A
revealed value remains in the current tool-window session and is never written
to plugin storage.

## Capabilities

- `project.read` lets the plugin associate Mise configuration files with the
  open project and publish editor/indexing features.
- `editor.read` lets document-change events invalidate Mise state without
  forcing the user to save before live editor providers are recomputed.
- `storage` caches task and tool metadata so editor features do not invoke a
  process. Environment values are deliberately excluded.
- `events` invalidates that cache when Mise files change and reacts to plugin
  settings changes.
- Optional `process:mise` runs the locally installed `mise` executable for
  refresh, tasks and generated run configurations. If
  this high-risk capability is denied, TOML editing features still work and the
  tool window reports that refresh is unavailable.
- Optional `build.read` and `project.structure` let the plugin list JDKs and
  supply a root module JDK in trusted projects.
- Optional `project.write` is used only by the explicit legacy target
  migration command. Normal Run, Debug and refresh work without it.

## Environments and task arguments

Choose an environment in the Mise window. The selector suggests names from
project files such as `mise.test.toml` and `.mise.dev.local.toml`. For ignored
files or multiple environments, choose **Custom…**, enter a name or a comma-separated
list, and click **Apply**. The plugin remembers the selection per project and
refreshes tasks, tools, configuration files, environment variables and optional
root JDK synchronization.

In **Run → Edit Configurations**, edit a detected task or add **Mise Task** to
search for another task. Detected configurations keep their task identity.
The directory can be absolute within the project, project-relative or start with
`$PROJECT_DIR$/`. Choose one of the following environment settings.

| Selection | Example for task `dev` with project default `test` |
| --- | --- |
| Project default | `mise -E test run dev` |
| A named environment, e.g. `staging` | `mise -E staging run dev` |
| No explicit environment | `mise run dev` (Mise can still inherit `MISE_ENV`) |

Run and Debug resolve the same selection at launch. Existing configurations
inherit the project default. **Force execution** and **Skip dependencies** add
`--force` and `--skip-deps`. The Mise options field accepts `--jobs=N`,
`--output=prefix|interleave|keep-order|quiet`, `--continue-on-error`, `--skip-tools`,
`--verbose`, `--quiet`, `--raw` and `--locked`. Use streaming output for Debug.
The preview shows the equivalent Run command. Debug options are temporary.
The debugger selector follows automatic detection and task rules, requires
supported Java injection, or disables debugging for the configuration.

For example, save the following task and click **Run** in the Mise window.

```toml
[tasks.greet]
usage = '''
arg "<audience>" {
  choices "team" "world"
}
flag "--message <message>" default="Hello"
flag "--verbose"
'''
run = 'echo "$usage_message $usage_audience"'
```

The form reads `mise tasks info <task> --json` on demand. Choose an audience
and optionally enter a message. Mise supplies omitted defaults. One-off forms
run in a terminal, keeping their arguments separate from saved configurations.
To reuse values with Run and Debug, fill in the same fields in the configuration
editor. Use **Manual arguments** for custom argv or unsupported usage schemas.
Quotes group arguments with spaces. The editor does not expand shell expressions.
The plugin masks recognized sensitive options in previews and rejects them in
saved forms. Arguments may appear in IDE configuration files or process output.
Keep secrets in the Mise environment.

## Generated run configurations

On API 1.9+ hosts they are exposed as Launch Configurations; hosts and
integrations using the legacy Run Configuration export still receive the same
task names, commands, and working directories. They can use Debug from the
Run/Debug selector when the plugin safely recognizes a direct Node.js, Python,
.NET, JavaScript/TypeScript File Task, Python File Task, Go File Task, or DLL
File Task command. For `npm run`, `pnpm run`, `yarn run`, and `bun run`, the
plugin reads the matching `package.json` script and attaches only when it
recognizes a Node.js tool, narrowing the child process by the script launcher
(for example `vite`). Compiler wrappers such as `go run` are not guessed
because the debugger could attach to the wrong child. Use **Task debugger
overrides** in the Mise plugin settings for those tasks, optionally narrowing
the child process with **Command contains**.

The tool window follows the focused editor directory by default. Disable
**Follow the active editor directory** in the plugin settings to resolve all
Mise data from the project root instead. Generated Run Configurations use the
project-root context because OpenIDEA's configuration provider is project
scoped; a task selected from a nested context is opened in a terminal with
`mise -C <directory> run <task>`.

When Mise reports an untrusted configuration, the tool window shows explicit
**Trust** and **Cancel** actions. Trust invokes `mise --yes trust` in the active
context, then refreshes the view.

## Debug a Mise task from the IDE toolbar

Select the generated task in the Run/Debug selector and choose **Local
machine**. Click **Run** for the ordinary `mise run dev`, or **Debug** for
the same task with temporary debugger options. The Mise tool window's
Run action always starts a normal run. No second task is required.

```toml
[tasks.dev]
run = "java -jar target/app.jar"
```

For inline tasks at the project root, leave **Task debugger
overrides** on **auto**. The toolbar prepares the following launches.

| Task command | Debug behavior |
| --- | --- |
| `java -jar target/app.jar` or `java -cp target/classes demo.Application` | Mise uses a temporary Bash shell to add JDWP directly to the Java invocation on a dynamic loopback port. Requires Bash and /dev/fd on Unix. |
| `run = ["mvn package", "java -jar target/app.jar"]` | Build normally and attach only to the final application. |
| `mvn spring-boot:run` or `./mvnw spring-boot:run` | Forward `-Dspring-boot.run.jvmArguments` to suspend the application JVM. |
| `./gradlew bootRun` or `gradle :app:run` | Forward `--debug-jvm` to the final Gradle task. Its debug port must be available (usually 5005). |

Maven and Gradle tasks must forward trailing arguments and print the JDWP
listening line. Keep the listener on loopback. Automatic injection skips
other compound scripts, custom shells and existing debug flags. Direct Java tasks
can use usage fields. Maven and Gradle wrapper tasks with usage specifications
skip injection because the task parser may consume the debug option. Java commands with a fixed JDWP listener can use child attachment
instead. For other wrappers, enable JDWP on the application JVM and set
**Task debugger overrides** to `java` with **Command contains** set to the
main class. This selects the process without adding flags. OpenIDEA waits
up to 60 seconds for a matching child. A short-lived process can exit first.

## Use the Mise JDK for the root module

Grant `process:mise`, `build.read` and `project.structure` in a trusted
project. Enable **Use the Mise JDK for the root module** in the plugin
settings and run **Mise: Refresh Project**. Successful tool-window refreshes
and saved Mise configuration changes also trigger synchronization.

The plugin matches the project root's `JAVA_HOME` (or the active installed
Java tool's path) against OpenIDEA's detected JDKs. It supplies the matching
SDK to module `.` in memory. Explicit user module settings take priority.
Turning off the option or removing the JDK selection clears the contribution.
If the JDK is missing from OpenIDEA's list, make it discoverable and refresh.

This leaves the project default JDK, other modules and `.openidea/settings.toml`
untouched. API 1.26 exposes no setters for Maven home or the Maven user settings
file. For Maven builds that need the Mise environment, use a Mise task.

## Development

Requirements:

- Node.js 22+ for the web form tests
- Rust 1.98.1 with `wasm32-wasip2`
- `mise`
- the `openidea-plugin` CLI pinned to v0.1.63 for reproducible builds

Common commands:

```sh
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
openidea-plugin build .
openidea-plugin check .
```

With mise, the complete local workflow is:

```sh
mise run check
mise run package-local
```

`package-local` builds and validates an unsigned
`dist/winlans.mise-<version>-local.oiplugin` that can be installed from disk.
It does not read or use the production publisher signing key. The signed
release path remains `scripts/build-package.sh`. Verify the local artifact with
`sha256sum -c dist/winlans.mise-<version>-local.oiplugin.sha256`.

The project-level `mise.toml` pins Rust and exposes the complete build,
validation, unsigned local packaging, and signed release packaging workflows.
If Mise blocks the file on first use, review it and run `mise trust mise.toml`
before invoking these tasks.

## Migrating from the Mise Run Target

The plugin no longer registers the `mise.exec` wrapper. Generated tasks keep
their existing IDs and run `mise run <task>` directly on **Local machine**.
For a non-Mise command that needs the Mise environment, define a Mise task
for it and select the generated configuration.

If a configuration still shows `@ plugin-target:12:winlans.misemise.exec`
or reports “plugin run target is no longer available”:

1. Save outstanding edits. Run **Mise: Migrate Legacy Targets to Local Machine**
   from the command palette in the affected project. Grant `project.write`
   for this operation. Refresh detects old selections without writing files.
2. Reopen the project. Review any changes to shared project files. You can
   revoke `project.write` afterwards. Running the migration again is safe.

The command updates only matching selectors in `.openidea/settings.toml`,
`.openidea/run.toml` and `.openidea/run.local.toml`. It covers the project
default, PHP and Node targets, Python's target interpreter (reset to automatic
discovery), saved configurations and templates. It leaves other targets,
commands, arguments, environments and before-launch tasks alone.

For global settings, or to migrate manually without write access, choose
**Local machine** under **Settings › Run Targets** and **Run on** for affected
configurations and templates. Check the language settings for PHP, Node and
Python too. The old `registerRunTarget` setting is ignored.

## Troubleshooting

- If tasks change when moving between folders, this is Mise's normal hierarchy
  behavior. The footer shows the active directory context and the Configuration
  tab shows the loaded chain.
- If the Run/Debug selector does not show Mise tasks, ensure a supported
  root-level marker such as `mise.toml`, `.mise.toml`, `.tool-versions`, or
  `.miserc.toml` exists, the project is trusted, and the optional
  `process:mise` capability is granted. Then refresh the project or reopen it.
- Mise accepts TOML 1.1 multiline inline tables, but Taplo/Better TOML may
  still diagnose them with messages such as `expected new line`. Use
  **Alt+Enter → Mise: Convert multiline env to TOML 1.0-compatible keys**;
  task `env` completion also emits the compatible dotted-key form.
- Shell language injection for task `run`/`script` values is isolated from
  Mise's TOML providers, so injected commands are never parsed again as a
  complete TOML document.

Release notes are maintained in [CHANGELOG.md](CHANGELOG.md). See the [release
runbook](docs/releasing.md) for signing-key, GitHub Environment, and automatic
Marketplace publication details.

## Security

The plugin does not request network access. It runs only the approved `mise`
program in the open project, passes arguments as argv without shell
concatenation, and does not execute a process from completion, hover,
navigation, indexing, or injection providers. Sensitive environment values are
never written to plugin storage or logs.

## License

Apache-2.0. This project is an independent OpenIDEA port inspired by
`134130/intellij-mise`, also licensed under Apache-2.0.
