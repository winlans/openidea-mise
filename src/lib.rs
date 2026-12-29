mod doctor;
mod graph;
mod java_sdk;
mod launch;
mod migration;
mod mise;
mod model;
mod modules;
mod profile;
mod state;
mod task_form;
mod toml_support;
mod toolchain;

use crate::model::{MiseTask, Snapshot, task_configuration_id};
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Debugger, Error, Event, Invocation, LaunchConfigurations, NotificationLevel, Plugin,
    PluginLaunchConfiguration, PluginRunConfiguration, RunConfigurations, host, register_plugin,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const VIEW: &str = "mise";
#[derive(Default)]
pub struct OpenideaMise {
    snapshots: BTreeMap<String, Snapshot>,
    pinned: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DebugTaskRule {
    task: String,
    debugger: String,
    #[serde(default)]
    command_contains: String,
}

enum SnapshotMode {
    Cached,
    Refresh,
    Doctor,
}

impl OpenideaMise {
    fn root(ctx: &Invocation) -> Result<(openidea_plugin::Project, String), Error> {
        let project = ctx
            .project()
            .ok_or_else(|| Error::Invalid("open a project first".into()))?;
        let root = project.root()?;
        Ok((project, root))
    }

    fn root_and_context(
        ctx: &Invocation,
    ) -> Result<(openidea_plugin::Project, String, String), Error> {
        let (project, root) = Self::root(ctx)?;
        let context = if host::setting_bool("followEditorContext").unwrap_or(true) {
            ctx.editor()
                .map(|editor| context_directory(&root, &editor.path()))
                .unwrap_or_else(|| root.clone())
        } else {
            root.clone()
        };
        Ok((project, root, context))
    }

    fn view_context(
        &self,
        ctx: &Invocation,
    ) -> Result<(openidea_plugin::Project, String, String), Error> {
        let (project, root, mut dir) = Self::root_and_context(ctx)?;
        if let Some(pin) = self.pinned.get(&root) {
            dir = pin.clone();
        }
        Ok((project, root, dir))
    }

    fn snapshot(&mut self, root: &str, context: &str) -> Snapshot {
        let key = snapshot_key(root, context);
        if let Some(snapshot) = self.snapshots.get(&key) {
            return snapshot.clone();
        }
        let snapshot = state::load(root, context)
            .ok()
            .flatten()
            .unwrap_or_else(|| Snapshot {
                project: root.to_owned(),
                context: context.to_owned(),
                errors: vec!["Refresh to load Mise data for this project.".into()],
                ..Default::default()
            });
        self.snapshots.insert(key, snapshot.clone());
        snapshot
    }

    fn snapshot_for_run_configurations(&mut self, root: &str) -> Snapshot {
        let mut snapshot = self.snapshot(root, root);
        let Some(project) = host::project_of(root) else {
            return snapshot;
        };

        // Run configurations may be requested before the Mise tool window has
        // ever opened. Refresh just the inexpensive task list here so the
        // first Run/Debug chooser already contains the project's Mise tasks.
        // A transient CLI failure keeps the last good cache available.
        match load_tasks(&project, root) {
            Ok(tasks) => {
                snapshot.project = root.to_owned();
                snapshot.context = root.to_owned();
                snapshot.tasks = tasks;
                snapshot.trust_required = false;
                let _ = state::save(&snapshot);
                self.snapshots
                    .insert(snapshot_key(root, root), snapshot.clone());
            }
            Err(error) if mise::requires_trust(&error) => {
                snapshot.tasks.clear();
                snapshot.trust_required = true;
            }
            Err(_) => {}
        }
        snapshot
    }

    fn refresh_context(
        &mut self,
        project: &openidea_plugin::Project,
        root: &str,
        context: &str,
        files: &[String],
    ) -> Snapshot {
        let mut snapshot = self.snapshot(root, context);
        snapshot.project = root.to_owned();
        snapshot.context = context.to_owned();
        snapshot.errors.clear();
        snapshot.trust_required = false;

        match load_tasks(project, context) {
            Ok(tasks) => snapshot.tasks = tasks,
            Err(error) if mise::requires_trust(&error) => {
                snapshot.tasks.clear();
                snapshot.tools.clear();
                snapshot.configs.clear();
                snapshot.environment.clear();
                snapshot.trust_required = true;
                snapshot.errors.push(
                    "Mise configuration is not trusted. Trust it to load project tasks, tools, and environment."
                        .into(),
                );
            }
            Err(error) => snapshot.errors.push(format!("Tasks: {error}")),
        }
        if !snapshot.trust_required {
            match mise::tools(project, context) {
                Ok(tools) => snapshot.tools = tools,
                Err(error) => snapshot.errors.push(format!("Tools: {error}")),
            }
            match mise::environment(project, context) {
                Ok(environment) => snapshot.environment = environment,
                Err(error) => {
                    snapshot.environment.clear();
                    snapshot.errors.push(format!("Environment: {error}"));
                }
            }
            match mise::config_files(project, context, root) {
                Ok(configs) => snapshot.configs = configs,
                Err(error) => snapshot.errors.push(format!("Configuration: {error}")),
            }
        }

        if snapshot.errors.is_empty()
            && host::setting_bool("syncJavaSdk").unwrap_or(false)
            && let Err(error) = java_sdk::sync(project, root, Some(&snapshot))
        {
            snapshot.errors.push(format!("Mise JDK: {error}"));
        }

        if migration::needed(project) {
            snapshot.errors.push("This project still selects the retired Mise target. Run “Mise: Migrate Legacy Targets to Local Machine” and reopen the project.".into());
        }

        if let Err(error) = state::save(&snapshot) {
            snapshot.errors.push(format!("Cache: {error}"));
        }
        if let Err(error) = configure_file_icons(project, &snapshot, files)
            && !matches!(error, Error::Denied(_))
        {
            snapshot.errors.push(format!("File icons: {error}"));
        }
        self.snapshots
            .insert(snapshot_key(root, context), snapshot.clone());
        snapshot
    }

    #[cfg(test)]
    fn refresh(&mut self, ctx: &Invocation) -> Result<Snapshot, Error> {
        let (project, root, context) = self.view_context(ctx)?;
        Ok(self.refresh_context(&project, &root, &context, &modules::files(&project)))
    }

    fn post_snapshot(
        &mut self,
        ctx: &Invocation,
        mode: SnapshotMode,
        session_id: Option<&str>,
        request_id: Option<u64>,
    ) -> Result<(), Error> {
        let (project, root, mut context) = self.view_context(ctx)?;
        let refresh = !matches!(mode, SnapshotMode::Cached);
        let files = refresh.then(|| modules::files(&project));
        let modules = files.as_ref().map(|paths| modules::discover(paths, &root));
        if let Some(dirs) = &modules
            && self
                .pinned
                .get(&root)
                .is_some_and(|d| d != &root && !dirs.contains(d))
        {
            self.pinned.remove(&root);
            context = Self::root_and_context(ctx)?.2;
        }
        let snapshot = if let Some(files) = files {
            self.refresh_context(&project, &root, &context, &files)
        } else {
            self.snapshot(&root, &context)
        };
        let mut message = snapshot_message(&snapshot, session_id, request_id);
        message["profile"] = json!(profile::selected(&root));
        if matches!(mode, SnapshotMode::Doctor) {
            message["checks"] = doctor::report(&project, &snapshot);
        }
        message["pinned"] = json!(self.pinned.get(&root));
        if let Some(dirs) = modules {
            message["modules"] = json!(dirs);
            message["profiles"] = json!(profile::choices(&project, &context));
        }
        host::post_view_message(VIEW, &message.to_string())
    }

    fn trust_configuration(
        &mut self,
        ctx: &Invocation,
        session_id: Option<&str>,
        request_id: Option<u64>,
    ) -> Result<(), Error> {
        let (project, _, context) = self.view_context(ctx)?;
        mise::trust(&project, &context).map_err(Error::Failed)?;
        self.post_snapshot(ctx, SnapshotMode::Refresh, session_id, request_id)
    }

    fn run_task(
        &mut self,
        ctx: &Invocation,
        task_name: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let (_, root, context) = Self::root_and_context(ctx)?;
        self.run_with_args(&root, &context, task_name, &[])
    }

