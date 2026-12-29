//! A module is a directory with its own Mise manifest or file tasks.
//! Store neither commands nor environment data while enumerating modules.
use crate::{
    FILE_TASK_DIRECTORIES, file_task_directory, is_config_path, is_mise_marker_path,
    launch_configuration, load_tasks,
    model::{MiseTask, task_configuration_id},
    normalize_path, path_is_within, same_path, validate_task_name,
};
use openidea_plugin::{PluginLaunchConfiguration, Project, host};
use std::collections::BTreeSet;

const MAX_MODULES: usize = 24;
const MAX_CONFIGURATIONS: usize = 1000;

pub fn owner(path: &str) -> Option<String> {
    let path = normalize_path(path);
    if let Some(folder) = file_task_directory(&path) {
        return FILE_TASK_DIRECTORIES
            .iter()
            .filter_map(|marker| folder.strip_suffix(&format!("/{marker}")))
            .min_by_key(|s| s.len())
            .map(str::to_owned);
    }
    if !is_config_path(&path) && !is_mise_marker_path(&path) {
        return None;
    }
    let (dir, base) = path.rsplit_once('/')?;
    if base.starts_with("config.") || dir.ends_with("/conf.d") {
        let parent = dir.strip_suffix("/conf.d").unwrap_or(dir);
        for suffix in ["/.config/mise", "/.mise", "/mise"] {
            if let Some(module) = parent.strip_suffix(suffix) {
                return Some(module.into());
            }
        }
    }
    Some(dir.into())
}

pub fn files(project: &Project) -> Vec<String> {
    project.find_files("**/*", 10_000).unwrap_or_default()
}

pub fn discover(paths: &[String], root: &str) -> BTreeSet<String> {
    if !host::setting_bool("discoverModules").unwrap_or(true) {
        return BTreeSet::new();
    }
    paths
        .iter()
        .filter_map(|p| owner(p))
        .filter(|dir| {
            !same_path(dir, root)
                && path_is_within(dir, root)
                && !relative(root, dir).split('/').any(|s| {
                    matches!(
                        s,
                        ".." | ".git"
                            | "node_modules"
                            | "target"
                            | ".venv"
                            | "vendor"
                            | "build"
                            | "dist"
                    )
                })
        })
        .collect()
}

fn local(task: &MiseTask, dir: &str) -> bool {
    let source = if task.file.is_empty() {
        &task.source
    } else {
        &task.file
    };
    owner(source).map_or_else(|| path_is_within(source, dir), |p| same_path(&p, dir))
}

pub fn id(root: &str, dir: &str, name: &str) -> String {
    if same_path(root, dir) {
        task_configuration_id(name)
    } else {
        task_configuration_id(&format!("{}\0{name}", relative(root, dir)))
    }
}

pub fn relative<'a>(root: &str, dir: &'a str) -> &'a str {
    dir.get(root.trim_end_matches(['/', '\\']).len()..)
        .unwrap_or(dir)
        .trim_start_matches(['/', '\\'])
}

pub fn configurations(root: &str, tasks: &[MiseTask]) -> Vec<PluginLaunchConfiguration> {
    let mut configs = Vec::new();
    let mut ids = BTreeSet::new();
    let mut labels = BTreeSet::new();
    let mut push = |dir: &str, task: &MiseTask| {
        if validate_task_name(&task.name).is_err() {
            return;
        }
        let mut launch = launch_configuration(dir, task);
        if !same_path(dir, root) {
            launch.config.id = id(root, dir, &task.name);
            launch.config.name = format!("{}:{}", relative(root, dir), task.name);
            if labels.contains(&launch.config.name) {
                launch.config.name = format!("{} [{}]", task.name, relative(root, dir));
            }
        }
        let label = &launch.config.name;
        if label.trim().is_empty()
            || label.len() > 128
            || label.chars().any(char::is_control)
            || !ids.insert(launch.config.id.clone())
        {
            return;
        }
        labels.insert(label.clone());
        configs.push(launch);
    };
    for task in tasks.iter().take(MAX_CONFIGURATIONS) {
        push(root, task)
    }
    if host::setting_bool("discoverModules").unwrap_or(true)
        && let Some(project) = host::project_of(root)
    {
        let mut remaining = MAX_CONFIGURATIONS.saturating_sub(tasks.len());
        for dir in discover(&files(&project), root)
            .into_iter()
            .take(MAX_MODULES)
        {
            let budget = host::call_budget();
            if remaining == 0
                || budget
                    .answer_ms
                    .unwrap_or(u32::MAX)
                    .min(budget.interrupt_ms)
                    < 350
            {
                break;
            }
            if let Ok(tasks) = load_tasks(&project, &dir) {
                for task in tasks.iter().filter(|t| local(t, &dir)).take(remaining) {
                    push(&dir, task);
                    remaining -= 1;
                }
            }
        }
    }
    configs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OpenideaMise, profile};
    use openidea_plugin::{Error, LaunchConfigurations, ProcessOutput, mock::MockHost};

    #[test]
    fn ownership_respects_mise_layout_and_ignored_subtrees() {
        let _host = MockHost::install();
        let paths = [
            "api/.config/mise/config.dev.toml",
            "api/.mise/tasks/build",
            "web/.tool-versions",
            "node_modules/a/mise.toml",
            "target/mise.toml",
            "mise.toml",
            "lib/mise/conf.d/env.toml",
        ]
        .map(|p| format!("/build/p/{p}"));
        assert_eq!(
            discover(&paths, "/build/p"),
            ["/build/p/api", "/build/p/lib", "/build/p/web"]
                .map(String::from)
                .into()
        );
    }

    #[test]
    fn local_tasks_have_distinct_ids_and_skip_inherited_and_untrusted_tasks() {
        let h = MockHost::install().with_capabilities(&["project.read", "process:mise", "storage"]);
        h.set_project_root(Some("/p"));
        for dir in ["api", "bad", "web"] {
            h.add_file(&format!("{dir}/mise.toml"), "");
        }
        profile::set("/p", "test").unwrap();
        h.on_process("mise",|args,_|{
            assert_eq!(&args[..2],["-E","test"]);
            let dir=if args[2]=="-C" {args[3].as_str()}else{"/p"};
            if dir=="/p/bad" {return Err(Error::Denied("untrusted".into()))}
            let stdout=serde_json::json!([{"name":"dev","source":format!("{dir}/mise.toml"),"run":["node dev.js"]},{"name":"shared","source":"/p/mise.toml"}]).to_string();
            Ok(ProcessOutput{status:Some(0),stdout,stderr:String::new()})
        });
        let mut plugin = OpenideaMise::default();
        let configs = plugin.launch_configurations("/p");
        assert_eq!(
            configs
                .iter()
                .map(|c| c.config.name.as_str())
                .collect::<Vec<_>>(),
            ["dev", "shared", "api:dev", "web:dev"]
        );
        assert_eq!(configs[0].config.id, task_configuration_id("dev"));
        assert_eq!(configs[2].config.id, id("/other", "/other/api", "dev"));
        assert_ne!(configs[2].config.id, configs[3].config.id);
        assert_eq!(configs[2].config.cwd.as_deref(), Some("/p/api"));
        assert_eq!(configs[2].config.args, ["run", "dev"]);
        assert!(configs[2].debugger.is_some());
        h.set_call_budget(Some(100), 1000);
        assert_eq!(plugin.launch_configurations("/p").len(), 2);
        h.set_call_budget(Some(1900), 2000);
        h.set_setting("discoverModules", "false");
        assert_eq!(plugin.launch_configurations("/p").len(), 2);
    }
}
