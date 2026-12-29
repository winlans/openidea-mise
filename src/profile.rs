//! Project default and per-launch Mise environments. Only names are stored.
use crate::{model::stable_hash, normalize_path, path_is_within, task_working_directory};
use openidea_plugin::{Error, Project, host};
use std::collections::BTreeSet;

fn key(root: &str) -> String {
    format!("project-profile.{:016x}", stable_hash(root))
}

pub fn validate(name: &str) -> Result<(), Error> {
    if name.is_empty()
        || (name.len() <= 128
            && name.split(',').all(|part| {
                part.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    && !part.contains("..")
            }))
    {
        Ok(())
    } else {
        Err(Error::Invalid(
            "Use environment names such as dev or test,local without spaces or paths".into(),
        ))
    }
}

pub fn selected(root: &str) -> String {
    host::storage::get(&key(root))
        .ok()
        .flatten()
        .filter(|s| validate(s).is_ok())
        .unwrap_or_default()
}

pub fn set(root: &str, name: &str) -> Result<(), Error> {
    validate(name)?;
    host::storage::set(&key(root), name)
}

pub fn prefix(name: &str) -> Vec<String> {
    if name.is_empty() {
        Vec::new()
    } else {
        vec!["-E".into(), name.into()]
    }
}

pub fn directory(root: &str, cwd: &str) -> Result<String, Error> {
    let path = normalize_path(cwd.trim());
    let relative = path.strip_prefix("$PROJECT_DIR$/").unwrap_or(&path);
    let dir = match relative {
        "." | "$PROJECT_DIR$" | "" => root.to_owned(),
        _ => task_working_directory(root, relative),
    };
    if !path_is_within(&dir, root)
        || dir.split('/').any(|p| p == "..")
        || dir.contains(['\0', '\n', '\r'])
    {
        return Err(Error::Invalid(
            "Select a working directory inside this project".into(),
        ));
    }
    Ok(dir)
}

pub fn choices(project: &Project, context: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for file in project.find_files("**/*.toml", 2048).unwrap_or_default() {
        let path = normalize_path(&file);
        let Some((parent, base)) = path.rsplit_once('/') else {
            continue;
        };
        if !crate::is_config_path(&path) {
            continue;
        }
        let dir = ["/.config/mise", "/.mise", "/mise"]
            .iter()
            .find_map(|suffix| parent.strip_suffix(suffix))
            .unwrap_or(parent);
        if !path_is_within(context, dir) {
            continue;
        }
        let base = base.trim_start_matches('.');
        let Some(profile) = base
            .strip_prefix("mise.")
            .or_else(|| base.strip_prefix("config."))
            .and_then(|s| s.strip_suffix(".toml"))
        else {
            continue;
        };
        let name = profile.strip_suffix(".local").unwrap_or(profile);
        if name != "local" && !name.is_empty() && validate(name).is_ok() {
            names.insert(name.to_owned());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Snapshot, state};
    use openidea_plugin::mock::MockHost;

    #[test]
    fn environments_are_project_scoped_and_cache_is_not_shared() {
        let _host = MockHost::install().with_capabilities(&["storage"]);
        set("/p", "test,eu").unwrap();
        assert_eq!(selected("/p"), "test,eu");
        assert_eq!(selected("/other"), "");
        state::save(&Snapshot {
            project: "/p".into(),
            context: "/p".into(),
            ..Default::default()
        })
        .unwrap();
        set("/p", "dev").unwrap();
        assert!(state::load("/p", "/p").unwrap().is_none());
        for name in ["--yes", "../dev", "test,,prod", "test/run", "dev\n"] {
            assert!(set("/p", name).is_err());
        }
        assert_eq!(selected("/p"), "dev");
    }

    #[test]
    fn directory_resolution_uses_project_paths() {
        assert_eq!(directory("/p", "$PROJECT_DIR$/app").unwrap(), "/p/app");
        assert_eq!(directory("/p", "").unwrap(), "/p");
        assert_eq!(directory("C:/p", r"app\api").unwrap(), "C:/p/app/api");
        assert!(directory("/p", "../app").is_err());
        assert!(directory("/p", "/p-other").is_err());
    }
}