    fn run_with_args(
        &mut self,
        root: &str,
        context: &str,
        task_name: Option<&str>,
        extra: &[String],
    ) -> Result<Option<String>, Error> {
        let task_name = match task_name {
            Some(name) => validate_task_name(name)?.to_owned(),
            None => {
                let snapshot = self.snapshot(root, context);
                let items: Vec<_> = snapshot
                    .tasks
                    .iter()
                    .map(|task| {
                        openidea_plugin::PickItem::new(&task.name, &task.name)
                            .description(&task.description)
                    })
                    .collect();
                let Some(chosen) = host::pick("Run Mise task", &items)? else {
                    return Err(Error::Cancelled);
                };
                let name = snapshot
                    .tasks
                    .iter()
                    .find(|task| task.name == chosen)
                    .map(|task| task.name.as_str())
                    .ok_or_else(|| Error::NotFound(format!("mise task {chosen}")))?;
                validate_task_name(name)?.to_owned()
            }
        };
        if same_path(root, context) || self.pinned.get(root).is_some_and(|p| same_path(p, context))
        {
            let configuration = modules::id(root, context, &task_name);
            match host::start_run(&configuration, extra, false) {
                Ok(operation) => return Ok(Some(operation)),
                Err(run_error) => {
                    return self.open_task_terminal(
                        &task_name,
                        root,
                        context,
                        extra,
                        Some(&run_error),
                    );
                }
            }
        }
        self.open_task_terminal(&task_name, root, context, extra, None)
    }

    fn open_task_terminal(
        &self,
        task_name: &str,
        root: &str,
        context: &str,
        extra: &[String],
        run_error: Option<&Error>,
    ) -> Result<Option<String>, Error> {
        let mut args = profile::prefix(&profile::selected(root));
        if !same_path(root, context) {
            args.extend(["-C".into(), context.into()]);
        }
        args.extend(["run".into(), task_name.into()]);
        args.extend_from_slice(extra);
        mise::terminal(&format!("Mise: {task_name}"), &args).map_err(
            |terminal_error| {
                Error::Failed(match run_error {
                    Some(run_error) => format!(
                        "could not run mise task {task_name}: Run tool: {run_error}; terminal fallback: {terminal_error}"
                    ),
                    None => format!(
                        "could not run mise task {task_name} in {context}: {terminal_error}"
                    ),
                })
            },
        )?;
        host::notify(
            NotificationLevel::Info,
            "Mise task opened in terminal",
            &if run_error.is_some() {
                format!(
                    "The Run configuration was unavailable, so `{task_name}` was started in a terminal."
                )
            } else {
                format!("`{task_name}` was started in the active Mise context `{context}`.")
            },
        );
        Ok(Some(format!(
            "terminal:{}",
            task_configuration_id(task_name)
        )))
    }

    fn invalidate(&mut self, ctx: &Invocation) {
        self.invalidate_memory(ctx);
        let Ok((_, root)) = Self::root(ctx) else {
            return;
        };
        state::delete(&root);
    }

    fn invalidate_memory(&mut self, ctx: &Invocation) {
        let Ok((_, root)) = Self::root(ctx) else {
            return;
        };
        let prefix = format!("{}\0", comparable_path(&root));
        self.snapshots.retain(|key, _| !key.starts_with(&prefix));
    }

    fn post_invalidation(&self, ctx: &Invocation, refresh: bool) {
        let Ok((_, root)) = Self::root(ctx) else {
            return;
        };
        let _ = post_message(
            json!({"op":"invalidate","project":root,"refresh":refresh}),
            None,
            None,
        );
    }
}

impl Plugin for OpenideaMise {
    fn activate(&mut self, _ctx: &openidea_plugin::Context) -> Result<(), Error> {
        let globs = [
            "**/mise*.toml",
            "**/.mise*.toml",
            "**/mise/**/*.toml",
            "**/.mise/**/*.toml",
            "**/.config/mise*.toml",
            "**/.config/mise/**/*.toml",
            "**/.miserc*.toml",
            "**/.tool-versions",
            "**/mise-tasks/**",
            "**/.mise-tasks/**",
            "**/mise/tasks/**",
            "**/.mise/tasks/**",
            "**/.config/mise/tasks/**",
        ];
        host::subscribe(openidea_plugin::EventKind::SettingsChanged)?;
        host::subscribe_paths("file-saved", &globs)?;
        host::subscribe_paths("files-changed", &globs)?;
        host::subscribe_paths("document-changed", &globs)?;
        Ok(())
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "show" => {
                host::reveal_view(VIEW)?;
                Ok(None)
            }
            "refresh" => {
                self.post_snapshot(ctx, SnapshotMode::Refresh, None, None)?;
                host::reveal_view(VIEW)?;
                Ok(None)
            }
            "migrate-targets" => {
                let (project, _) = Self::root(ctx)?;
                let count = migration::apply(&project)?;
                let message = if count == 0 {
                    "No legacy Mise targets found in project files. Check global Run Targets if an old target still appears.".to_owned()
                } else {
                    let _ = host::refresh_run_configurations(Some(&project));
                    format!(
                        "Updated {count} project file(s). Reopen the project to reload its settings."
                    )
                };
                host::notify(NotificationLevel::Info, "Mise target migration", &message);
                Ok(None)
            }
            "prepare-task" => launch::prepare(ctx, arg),
            "run-task" => match self.run_task(ctx, arg) {
                Ok(result) => Ok(result),
                Err(error) => {
                    notify_run_error(arg, &error);
                    Err(error)
                }
            },
            _ => Err(Error::NotFound(format!("command {id}"))),
        }
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        let mut sync_jdk = false;
        let mut refresh_debuggers = false;
        let mut settings_changed = false;
        for event in events {
            match event {
                Event::FileSaved(path) if is_hierarchy_path(path) => {
                    sync_jdk = true;
                    self.invalidate(ctx);
                    self.refresh_icons(ctx);
                    self.post_invalidation(ctx, true);
                }
                Event::FilesChanged(changes)
                    if changes
                        .created
                        .iter()
                        .chain(&changes.modified)
                        .chain(&changes.removed)
                        .any(|path| is_hierarchy_path(path)) =>
                {
                    sync_jdk = true;
                    self.invalidate(ctx);
                    self.refresh_icons(ctx);
                    self.post_invalidation(ctx, true);
                }
                Event::DocumentChanged(change) if is_hierarchy_path(&change.path) => {
                    self.invalidate_memory(ctx);
                    self.post_invalidation(ctx, false);
                }
                Event::Other { kind, data } if kind == "settings-changed" => {
                    if let Ok(keys) = serde_json::from_str::<Vec<String>>(data) {
                        settings_changed |= keys.iter().any(|key| key == "syncJavaSdk");
                        refresh_debuggers |= keys.iter().any(|key| key == "debugTaskRules");
                        if keys.iter().any(|key| key == "discoverModules") {
                            self.pinned.clear();
                            refresh_debuggers = true;
                            self.post_invalidation(ctx, true);
                        }
                    }
                }
                _ => {}
            }
        }
        if (sync_jdk || refresh_debuggers)
            && let Some(project) = ctx.project()
        {
            let _ = host::refresh_run_configurations(Some(&project));
        }
        if (sync_jdk || settings_changed)
            && let Ok((project, root)) = Self::root(ctx)
        {
            if host::setting_bool("syncJavaSdk").unwrap_or(false) {
                if let Err(error) = java_sdk::sync(&project, &root, None) {
                    host::notify(NotificationLevel::Error, "Mise JDK", &error);
                }
            } else if settings_changed {
                let _ = project.set_structure(&Default::default());
            }
        }
    }
}

impl OpenideaMise {
    fn refresh_icons(&mut self, ctx: &Invocation) {
        let Ok((project, root)) = Self::root(ctx) else {
            return;
        };
        let snapshot = self.snapshot(&root, &root);
        let _ = configure_file_icons(&project, &snapshot, &modules::files(&project));
    }
}

