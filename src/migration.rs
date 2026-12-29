//! OpenIDEA stores selected targets independently of plugin registrations.
//! Edit only the exact legacy selector at known locations, never arbitrary strings.
use openidea_plugin::{Error, Project};
use toml_edit::{Document, Item};

const TARGET: &str = "plugin-target:12:winlans.misemise.exec";
const SETTINGS: &str = ".openidea/settings.toml";
const FILES: [&str; 3] = [SETTINGS, ".openidea/run.toml", ".openidea/run.local.toml"];

fn migrate(path: &str, text: &str) -> Result<Option<String>, Error> {
    if !text.contains("winlans.mise") {
        return Ok(None);
    }
    let doc = Document::parse(text)
        .map_err(|_| Error::Invalid(format!("Fix invalid TOML in {path} before migration.")))?;
    let root = doc.as_item();
    let mut changes = Vec::new();
    let mut replace = |item: Option<&Item>, expected: &str, local: &'static str| {
        if let Some(item) = item
            && item.as_str() == Some(expected)
            && let Some(range) = item.span()
        {
            changes.push((range, local));
        }
    };
    if path == SETTINGS {
        replace(
            root.get("run").and_then(|r| r.get("defaultTarget")),
            TARGET,
            "\"\"",
        );
        if let Some(languages) = root.get("languages") {
            // Empty language targets inherit the project default, which may be remote.
            for language in ["node", "php"] {
                replace(
                    languages.get(language).and_then(|l| l.get("runTarget")),
                    TARGET,
                    "\"local\"",
                );
            }
            replace(
                languages.get("python").and_then(|l| l.get("interpreter")),
                &format!("target:{TARGET}"),
                "\"\"",
            );
        }
    } else {
        for key in ["configurations", "templates"] {
            if let Some(entries) = root.get(key) {
                for entry in (0..).map_while(|index| entries.get(index)) {
                    replace(entry.get("target"), TARGET, "\"\"");
                }
            }
        }
    }
    if changes.is_empty() {
        return Ok(None);
    }
    // Replace value spans from the end so comments, CRLF, inline tables,
    // environment values and before-launch configuration IDs stay byte-identical.
    changes.sort_unstable_by_key(|(range, _)| range.start);
    let mut result = text.to_owned();
    for (range, local) in changes.into_iter().rev() {
        result.replace_range(range, local);
    }
    Ok(Some(result))
}

pub fn needed(project: &Project) -> bool {
    FILES.iter().any(|path| {
        project
            .read_file(path)
            .is_ok_and(|text| matches!(migrate(path, &text), Ok(Some(_))))
    })
}

pub fn apply(project: &Project) -> Result<usize, Error> {
    // Parse all files before writing any. A second invocation is safe after
    // a failed write or an interrupted upgrade.
    let mut pending = Vec::new();
    for path in FILES {
        let text = match project.read_file(path) {
            Ok(text) => text,
            Err(Error::NotFound(_)) => continue,
            Err(error) => return Err(error),
        };
        if let Some(updated) = migrate(path, &text)? {
            pending.push((path, text, updated));
        }
    }
    for (path, original, updated) in &pending {
        if project.read_file(path)? != *original {
            return Err(Error::Invalid(format!(
                "{path} changed. Save your edits and retry migration."
            )));
        }
        project
            .write_file(path, updated)
            .map_err(|error| match error {
                Error::Denied(_) => Error::Denied(
                    "Grant project.write for migration, or choose Local machine manually.".into(),
                ),
                _ => Error::Failed(format!(
                    "Could not update {path}. Save open edits and retry."
                )),
            })?;
    }
    Ok(pending.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OpenideaMise;
    use openidea_plugin::{Plugin, mock::MockHost};

    #[test]
    fn upgrade_migrates_all_project_files_once_without_touching_other_targets() {
        let host = MockHost::install().with_capabilities(&["project.read", "project.write"]);
        host.set_project_root(Some("/project"));
        let project = host.invocation().project().unwrap();
        host.add_file(
            SETTINGS,
            &format!(
                "run.defaultTarget = '{TARGET}' # old\r\n\
             languages.node.runTarget = '{TARGET}'\r\n\
             languages.php.runTarget = 'ssh'\r\n\
             languages.python.interpreter = 'target:{TARGET}'\r\n"
            ),
        );
        host.add_file(
            FILES[1],
            &format!(
                "[[configurations]]\ntarget = '{TARGET}'\n\
             before-launch = [{{target = '{TARGET}'}}]\n\
             [[templates]]\ntarget = '{TARGET}'\n"
            ),
        );
        host.add_file(
            FILES[2],
            &format!("configurations = [{{target='{TARGET}'}}, {{target='docker'}}]\n"),
        );
        assert!(needed(&project));
        OpenideaMise::default()
            .run_command("migrate-targets", &host.invocation(), None)
            .unwrap();
        assert_eq!(
            project.read_file(SETTINGS).unwrap(),
            "run.defaultTarget = \"\" # old\r\nlanguages.node.runTarget = \"local\"\r\nlanguages.php.runTarget = 'ssh'\r\nlanguages.python.interpreter = \"\"\r\n"
        );
        assert_eq!(
            project.read_file(FILES[1]).unwrap(),
            format!(
                "[[configurations]]\ntarget = \"\"\nbefore-launch = [{{target = '{TARGET}'}}]\n[[templates]]\ntarget = \"\"\n"
            )
        );
        assert_eq!(
            project.read_file(FILES[2]).unwrap(),
            "configurations = [{target=\"\"}, {target='docker'}]\n"
        );
        assert!(!needed(&project));
        assert_eq!(apply(&project).unwrap(), 0);
        assert!(host.process_runs().is_empty());
    }

    #[test]
    fn denied_or_malformed_migration_keeps_original_files() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/project"));
        let project = host.invocation().project().unwrap();
        let text = format!("[languages.php]\nrunTarget='{TARGET}'");
        host.add_file(SETTINGS, &text);
        assert!(needed(&project));
        assert!(matches!(apply(&project), Err(Error::Denied(_))));
        let host = host.with_capabilities(&["project.read", "project.write"]);
        host.add_file(FILES[2], &format!("[bad\n# {TARGET}"));
        assert!(matches!(apply(&project), Err(Error::Invalid(_))));
        assert_eq!(project.read_file(SETTINGS).unwrap(), text);
        assert_eq!(
            migrate(SETTINGS, &text).unwrap().unwrap(),
            "[languages.php]\nrunTarget=\"local\""
        );
    }
}
