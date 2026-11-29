// SPDX-License-Identifier: Apache-2.0

//! `/add-dir`: the directory a user asks to add to the running session.
//!
//! The bridge hands the SDK exactly the path it receives, and the SDK judges what lies inside
//! a working directory by that spelling without following links, so the path is made real
//! here, once: `~` expanded, relative paths resolved against the session directory, links
//! followed. Existence and directory-ness are the launch flag's own check
//! ([`existing_directory`]); the bridge only refuses a path that is not absolute.

use super::export::expand_home;
use crate::claude_paths::normalize_resolved_path;
use crate::session_config::existing_directory;
use std::path::Path;

const LABEL: &str = "/add-dir";

/// The absolute, link-free spelling of `requested`, or the reason it cannot be added.
pub(crate) fn resolve_directory(
    requested: &str,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<String, String> {
    let requested = requested.trim();
    let checked = existing_directory(cwd, &expand_home(requested, home), LABEL)?;
    let real = std::fs::canonicalize(&checked)
        .map_err(|error| format!("{LABEL}: cannot resolve {checked}: {error}"))?;
    let real = real.to_string_lossy();
    Ok(normalize_resolved_path(&real))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real(path: &Path) -> String {
        path.canonicalize().expect("canonical").to_str().expect("UTF-8").to_owned()
    }

    #[test]
    fn relative_paths_resolve_against_the_session_directory() {
        let project = tempfile::tempdir().expect("project");
        std::fs::create_dir_all(project.path().join("packages/shared")).expect("directory");
        let resolved =
            resolve_directory("packages/shared", project.path(), None).expect("resolved");
        assert_eq!(resolved, real(&project.path().join("packages/shared")));
    }

    #[test]
    fn a_path_with_spaces_is_one_directory() {
        let project = tempfile::tempdir().expect("project");
        std::fs::create_dir(project.path().join("my docs")).expect("directory");
        let resolved = resolve_directory("  my docs ", project.path(), None).expect("resolved");
        assert_eq!(resolved, real(&project.path().join("my docs")));
    }

    #[test]
    fn home_shorthand_expands_to_the_home_directory() {
        let home = tempfile::tempdir().expect("home");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        std::fs::create_dir(home.path().join("notes")).expect("directory");
        let nested =
            resolve_directory("~/notes", elsewhere.path(), Some(home.path())).expect("nested");
        assert_eq!(nested, real(&home.path().join("notes")));
        let bare = resolve_directory("~", elsewhere.path(), Some(home.path())).expect("bare");
        assert_eq!(bare, real(home.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_replaced_by_the_directory_it_points_to() {
        let project = tempfile::tempdir().expect("project");
        let target = tempfile::tempdir().expect("target");
        std::os::unix::fs::symlink(target.path(), project.path().join("shortcut")).expect("link");
        let resolved = resolve_directory("shortcut", project.path(), None).expect("resolved");
        assert_eq!(resolved, real(target.path()));
        assert_ne!(resolved, project.path().join("shortcut").to_string_lossy());
    }

    #[test]
    fn a_missing_path_and_a_file_are_refused_with_the_path_named() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(project.path().join("notes.txt"), "notes").expect("file");
        for target in ["absent", "notes.txt"] {
            let error = resolve_directory(target, project.path(), None).expect_err(target);
            for detail in ["/add-dir", target, "existing directory"] {
                assert!(error.contains(detail), "{error}");
            }
        }
    }
}