impl Views for OpenideaMise {
    fn render(
        &mut self,
        view: &str,
        _viewport: Option<Viewport>,
        _ctx: &Invocation,
    ) -> Result<View, Error> {
        if view != VIEW {
            return Err(Error::NotFound(view.into()));
        }
        Ok(View::message("Mise is shown by the plugin's web view."))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        if view != VIEW && view != task_form::VIEW {
            return Err(Error::NotFound(view.into()));
        }
        match event {
            ViewEvent::Message(message) => {
                let Ok(value) = serde_json::from_str::<Value>(&message) else {
                    return Ok(());
                };
                let session_id = message_session_id(&value);
                let request_id = message_request_id(&value);
                if view == task_form::VIEW
                    || matches!(value["op"].as_str(), Some("taskForm" | "pickPath"))
                {
                    return task_form::reply(ctx, view, &value, self);
                }
                match value.get("op").and_then(Value::as_str) {
                    Some("setModule") => {
                        let result = (|| {
                            let (project, root) = Self::root(ctx)?;
                            let dir = value["module"]
                                .as_str()
                                .ok_or_else(|| Error::Invalid("Missing module".into()))?;
                            if dir.is_empty() {
                                self.pinned.remove(&root);
                            } else if dir == root
                                || modules::discover(&modules::files(&project), &root).contains(dir)
                            {
                                self.pinned.insert(root, dir.to_owned());
                            } else {
                                return Err(Error::Invalid(
                                    "Unknown module. Refresh the project.".into(),
                                ));
                            }
                            self.post_snapshot(ctx, SnapshotMode::Refresh, session_id, request_id)
                        })();
                        result.or_else(|e| post_error(&e.to_string(), session_id, request_id))
                    }
                    Some("manageTool") => {
                        let result = self.view_context(ctx).and_then(|(project, root, dir)| {
                            let started = toolchain::execute(&project, &root, &dir, &value)?;
                            Ok(json!({"op":"toolResult","started":started}))
                        });
                        match result {
                            Ok(reply) => post_message(reply, session_id, request_id),
                            Err(e) => post_error(&e.to_string(), session_id, request_id),
                        }
                    }
                    Some("setProfile") => {
                        let result = (|| {
                            let (project, root) = Self::root(ctx)?;
                            let name = value["profile"]
                                .as_str()
                                .ok_or_else(|| Error::Invalid("Missing environment".into()))?;
                            profile::set(&root, name)?;
                            self.invalidate(ctx);
                            let _ = host::refresh_run_configurations(Some(&project));
                            self.post_snapshot(ctx, SnapshotMode::Refresh, session_id, request_id)
                        })();
                        result.or_else(|e| post_error(&e.to_string(), session_id, request_id))
                    }
                    Some(operation @ ("ready" | "refresh" | "sync" | "doctor")) => {
                        let mode = match operation {
                            "sync" => SnapshotMode::Cached,
                            "doctor" => SnapshotMode::Doctor,
                            _ => SnapshotMode::Refresh,
                        };
                        match self.post_snapshot(ctx, mode, session_id, request_id) {
                            Ok(()) => Ok(()),
                            Err(error) => post_error(&error.to_string(), session_id, request_id),
                        }
                    }
                    Some("trust") => match self.trust_configuration(ctx, session_id, request_id) {
                        Ok(()) => Ok(()),
                        Err(error) => post_error(&error.to_string(), session_id, request_id),
                    },
                    Some("runTask") => {
                        let name = value.get("task").and_then(Value::as_str);
                        let result = (|| {
                            let (_, root, context) = self.view_context(ctx)?;
                            if value.get("context").is_some_and(|c| c != &context)
                                || value
                                    .get("profile")
                                    .is_some_and(|p| p != &profile::selected(&root))
                            {
                                return Err(Error::Invalid(
                                    "Mise context changed. Refresh before running.".into(),
                                ));
                            }
                            let args = task_form::arguments(&value["args"])?;
                            // start_run appends to any saved override. A one-off form
                            // must run exactly the argv and profile being previewed.
                            if value["oneOff"] == true {
                                let name = validate_task_name(name.unwrap_or_default())?;
                                self.open_task_terminal(name, &root, &context, &args, None)
                            } else {
                                self.run_with_args(&root, &context, name, &args)
                            }
                        })();
                        match result {
                            Ok(_) => post_message(
                                json!({
                                    "op":"runStarted",
                                    "task":name.unwrap_or_default()
                                }),
                                session_id,
                                request_id,
                            ),
                            Err(error) => {
                                notify_run_error(name, &error);
                                post_error(&error.to_string(), session_id, request_id)
                            }
                        }
                    }
                    Some("revealEnvironment") => {
                        let Some(name) = value.get("name").and_then(Value::as_str) else {
                            return Ok(());
                        };
                        let (_, root, context) = self.view_context(ctx)?;
                        let snapshot = self.snapshot(&root, &context);
                        let Some(entry) =
                            snapshot.environment.iter().find(|entry| entry.name == name)
                        else {
                            return post_error(
                                "environment value is no longer available",
                                session_id,
                                request_id,
                            );
                        };
                        post_message(
                            json!({"op":"environmentValue","name":entry.name,"value":entry.value}),
                            session_id,
                            request_id,
                        )
                    }
                    _ => Ok(()),
                }
            }
            _ => Ok(()),
        }
    }
}

impl LaunchConfigurations for OpenideaMise {
    fn launch_configurations(&mut self, project_root: &str) -> Vec<PluginLaunchConfiguration> {
        let snapshot = self.snapshot_for_run_configurations(project_root);
        if snapshot.trust_required {
            return Vec::new();
        }
        modules::configurations(project_root, &snapshot.tasks)
    }
}

/// Keep the API 1.4 run-configuration export alongside the richer API 1.9+
/// launch-configuration export. New hosts prefer the latter, while hosts and
/// integrations that still consume the legacy export can run the same Mise
/// tasks without losing them from the Run selector.
impl RunConfigurations for OpenideaMise {
    fn configurations(&mut self, project_root: &str) -> Vec<PluginRunConfiguration> {
        self.launch_configurations(project_root)
            .into_iter()
            .map(|launch| launch.config)
            .collect()
    }
}

fn launch_configuration(project_root: &str, task: &MiseTask) -> PluginLaunchConfiguration {
    PluginLaunchConfiguration {
        config: PluginRunConfiguration {
            id: task_configuration_id(&task.name),
            name: task.name.clone(),
            program: "mise".into(),
            args: vec!["run".into(), task.name.clone()],
            cwd: Some(project_root.into()),
            test: false,
            framework: None,
        },
        env: Vec::new(),
        debugger: task.debug_kind.as_ref().map(|kind| Debugger::AttachChild {
            kind: kind.clone(),
            command_contains: task.debug_command_contains.clone(),
        }),
    }
}

fn load_tasks(project: &openidea_plugin::Project, context: &str) -> Result<Vec<MiseTask>, String> {
    let mut tasks = mise::tasks(project, context)?;
    infer_package_script_debuggers(project, context, &mut tasks);
    apply_debug_task_rules(
        &mut tasks,
        &project.root().map_err(|e| e.to_string())?,
        context,
    );
    Ok(tasks)
}

fn infer_package_script_debuggers(
    project: &openidea_plugin::Project,
    context: &str,
    tasks: &mut [MiseTask],
) {
    let mut manifests: BTreeMap<String, Option<Value>> = BTreeMap::new();
    for task in tasks.iter_mut().filter(|task| task.debug_kind.is_none()) {
        let Some(script_name) = package_script_name(&task.run) else {
            continue;
        };
        let directory = task_working_directory(context, &task.dir);
        let package_json = join_path(&directory, "package.json");
        let manifest = manifests.entry(package_json.clone()).or_insert_with(|| {
            project
                .read_file(&package_json)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        });
        let Some(command) = manifest
            .as_ref()
            .and_then(|value| value.get("scripts"))
            .and_then(Value::as_object)
            .and_then(|scripts| scripts.get(&script_name))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(command_contains) = node_package_script_program(command) else {
            continue;
        };
        task.debug_kind = Some("node".into());
        task.debug_command_contains = Some(command_contains);
    }
}

fn package_script_name(commands: &[String]) -> Option<String> {
    for command in commands {
        for segment in command.split(['\n', ';', '|', '&']) {
            let words: Vec<_> = segment
                .split_ascii_whitespace()
                .map(clean_shell_word)
                .filter(|word| !word.is_empty())
                .collect();
            let mut index = 0;
            while index < words.len()
                && (is_shell_environment_assignment(words[index])
                    || matches!(words[index], "command" | "exec" | "env" | "nohup"))
            {
                index += 1;
            }
            if words.get(index).is_some_and(|word| *word == "corepack") {
                index += 1;
            }
            let Some(manager) = words.get(index).map(|word| command_basename(word)) else {
                continue;
            };
            index += 1;
            while words.get(index).is_some_and(|word| word.starts_with('-')) {
                index += 1;
            }
            let subcommand = words.get(index).copied();
            if matches!(manager.as_str(), "npm" | "pnpm" | "yarn" | "bun")
                && matches!(subcommand, Some("run" | "run-script"))
                && let Some(script) = words.get(index + 1)
                && !script.starts_with('-')
            {
                return Some((*script).to_owned());
            }
        }
    }
    None
}

fn node_package_script_program(command: &str) -> Option<String> {
    const NODE_PROGRAMS: &[&str] = &[
        "astro",
        "ava",
        "eslint",
        "jest",
        "mocha",
        "nest",
        "next",
        "nodemon",
        "node",
        "nodejs",
        "nuxt",
        "nuxi",
        "prettier",
        "react-scripts",
        "remix",
        "rollup",
        "storybook",
        "ts-node",
        "tsc",
        "tsx",
        "vite",
        "vite-node",
        "vitest",
        "vue-cli-service",
        "vue-tsc",
        "webpack",
        "webpack-cli",
        "webpack-dev-server",
    ];
    for segment in command.split(['\n', ';', '|', '&']) {
        let words: Vec<_> = segment
            .split_ascii_whitespace()
            .map(clean_shell_word)
            .filter(|word| !word.is_empty())
            .collect();
        let mut index = 0;
        while index < words.len() {
            let word = words[index];
            if is_shell_environment_assignment(word)
                || matches!(
                    word,
                    "command" | "exec" | "env" | "nohup" | "cross-env" | "cross-env-shell" | "npx"
                )
            {
                index += 1;
                continue;
            }
            let program = command_basename(word);
            if !NODE_PROGRAMS.contains(&program.as_str()) {
                break;
            }
            if matches!(program.as_str(), "node" | "nodejs")
                && let Some(script) = words[index + 1..]
                    .iter()
                    .find(|argument| !argument.starts_with('-'))
            {
                let script = command_basename(script);
                if !script.is_empty() {
                    return Some(script);
                }
            }
            return Some(program);
        }
    }
    None
}

fn task_working_directory(context: &str, directory: &str) -> String {
    let directory = directory.trim();
    if directory.is_empty() {
        return normalize_path(context);
    }
    if is_absolute_path(directory) {
        normalize_path(directory)
    } else {
        join_path(context, directory)
    }
}

fn join_path(parent: &str, child: &str) -> String {
    format!(
        "{}/{}",
        normalize_path(parent).trim_end_matches('/'),
        child.trim_start_matches(['/', '\\'])
    )
}

fn is_absolute_path(path: &str) -> bool {
    path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':') || path.starts_with("//")
}

fn clean_shell_word(word: &str) -> &str {
    word.trim_matches(|character: char| {
        matches!(
            character,
            '\'' | '"' | '`' | '(' | ')' | '{' | '}' | '[' | ']' | ','
        )
    })
}

fn is_shell_environment_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn command_basename(program: &str) -> String {
    program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .trim_end_matches(".exe")
        .to_ascii_lowercase()
}

fn debug_task_rules() -> Vec<DebugTaskRule> {
    host::setting("debugTaskRules")
        .and_then(|value| serde_json::from_str::<Vec<DebugTaskRule>>(&value).ok())
        .unwrap_or_default()
}

fn debug_rule<'a>(
    rules: &'a [DebugTaskRule],
    root: &str,
    dir: &str,
    name: &str,
) -> Option<&'a DebugTaskRule> {
    let find = |key: &str| rules.iter().rev().find(|r| r.task == key);
    if !same_path(root, dir)
        && let Some(rule) = find(&format!("{}:{name}", modules::relative(root, dir)))
    {
        return Some(rule);
    }
    find(name)
}

fn apply_debug_task_rules(tasks: &mut [MiseTask], root: &str, dir: &str) {
    let rules = debug_task_rules();
    for task in tasks {
        let Some(rule) = debug_rule(&rules, root, dir, &task.name) else {
            continue;
        };
        match rule.debugger.as_str() {
            "auto" => {}
            "disabled" => {
                task.debug_kind = None;
                task.debug_command_contains = None;
            }
            "node" | "python" | "go" | "dotnet" | "native" | "java" => {
                task.debug_kind = Some(rule.debugger.clone());
                task.debug_command_contains = (!rule.command_contains.trim().is_empty())
                    .then(|| rule.command_contains.trim().to_owned());
            }
            _ => {}
        }
    }
}

fn snapshot_key(root: &str, context: &str) -> String {
    format!(
        "{}\0{}\0{}",
        comparable_path(root),
        comparable_path(context),
        profile::selected(root)
    )
}

fn context_directory(root: &str, path: &str) -> String {
    let root = normalize_path(root);
    let path = normalize_path(path);
    let root = root.trim_end_matches('/');
    let comparable_root = comparable_path(root);
    let comparable_path = comparable_path(&path);
    if comparable_path != comparable_root
        && !comparable_path.starts_with(&format!("{comparable_root}/"))
    {
        return root.to_owned();
    }
    let Some((directory, _)) = path.rsplit_once('/') else {
        return root.to_owned();
    };
    if directory.len() < root.len() {
        root.to_owned()
    } else {
        directory.to_owned()
    }
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_owned()
}

fn same_path(left: &str, right: &str) -> bool {
    comparable_path(left) == comparable_path(right)
}

fn path_is_within(path: &str, root: &str) -> bool {
    let path = comparable_path(path);
    let root = comparable_path(root);
    path == root || path.starts_with(&format!("{root}/"))
}

fn comparable_path(path: &str) -> String {
    let normalized = normalize_path(path);
    if normalized.as_bytes().get(1) == Some(&b':') || normalized.starts_with("//") {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

const FILE_TASK_DIRECTORIES: [&str; 5] = [
    "mise-tasks",
    ".mise-tasks",
    "mise/tasks",
    ".mise/tasks",
    ".config/mise/tasks",
];

fn configure_file_icons(
    project: &openidea_plugin::Project,
    snapshot: &Snapshot,
    files: &[String],
) -> Result<(), Error> {
    let root = project.root()?;
    let mut configs: BTreeMap<String, String> = BTreeMap::new();
    for config in &snapshot.configs {
        if !config.path.is_empty() && path_is_within(&config.path, &root) {
            configs.insert(config.path.clone(), "mise-config".into());
        }
    }
    let mut tasks: BTreeMap<String, String> = BTreeMap::new();
    for path in files {
        if is_config_path(path) || is_mise_marker_path(path) {
            configs.insert(path.clone(), "mise-config".into());
        }
        if is_file_task_path(path) {
            if let Some(directory_path) = file_task_directory(path) {
                tasks.insert(directory_path, "mise-task".into());
            }
            tasks.insert(path.clone(), "mise-task".into());
        }
    }
    for directory in FILE_TASK_DIRECTORIES {
        let path = format!("{}/{}", root.trim_end_matches(['/', '\\']), directory);
        if project.exists(&path).unwrap_or(false) {
            tasks.insert(path.clone(), "mise-task".into());
        }
    }
    for task in &snapshot.tasks {
        if !task.source.is_empty()
            && path_is_within(&task.source, &root)
            && !is_config_path(&task.source)
            && !is_mise_marker_path(&task.source)
            && project.exists(&task.source).unwrap_or(false)
        {
            tasks.insert(task.source.clone(), "mise-task".into());
            if let Some(directory) = file_task_directory(&task.source) {
                tasks.insert(directory, "mise-task".into());
            }
        }
    }

    host::set_file_icons(
        "mise-config-files",
        &configs.into_iter().take(10_000).collect::<Vec<_>>(),
    )?;
    host::set_file_icons(
        "mise-file-tasks",
        &tasks.into_iter().take(10_000).collect::<Vec<_>>(),
    )
}

fn file_task_directory(path: &str) -> Option<String> {
    let normalized = normalize_path(path);
    let comparable = comparable_path(&normalized);
    let mut best: Option<(usize, usize)> = None;
    for directory in FILE_TASK_DIRECTORIES {
        let marker = format!("/{directory}/");
        if let Some(index) = comparable.rfind(&marker) {
            let end = index + marker.len() - 1;
            if best.is_none_or(|(best_index, _)| index > best_index) {
                best = Some((index, end));
            }
        }
    }
    best.map(|(_, end)| normalized[..end].to_owned())
}

pub(crate) fn is_file_task_path(path: &str) -> bool {
    file_task_directory(path).is_some()
}

pub(crate) fn file_task_name(path: &str) -> Option<String> {
    let normalized = normalize_path(path);
    let directory = file_task_directory(&normalized)?;
    let relative = normalized
        .strip_prefix(&format!("{directory}/"))?
        .trim_matches('/');
    if relative.is_empty() {
        return None;
    }
    let mut parts: Vec<_> = relative.split('/').map(str::to_owned).collect();
    if let Some(file_name) = parts.last_mut()
        && let Some((stem, _)) = file_name.rsplit_once('.')
        && !stem.is_empty()
    {
        *file_name = stem.to_owned();
    }
    Some(parts.join(":"))
}

fn snapshot_message(
    snapshot: &Snapshot,
    session_id: Option<&str>,
    request_id: Option<u64>,
) -> Value {
    let redact = host::setting_bool("redactEnvironment").unwrap_or(true);
    let interval = host::setting_number("autoRefreshSeconds")
        .unwrap_or(30.0)
        .max(0.0) as u64;
    with_routing(snapshot.view_json(redact, interval), session_id, request_id)
}

fn message_session_id(value: &Value) -> Option<&str> {
    value
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= 128)
}

fn message_request_id(value: &Value) -> Option<u64> {
    value.get("requestId").and_then(Value::as_u64)
}

fn with_routing(mut message: Value, session_id: Option<&str>, request_id: Option<u64>) -> Value {
    if let Some(object) = message.as_object_mut() {
        if let Some(session_id) = session_id {
            object.insert("sessionId".into(), Value::String(session_id.into()));
        }
        if let Some(request_id) = request_id {
            object.insert("requestId".into(), Value::Number(request_id.into()));
        }
    }
    message
}

fn post_message(
    message: Value,
    session_id: Option<&str>,
    request_id: Option<u64>,
) -> Result<(), Error> {
    host::post_view_message(
        VIEW,
        &with_routing(message, session_id, request_id).to_string(),
    )
}

fn post_error(
    message: &str,
    session_id: Option<&str>,
    request_id: Option<u64>,
) -> Result<(), Error> {
    post_message(
        json!({"op":"error","message":message}),
        session_id,
        request_id,
    )
}

fn notify_run_error(task: Option<&str>, error: &Error) {
    let subject = task
        .filter(|name| !name.is_empty())
        .map(|name| format!("task `{name}`"))
        .unwrap_or_else(|| "task".into());
    host::notify(
        NotificationLevel::Error,
        "Could not run Mise task",
        &format!("Failed to start {subject}: {error}"),
    );
}

fn validate_task_name(name: &str) -> Result<&str, Error> {
    if name.is_empty()
        || name.starts_with('-')
        || name == ":::"
        || name.len() > 256
        || name
            .chars()
            .any(|character| character == '\0' || character == '\r' || character == '\n')
    {
        return Err(Error::Invalid("invalid mise task name".into()));
    }
    Ok(name)
}

fn is_config_path(path: &str) -> bool {
    let path = normalize_path(path).to_ascii_lowercase();
    let file_name = path.rsplit('/').next().unwrap_or_default();
    let parent = path
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("");
    if file_name.ends_with(".toml")
        && (parent.contains("/mise/conf.d")
            || parent.contains("/.mise/conf.d")
            || parent.contains("/.config/mise/conf.d"))
    {
        return true;
    }
    let unhidden = file_name.strip_prefix('.').unwrap_or(file_name);
    if unhidden == "mise.toml"
        || unhidden == "mise.local.toml"
        || (unhidden.starts_with("mise.") && unhidden.ends_with(".toml"))
    {
        return true;
    }
    if !(file_name == "config.toml"
        || file_name == "config.local.toml"
        || (file_name.starts_with("config.") && file_name.ends_with(".toml")))
    {
        return false;
    }
    parent.ends_with("/mise") || parent.ends_with("/.mise") || parent.ends_with("/.config/mise")
}

fn is_hierarchy_path(path: &str) -> bool {
    is_config_path(path) || is_file_task_path(path) || is_mise_marker_path(path)
}

fn is_mise_marker_path(path: &str) -> bool {
    matches!(
        normalize_path(path)
            .to_ascii_lowercase()
            .rsplit('/')
            .next()
            .unwrap_or_default(),
        ".miserc.toml"
            | ".miserc.local.toml"
            | "miserc.toml"
            | "miserc.local.toml"
            | ".tool-versions"
    )
}

register_plugin!(
    OpenideaMise,
    views,
    run_configurations,
    launch_configurations,
    providers,
    hover,
    language_features,
    injections,
    indexing,
    diagnostics,
    semantic_tokens,
);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{ProcessOutput, mock::MockHost};
    use std::{cell::Cell, rc::Rc};

    fn host_with_mise() -> MockHost {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "storage",
            "events",
            "process:mise",
        ]);
        host.set_project_root(Some("/project"));
        host.on_process("mise", |args, _| {
            let stdout = match args {
                [a, b, c] if a == "tasks" && b == "ls" && c == "--json" => {
                    r#"[{"name":"build","aliases":[],"description":"Build","source":"/project/mise.toml","depends":["lint"],"depends_post":[],"wait_for":[],"dir":"/project","hide":false,"run":["node scripts/build.mjs"],"file":null}]"#
                }
                [a, b] if a == "ls" && b == "--json" => {
                    r#"{"node":[{"version":"22.0.0","requested_version":"22","source":{"path":"/project/mise.toml"},"installed":true,"active":true}]}"#
                }
                [a, b] if a == "env" && b == "--json" => {
                    r#"{"API_TOKEN":"secret","PUBLIC_VALUE":"visible"}"#
                }
                [a, b, c] if a == "config" && b == "ls" && c == "--json" => {
                    r#"[{"path":"/project/mise.toml","tools":["node"]}]"#
                }
                _ => return Err(Error::Invalid(format!("unexpected mise args: {args:?}"))),
            };
            Ok(ProcessOutput { status: Some(0), stdout: stdout.into(), stderr: String::new() })
        });
        host
    }

    #[test]
    fn refresh_builds_snapshot_cache_and_dynamic_run_configuration() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        let snapshot = plugin.refresh(&host.invocation()).unwrap();
        assert_eq!(snapshot.tasks[0].name, "build");
        assert_eq!(snapshot.tools[0].name, "node");
        assert!(snapshot.environment[0].sensitive);

        let configs = plugin.launch_configurations("/project");
        assert_eq!(configs[0].config.name, "build");
        assert_eq!(configs[0].config.program, "mise");
        assert_eq!(configs[0].config.args, ["run", "build"]);
        assert!(matches!(
            configs[0].debugger,
            Some(Debugger::AttachChild { ref kind, command_contains: None }) if kind == "node"
        ));

        let mut reloaded = OpenideaMise::default();
        assert_eq!(
            reloaded.launch_configurations("/project")[0].config.name,
            "build"
        );
        assert!(
            reloaded
                .snapshot("/project", "/project")
                .environment
                .is_empty()
        );
    }

    #[test]
    fn run_configurations_load_tasks_before_the_tool_window_opens() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        host.set_setting("registerRunTarget", "true");

        let configs = plugin.launch_configurations("/project");

        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].config.name, "build");
        assert_eq!(configs[0].config.args, ["run", "build"]);
        assert_eq!(host.process_runs().len(), 1);
        assert_eq!(host.process_runs()[0].args, ["tasks", "ls", "--json"]);
        assert!(
            host.run_targets().is_empty(),
            "enumerating launch configurations must not mutate Run Targets"
        );
    }

    #[test]
    fn refresh_reports_legacy_target_without_writing_or_registering_it() {
        let host = host_with_mise();
        let text = r#"run.defaultTarget = "plugin-target:12:winlans.misemise.exec""#;
        host.add_file(".openidea/settings.toml", text);
        let snapshot = OpenideaMise::default().refresh(&host.invocation()).unwrap();
        assert!(
            snapshot
                .errors
                .iter()
                .any(|e| e.contains("Migrate Legacy Targets"))
        );
        assert_eq!(snapshot.tasks[0].name, "build");
        let project = host.invocation().project().unwrap();
        assert_eq!(project.read_file(".openidea/settings.toml").unwrap(), text);
        assert!(host.run_targets().is_empty());
    }

    #[test]
    fn legacy_run_configurations_keep_mise_tasks_available() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();

        let configs = plugin.configurations("/project");

        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].id, task_configuration_id("build"));
        assert_eq!(configs[0].name, "build");
        assert_eq!(configs[0].program, "mise");
        assert_eq!(configs[0].args, ["run", "build"]);
        assert_eq!(configs[0].cwd.as_deref(), Some("/project"));
        assert_eq!(host.process_runs()[0].args, ["tasks", "ls", "--json"]);
    }

    #[test]
    fn old_opt_in_does_not_restore_the_retired_target() {
        let host = host_with_mise().with_capabilities(&[
            "project.read",
            "events",
            "editor.read",
            "storage",
        ]);
        host.set_setting("registerRunTarget", "true");
        OpenideaMise::default()
            .activate(&openidea_plugin::Context::default())
            .unwrap();
        assert!(host.run_targets().is_empty());
        assert!(host.process_runs().is_empty());
    }

    #[test]
    fn package_manager_tasks_inherit_node_debugger_metadata_from_package_json() {
        let host =
            MockHost::install().with_capabilities(&["project.read", "storage", "process:mise"]);
        host.set_project_root(Some("/project"));
        host.add_file(
            "package.json",
            r#"{"scripts":{"dev":"vite serve --mode development","server":"node src/server.mjs"}}"#,
        );
        host.on_process("mise", |args, _| match args {
            [a, b, c] if a == "tasks" && b == "ls" && c == "--json" => Ok(ProcessOutput {
                status: Some(0),
                stdout: r#"[
                  {"name":"dev","dir":"/project","run":["npm run dev"]},
                  {"name":"server","dir":"/project","run":["pnpm run server"]},
                  {"name":"install","dir":"/project","run":["npm install"]}
                ]"#
                .into(),
                stderr: String::new(),
            }),
            _ => Err(Error::Invalid(format!("unexpected mise args: {args:?}"))),
        });
        let mut plugin = OpenideaMise::default();

        let configs = plugin.launch_configurations("/project");
        let debugger = |name: &str| {
            configs
                .iter()
                .find(|configuration| configuration.config.name == name)
                .and_then(|configuration| configuration.debugger.as_ref())
        };

        assert!(matches!(
            debugger("dev"),
            Some(Debugger::AttachChild {
                kind,
                command_contains: Some(command)
            }) if kind == "node" && command == "vite"
        ));
        assert!(matches!(
            debugger("server"),
            Some(Debugger::AttachChild {
                kind,
                command_contains: Some(command)
            }) if kind == "node" && command == "server.mjs"
        ));
        assert_eq!(debugger("install"), None);
    }

    #[test]
    fn dynamic_icons_cover_configs_task_directories_and_file_tasks() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/project"));
        host.add_file("mise.toml", "[tools]\nnode = \"22\"\n");
        host.add_file(".mise/tasks/build", "#!/bin/sh\n");
        let project = host.invocation().project().unwrap();
        let snapshot = Snapshot {
            project: "/project".into(),
            context: "/project".into(),
            configs: vec![crate::model::MiseConfigFile {
                path: "/home/user/.config/mise/config.toml".into(),
                ..Default::default()
            }],
            tasks: vec![
                MiseTask {
                    name: "build".into(),
                    source: "/project/.mise/tasks/build".into(),
                    ..Default::default()
                },
                MiseTask {
                    name: "configured".into(),
                    source: "/project/mise.toml".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        configure_file_icons(&project, &snapshot, &modules::files(&project)).unwrap();

        let icons = host.file_icons();
        assert_eq!(
            icons
                .get(&("mise-config-files".into(), "/project/mise.toml".into()))
                .map(|value| value.0.as_str()),
            Some("mise-config")
        );
        assert_eq!(
            icons
                .get(&(
                    "mise-file-tasks".into(),
                    "/project/.mise/tasks/build".into()
                ))
                .map(|value| value.0.as_str()),
            Some("mise-task")
        );
        assert!(
            !icons
                .keys()
                .any(|(_, path)| path == "/home/user/.config/mise/config.toml")
        );
        assert!(!icons.contains_key(&("mise-file-tasks".into(), "/project/mise.toml".into())));
        assert_eq!(
            file_task_name("/project/.mise/tasks/group/build.sh").as_deref(),
            Some("group:build")
        );
    }

    #[test]
    fn activation_subscribes_to_unsaved_mise_configuration_and_file_tasks() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "storage",
            "events",
        ]);
        let mut plugin = OpenideaMise::default();

        plugin
            .activate(&openidea_plugin::Context::default())
            .unwrap();

        let subscriptions = host.path_subscriptions();
        assert!(
            subscriptions["document-changed"]
                .iter()
                .any(|glob| glob == "**/.mise/tasks/**")
        );
        assert!(
            subscriptions["document-changed"]
                .iter()
                .any(|glob| glob == "**/mise*.toml")
        );
    }

    #[test]
    fn unsaved_document_changes_invalidate_without_running_mise() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "storage",
            "events",
            "process:mise",
        ]);
        host.set_project_root(Some("/project"));
        state::save(&Snapshot {
            project: "/project".into(),
            context: "/project".into(),
            tasks: vec![MiseTask {
                name: "build".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
        let mut plugin = OpenideaMise::default();
        assert_eq!(
            plugin.snapshot("/project", "/project").tasks[0].name,
            "build"
        );

        plugin.handle_events(
            &[Event::DocumentChanged(openidea_plugin::DocumentChanged {
                project: Some("/project".into()),
                path: "/project/mise.toml".into(),
                base_version: 1,
                version: 2,
                changes: Vec::new(),
            })],
            &host.invocation(),
        );

        assert!(host.process_runs().is_empty());
        let message: Value = serde_json::from_str(&host.view_messages().last().unwrap().1).unwrap();
        assert_eq!(message["op"], "invalidate");
        assert_eq!(message["project"], "/project");
        assert_eq!(message["refresh"], false);
    }

    #[test]
    fn snapshot_messages_never_expose_a_redacted_secret() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        let snapshot = plugin.refresh(&host.invocation()).unwrap();
        let message = snapshot_message(&snapshot, None, None).to_string();
        assert!(!message.contains("\"secret\""));
        assert!(message.contains("••••••••"));
    }

    #[test]
    fn run_task_starts_its_owned_configuration() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        let snapshot = plugin.refresh(&host.invocation()).unwrap();
        host.set_run_configurations(
            snapshot
                .tasks
                .iter()
                .map(|task| launch_configuration("/project", task).config)
                .collect(),
        );
        plugin.run_task(&host.invocation(), Some("build")).unwrap();
        assert_eq!(
            host.configuration_runs()[0].1,
            task_configuration_id("build")
        );
    }

    #[test]
    fn java_debug_keeps_mise_run_and_targets_only_the_application() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        host.set_setting(
            "debugTaskRules",
            r#"[{"task":"boot","debugger":"java","commandContains":"demo.Application"}]"#,
        );
        plugin.handle_events(
            &[Event::Other {
                kind: "settings-changed".into(),
                data: r#"["debugTaskRules"]"#.into(),
            }],
            &host.invocation(),
        );
        assert_eq!(
            host.refreshed_run_configurations(),
            vec![Some("/project".into())]
        );
        let mut tasks = model::parse_tasks(r#"[
            {"name":"boot","run":["mvn spring-boot:run"]},
            {"name":"demo","run":["java -agentlib:jdwp=transport=dt_socket,server=y,suspend=y,address=127.0.0.1:5005 Demo"]},
            {"name":"plain","run":["java Demo"]},
            {"name":"client","run":["java -agentlib:jdwp=transport=dt_socket,server=n,address=127.0.0.1:5005 Demo"]}
        ]"#).unwrap();
        assert!(tasks[0].debug_kind.is_none());
        apply_debug_task_rules(&mut tasks, "/project", "/project");
        let launch = launch_configuration("/project", &tasks[0]);
        assert_eq!(launch.config.program, "mise");
        assert_eq!(launch.config.args, ["run", "boot"]);
        assert!(
            matches!(launch.debugger,Some(Debugger::AttachChild{kind,command_contains:Some(filter)}) if kind=="java" && filter=="demo.Application")
        );
        assert_eq!(
            tasks
                .iter()
                .find(|t| t.name == "demo")
                .unwrap()
                .debug_kind
                .as_deref(),
            Some("java")
        );
        assert!(
            tasks
                .iter()
                .filter(|t| matches!(t.name.as_str(), "plain" | "client"))
                .all(|task| task.debug_kind.is_none())
        );
    }

    #[test]
    fn task_debugger_rules_override_or_disable_automatic_detection() {
        let host = MockHost::install();
        host.set_setting(
            "debugTaskRules",
            r#"[
              {"task":"dev","debugger":"node","commandContains":"vite"},
              {"task":"test","debugger":"disabled","commandContains":""}
            ]"#,
        );
        let mut tasks = vec![
            MiseTask {
                name: "dev".into(),
                ..Default::default()
            },
            MiseTask {
                name: "test".into(),
                debug_kind: Some("python".into()),
                ..Default::default()
            },
        ];

        apply_debug_task_rules(&mut tasks, "/project", "/project");

        assert_eq!(tasks[0].debug_kind.as_deref(), Some("node"));
        assert_eq!(tasks[0].debug_command_contains.as_deref(), Some("vite"));
        assert_eq!(tasks[1].debug_kind, None);
        assert_eq!(tasks[1].debug_command_contains, None);
    }

    #[test]
    fn run_task_falls_back_to_a_terminal_when_configuration_is_unavailable() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        plugin.refresh(&host.invocation()).unwrap();

        let operation = plugin
            .run_task(&host.invocation(), Some("build"))
            .unwrap()
            .unwrap();

        assert!(operation.starts_with("terminal:"));
        assert_eq!(host.terminals().len(), 1);
        assert_eq!(host.terminals()[0].program, "mise");
        assert_eq!(host.terminals()[0].args, ["run", "build"]);
        assert_eq!(
            host.notifications()[0].title,
            "Mise task opened in terminal"
        );
    }

    #[test]
    fn run_command_notifies_when_both_run_paths_fail() {
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/project"));
        let mut plugin = OpenideaMise::default();

        let error = plugin
            .run_command("run-task", &host.invocation(), Some("build"))
            .unwrap_err();

        assert!(error.to_string().contains("could not run mise task build"));
        assert_eq!(host.notifications()[0].title, "Could not run Mise task");
    }

    #[test]
    fn switching_profile_refreshes_every_section_and_guards_one_off_runs() {
        let host = host_with_mise();
        host.on_process("mise", |args, _| {
            assert_eq!(&args[..2], ["-E", "test"]);
            let stdout = match args[2].as_str() {
                "tasks" => r#"[{"name":"deploy"}]"#,
                "env" => r#"{"DEMO":"test"}"#,
                "ls" => "{}",
                "config" => "[]",
                _ => panic!("unexpected query"),
            };
            Ok(ProcessOutput {
                status: Some(0),
                stdout: stdout.into(),
                stderr: String::new(),
            })
        });
        let mut plugin = OpenideaMise::default();
        let mut send = |v: Value| {
            plugin
                .handle(VIEW, ViewEvent::Message(v.to_string()), &host.invocation())
                .unwrap()
        };
        send(json!({"op":"setProfile","profile":"test","sessionId":"window","requestId":4}));
        let snapshot: Value = serde_json::from_str(&host.view_messages()[0].1).unwrap();
        assert_eq!(snapshot["profile"], "test");
        assert_eq!(snapshot["environment"][0]["value"], "test");
        assert_eq!(snapshot["tasks"][0]["name"], "deploy");
        let mut message = json!({"op":"runTask","task":"deploy","context":"/project","profile":"dev","oneOff":true,"args":["a b","--dry-run"]});
        send(message.clone());
        assert!(host.terminals().is_empty());
        message["profile"] = json!("test");
        send(message);
        assert_eq!(
            host.terminals()[0].args,
            ["-E", "test", "run", "deploy", "a b", "--dry-run"]
        );
        assert!(host.configuration_runs().is_empty());
    }

    #[test]
    fn web_view_ready_refreshes_and_posts_a_snapshot() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(r#"{"op":"ready"}"#.into()),
                &host.invocation(),
            )
            .unwrap();

        let messages = host.view_messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].0, VIEW);
        let snapshot: Value = serde_json::from_str(&messages[0].1).unwrap();
        assert_eq!(snapshot["tasks"][0]["name"], "build");
        assert_eq!(snapshot["tools"][0]["name"], "node");
    }

    #[test]
    fn web_view_messages_are_scoped_to_the_requesting_frame() {
        let host = host_with_mise();
        let mut plugin = OpenideaMise::default();
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(
                    r#"{"op":"ready","sessionId":"window-project-session","requestId":7}"#.into(),
                ),
                &host.invocation(),
            )
            .unwrap();

        let messages = host.view_messages();
        let snapshot: Value = serde_json::from_str(&messages[0].1).unwrap();
        assert_eq!(snapshot["sessionId"], "window-project-session");
        assert_eq!(snapshot["requestId"], 7);
        assert_eq!(snapshot["project"], "/project");
    }

    #[test]
    fn web_view_snapshot_failures_are_returned_to_the_requesting_frame() {
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(None);
        let mut plugin = OpenideaMise::default();

        plugin
            .handle(
                VIEW,
                ViewEvent::Message(
                    r#"{"op":"ready","sessionId":"empty-window","requestId":11}"#.into(),
                ),
                &host.invocation(),
            )
            .unwrap();

        let message: Value = serde_json::from_str(&host.view_messages().last().unwrap().1).unwrap();
        assert_eq!(message["op"], "error");
        assert_eq!(message["sessionId"], "empty-window");
        assert_eq!(message["requestId"], 11);
        assert!(
            message["message"]
                .as_str()
                .unwrap()
                .contains("open a project")
        );
    }

    #[test]
    fn untrusted_project_offers_an_explicit_trust_flow() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "storage",
            "events",
            "process:mise",
        ]);
        host.set_project_root(Some("/project"));
        let trusted = Rc::new(Cell::new(false));
        let process_trusted = trusted.clone();
        host.on_process("mise", move |args, _| {
            if args == ["--yes", "trust"] {
                process_trusted.set(true);
                return Ok(ProcessOutput {
                    status: Some(0),
                    stdout: "trusted".into(),
                    stderr: String::new(),
                });
            }
            if !process_trusted.get() {
                return Ok(ProcessOutput {
                    status: Some(1),
                    stdout: String::new(),
                    stderr: "Config files in /project/mise.toml are not trusted.".into(),
                });
            }
            let stdout = match args {
                [a, b, c] if a == "tasks" && b == "ls" && c == "--json" => "[]",
                [a, b] if a == "ls" && b == "--json" => "{}",
                [a, b] if a == "env" && b == "--json" => "{}",
                [a, b, c] if a == "config" && b == "ls" && c == "--json" => "[]",
                _ => return Err(Error::Invalid(format!("unexpected mise args: {args:?}"))),
            };
            Ok(ProcessOutput {
                status: Some(0),
                stdout: stdout.into(),
                stderr: String::new(),
            })
        });

        let mut plugin = OpenideaMise::default();
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(r#"{"op":"ready","sessionId":"trust-session"}"#.into()),
                &host.invocation(),
            )
            .unwrap();
        let first: Value = serde_json::from_str(&host.view_messages().last().unwrap().1).unwrap();
        assert_eq!(first["trustRequired"], true);
        assert_eq!(host.process_runs().len(), 1);

        plugin
            .handle(
                VIEW,
                ViewEvent::Message(r#"{"op":"trust","sessionId":"trust-session"}"#.into()),
                &host.invocation(),
            )
            .unwrap();
        let second: Value = serde_json::from_str(&host.view_messages().last().unwrap().1).unwrap();
        assert_eq!(second["trustRequired"], false);
        assert_eq!(second["sessionId"], "trust-session");
        assert_eq!(host.process_runs()[1].args, ["--yes", "trust"]);
    }

    #[test]
    fn packaged_web_view_has_no_duplicate_mise_heading() {
        const PAGE: &str = include_str!("../web/index.html");
        const MANIFEST: &str = include_str!("../plugin.toml");
        const ICON: &str = include_str!("../icons/mise-view.svg");
        const SETTINGS: &str = include_str!("../settings.schema.json");

        assert!(PAGE.contains("<!doctype html>"));
        assert!(PAGE.contains("globalThis.openidea"));
        assert!(PAGE.contains("sessionId"));
        assert!(PAGE.contains("latestRequestId"));
        assert!(PAGE.contains("responseRequestId < latestRequestId"));
        assert!(PAGE.contains("if (state.loading) return"));
        assert!(PAGE.contains("::-webkit-scrollbar-track"));
        assert!(PAGE.contains("scrollbar-color: var(--openidea-border) transparent"));
        assert!(PAGE.contains(r#"requestSnapshot("trust", true)"#));
        assert!(PAGE.contains("Mise configuration has unsaved changes"));
        assert!(!PAGE.contains("debugTask"));
        assert!(MANIFEST.contains(r#"iconDark = "icons/mise.svg""#));
        assert!(PAGE.contains("Cancel"));
        assert!(PAGE.contains(r#"id="refresh""#));
        assert!(PAGE.contains("toolSourceInfo"));
        assert!(PAGE.contains(r#"make("div", "tool-groups")"#));
        assert!(PAGE.contains("Nested project"));
        assert!(PAGE.contains("Installed only"));
        assert!(PAGE.contains("Installed by Mise but not selected by the current configuration"));
        assert!(!PAGE.contains("<strong>Mise</strong>"));
        assert!(MANIFEST.contains(r#"web = "web/index.html""#));
        assert!(MANIFEST.contains(r#"header = "none""#));
        assert!(
            MANIFEST.contains(r#"kinds = ["completion", "code-actions", "definition", "hover"]"#)
        );
        assert!(ICON.contains(r##"fill="currentColor""##));
        assert!(ICON.contains(r##"stroke="currentColor""##));
        assert!(MANIFEST.contains(r#"icon = "icons/mise-view.svg""#));
        let settings: Value = serde_json::from_str(SETTINGS).unwrap();
        assert!(settings["properties"].get("registerRunTarget").is_none());
        assert_eq!(
            settings["properties"]["followEditorContext"]["default"],
            true
        );
        assert_eq!(
            settings["properties"]["debugTaskRules"]["default"],
            json!([])
        );
    }

    #[test]
    fn config_names_are_detected_on_unix_and_windows() {
        assert!(is_config_path("/project/.mise.toml"));
        assert!(is_config_path(r"C:\project\mise.local.toml"));
        assert!(is_config_path("/project/mise.dev.toml"));
        assert!(is_config_path("/project/.mise.dev.local.toml"));
        assert!(is_config_path("/project/.config/mise/config.toml"));
        assert!(is_config_path("/project/.mise/conf.d/node.toml"));
        assert!(!is_config_path("/project/Cargo.toml"));
    }

    #[test]
    fn active_editor_directory_drives_queries_and_nested_task_runs() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "storage",
            "events",
            "process:mise",
        ]);
        host.set_project_root(Some("/project"));
        host.open_editor("/project/backend/src/main.rs", "rust", "fn main() {}", &[]);
        host.on_process("mise", |args, _| {
            let stdout = match args {
                [flag, context, a, b, c]
                    if flag == "-C"
                        && context == "/project/backend/src"
                        && a == "tasks"
                        && b == "ls"
                        && c == "--json" =>
                {
                    r#"[{"name":"build","source":"/project/backend/mise.toml"}]"#
                }
                [flag, context, a, b]
                    if flag == "-C"
                        && context == "/project/backend/src"
                        && a == "ls"
                        && b == "--json" =>
                {
                    "{}"
                }
                [flag, context, a, b]
                    if flag == "-C"
                        && context == "/project/backend/src"
                        && a == "env"
                        && b == "--json" =>
                {
                    "{}"
                }
                [flag, context, a, b, c]
                    if flag == "-C"
                        && context == "/project/backend/src"
                        && a == "config"
                        && b == "ls"
                        && c == "--json" =>
                {
                    r#"[{"path":"/project/backend/mise.toml"}]"#
                }
                _ => return Err(Error::Invalid(format!("unexpected mise args: {args:?}"))),
            };
            Ok(ProcessOutput {
                status: Some(0),
                stdout: stdout.into(),
                stderr: String::new(),
            })
        });

        let mut plugin = OpenideaMise::default();
        let snapshot = plugin.refresh(&host.invocation()).unwrap();
        assert_eq!(snapshot.context, "/project/backend/src");
        assert_eq!(snapshot.tasks[0].name, "build");
        assert_eq!(host.process_runs().len(), 4);
        assert!(host.process_runs().iter().all(|run| {
            run.args
                .starts_with(&["-C".into(), "/project/backend/src".into()])
        }));

        plugin.run_task(&host.invocation(), Some("build")).unwrap();
        assert_eq!(
            host.terminals()[0].args,
            ["-C", "/project/backend/src", "run", "build"]
        );
        assert!(host.configuration_runs().is_empty());
    }

    #[test]
    fn editor_context_following_can_be_disabled() {
        let host = host_with_mise();
        host.open_editor("/project/backend/src/main.rs", "rust", "fn main() {}", &[]);
        host.set_setting("followEditorContext", "false");

        let snapshot = OpenideaMise::default().refresh(&host.invocation()).unwrap();

        assert_eq!(snapshot.context, "/project");
        assert_eq!(host.process_runs()[0].args, ["tasks", "ls", "--json"]);
    }

    #[test]
    fn editor_context_is_limited_to_the_project_and_cross_platform_paths() {
        assert_eq!(
            context_directory("/project", "/project/backend/src/main.rs"),
            "/project/backend/src"
        );
        assert_eq!(
            context_directory("/project", "/other/backend/main.rs"),
            "/project"
        );
        assert_eq!(
            context_directory(r"C:\Project", r"c:\project\backend\main.rs"),
            "c:/project/backend"
        );
        assert!(same_path(r"C:\Project", r"c:/project/"));
    }

    #[test]
    fn denied_process_capability_degrades_to_section_errors() {
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/project"));
        let snapshot = OpenideaMise::default().refresh(&host.invocation()).unwrap();
        assert_eq!(snapshot.errors.len(), 4);
        assert!(
            snapshot
                .errors
                .iter()
                .all(|error| error.contains("permission to run mise"))
        );
    }
    #[test]
    fn module_selection_routes_run_and_doctor_and_rejects_stale_actions() {
        let host = host_with_mise();
        host.add_file("api/mise.toml", "");
        host.on_process("mise",|args,_|{
            let dir=if args[0]=="-C" {args[1].as_str()} else {"/project"};
            let stdout=match args[if args[0]=="-C" {2}else{0}].as_str(){
                "tasks"=>json!([{"name":"dev","source":format!("{dir}/mise.toml"),"run":["node dev.js"]}]),
                "ls"=>json!({"node":[{"version":"22","installed":false,"source":{"path":"/project/api/mise.toml"}}]}),
                "env"=>json!({"API_KEY":"secret"}),
                "config"=>json!([]),
                "doctor"=>{assert_eq!(dir,"/project/api");json!({"version":"1.0","env_vars":{"OTHER":"secret"}})},
                _=>panic!("unexpected query")
            };
            Ok(ProcessOutput{status:Some(0),stdout:stdout.to_string(),stderr:String::new()})
        });
        host.set_setting(
            "debugTaskRules",
            r#"[{"task":"api:dev","debugger":"auto"},{"task":"dev","debugger":"disabled"}]"#,
        );
        let mut plugin = OpenideaMise::default();
        let configs = plugin.launch_configurations("/project");
        assert!(configs[0].debugger.is_none());
        assert!(configs[1].debugger.is_some());
        host.set_run_configurations(configs.into_iter().map(|c| c.config).collect());
        let mut send = |msg: Value| -> Value {
            plugin
                .handle(
                    VIEW,
                    ViewEvent::Message(msg.to_string()),
                    &host.invocation(),
                )
                .unwrap();
            serde_json::from_str(&host.view_messages().last().unwrap().1).unwrap()
        };
        assert_eq!(
            send(json!({"op":"setModule","module":"/other"}))["op"],
            "error"
        );
        assert_eq!(
            send(json!({"op":"setModule","module":"/project/api"}))["context"],
            "/project/api"
        );
        let report = send(json!({"op":"doctor"}));
        assert_eq!(report["op"], "snapshot");
        assert_eq!(report["tools"][0]["version"], "22");
        assert!(
            report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["name"] == "Toolchain" && r["status"] == "warn")
        );
        assert!(!report.to_string().contains("secret"));
        let run = json!({"op":"runTask","task":"dev","context":"/project/api","profile":""});
        assert_eq!(send(run.clone())["op"], "runStarted");
        assert_eq!(
            host.configuration_runs()[0].1,
            modules::id("/project", "/project/api", "dev")
        );
        assert_eq!(
            send(json!({"op":"setModule","module":""}))["context"],
            "/project"
        );
        assert_eq!(send(run)["op"], "error");
        assert_eq!(host.configuration_runs().len(), 1);
        assert!(host.terminals().is_empty());
    }
}
