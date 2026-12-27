use std::collections::{HashMap, HashSet};
use std::path::Path;

use git2::Repository;

use crate::error::{GitnadoError, Result};

fn commit_oid(repo: &Repository, value: &str) -> Result<String> {
    Ok(repo
        .revparse_single(value)?
        .peel_to_commit()?
        .id()
        .to_string())
}

fn commit_action(action: &str) -> bool {
    matches!(
        action,
        "pick"
            | "p"
            | "reword"
            | "r"
            | "edit"
            | "e"
            | "squash"
            | "s"
            | "fixup"
            | "f"
            | "drop"
            | "d"
    )
}

fn invalid_todo(message: &str) -> GitnadoError {
    GitnadoError::OperationFailed(format!("Cannot preserve rebase references: {message}"))
}

pub(crate) fn todo_comment(repo: &Repository) -> Result<String> {
    match repo.config()?.get_string("core.commentChar") {
        Ok(value) if value.eq_ignore_ascii_case("auto") => Ok("#".into()),
        Ok(value) if value.is_empty() => Err(invalid_todo("empty core.commentChar")),
        Ok(value) => Ok(value),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok("#".into()),
        Err(error) => Err(error.into()),
    }
}

pub fn run_update_refs_editor(repo_path: &Path, plan_path: &Path, todo_path: &Path) -> Result<()> {
    let repo = Repository::open(repo_path)?;
    let generated = std::fs::read_to_string(todo_path)?;
    let requested = std::fs::read_to_string(plan_path)?;
    let merged = preserve_update_refs(&repo, &generated, &requested)?;
    std::fs::write(todo_path, merged)?;
    Ok(())
}

pub(super) fn preserve_update_refs(
    repo: &Repository,
    generated: &str,
    requested: &str,
) -> Result<String> {
    let mut updates: HashMap<String, Vec<String>> = HashMap::new();
    let comment = todo_comment(repo)?;
    let mut previous = None;
    for line in generated.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(&comment) {
            continue;
        }
        let mut words = trimmed.split_whitespace();
        let action = words.next().unwrap_or_default();
        if commit_action(action) {
            let oid = words
                .next()
                .ok_or_else(|| invalid_todo("a generated commit has no object ID"))?;
            previous = Some(commit_oid(repo, oid)?);
        } else if action == "update-ref" || action == "u" {
            let oid = previous
                .as_ref()
                .ok_or_else(|| invalid_todo("an update-ref has no preceding commit"))?;
            let reference = words
                .next()
                .filter(|value| value.starts_with("refs/heads/"))
                .ok_or_else(|| invalid_todo("an update-ref has an invalid branch"))?;
            if words.next().is_some() || !git2::Reference::is_valid_name(reference) {
                return Err(invalid_todo("an update-ref has an invalid branch"));
            }
            updates
                .entry(oid.clone())
                .or_default()
                .push(line.to_owned());
        } else if action != "noop" {
            return Err(invalid_todo(
                "the generated todo contains unsupported directives",
            ));
        }
    }

    let mut output = Vec::new();
    let mut pending = None;
    let mut seen = HashSet::new();
    for line in requested.lines() {
        let mut words = line.split_whitespace();
        let action = words.next().unwrap_or_default();
        if commit_action(action) {
            if let Some(oid) = pending.take() {
                if let Some(refs) = updates.remove(&oid) {
                    output.extend(refs);
                }
            }
            let oid = words
                .next()
                .ok_or_else(|| invalid_todo("a requested commit has no object ID"))?;
            let oid = commit_oid(repo, oid)?;
            if !seen.insert(oid.clone()) {
                return Err(invalid_todo("a requested commit appears more than once"));
            }
            pending = Some(oid);
        } else if action == "update-ref" || action == "u" {
            return Err(invalid_todo("the requested todo contains an update-ref"));
        }
        output.push(line.to_owned());
    }
    if let Some(oid) = pending {
        if let Some(refs) = updates.remove(&oid) {
            output.extend(refs);
        }
    }
    if !updates.is_empty() {
        return Err(invalid_todo(
            "a branch points to a commit missing from the requested todo",
        ));
    }
    Ok(format!("{}\n", output.join("\n")))
}

pub(crate) fn preserve_paused_update_refs(
    repo: &Repository,
    existing: &str,
    requested: &str,
) -> Result<String> {
    #[derive(Default)]
    struct Segment {
        prefix: Vec<String>,
        ordered: Vec<String>,
        barrier: Option<String>,
    }

    let mut segments = vec![Segment::default()];
    let comment = todo_comment(repo)?;
    let mut owners: HashMap<String, (usize, Vec<String>)> = HashMap::new();
    let mut previous: Option<String> = None;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(&comment) {
            continue;
        }
        let mut words = trimmed.split_whitespace();
        let action = words.next().unwrap_or_default();
        if commit_action(action) {
            let oid = words
                .next()
                .ok_or_else(|| invalid_todo("a pending commit has no object ID"))?;
            let oid = commit_oid(repo, oid)?;
            if owners
                .insert(oid.clone(), (segments.len() - 1, Vec::new()))
                .is_some()
            {
                return Err(invalid_todo("a pending commit appears more than once"));
            }
            previous = Some(oid);
        } else if action == "update-ref" || action == "u" || action == "exec" || action == "x" {
            if action == "update-ref" || action == "u" {
                let reference = words
                    .next()
                    .filter(|value| value.starts_with("refs/heads/"))
                    .ok_or_else(|| invalid_todo("an update-ref has an invalid branch"))?;
                if words.next().is_some() || !git2::Reference::is_valid_name(reference) {
                    return Err(invalid_todo("an update-ref has an invalid branch"));
                }
            }
            let segment = segments.last_mut().unwrap();
            if let Some(oid) = &previous {
                owners.get_mut(oid).unwrap().1.push(line.to_owned());
            } else {
                segment.prefix.push(line.to_owned());
            }
        } else if matches!(
            action,
            "break" | "b" | "label" | "l" | "reset" | "t" | "merge" | "m" | "noop"
        ) {
            segments.last_mut().unwrap().barrier = Some(line.to_owned());
            segments.push(Segment::default());
            previous = None;
        } else {
            return Err(invalid_todo(
                "the pending todo contains unsupported directives",
            ));
        }
    }

    let mut seen = HashSet::new();
    let mut current_segment = 0;
    for line in requested.lines() {
        let mut words = line.split_whitespace();
        let action = words.next().unwrap_or_default();
        if !commit_action(action) {
            return Err(invalid_todo(
                "the edited todo contains unsupported directives",
            ));
        }
        let oid = words
            .next()
            .ok_or_else(|| invalid_todo("an edited commit has no object ID"))?;
        let oid = commit_oid(repo, oid)?;
        if !seen.insert(oid.clone()) {
            return Err(invalid_todo("an edited commit appears more than once"));
        }
        let (segment_index, directives) = owners
            .remove(&oid)
            .ok_or_else(|| invalid_todo("an edited commit was not in the pending todo"))?;
        if segment_index < current_segment {
            return Err(invalid_todo(
                "commits cannot be moved across rebase control directives",
            ));
        }
        current_segment = segment_index;
        let segment = &mut segments[segment_index];
        if matches!(action, "drop" | "d")
            && directives
                .iter()
                .any(|line| matches!(line.split_whitespace().next(), Some("exec" | "x")))
        {
            return Err(invalid_todo("a dropped commit has an attached command"));
        }
        segment.ordered.push(line.to_owned());
        segment.ordered.extend(directives);
    }
    if owners
        .values()
        .any(|(_, directives)| !directives.is_empty())
    {
        return Err(invalid_todo("a commit with pending directives is missing"));
    }
    let mut output = Vec::new();
    for segment in segments {
        output.extend(segment.prefix);
        output.extend(segment.ordered);
        output.extend(segment.barrier);
    }
    Ok(format!("{}\n", output.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    #[test]
    fn respects_custom_comments_in_generated_and_paused_todos() {
        let test = TestRepo::with_initial_commit();
        let repo = test.repo();
        let mut config = repo.config().unwrap();
        let requested = format!("pick {}", test.head_oid());
        let expected = format!("{requested}\nupdate-ref refs/heads/dependent\n");
        for (setting, prefix) in [(";", ";"), ("auto", "#")] {
            config.set_str("core.commentChar", setting).unwrap();
            let generated = format!("{prefix} commands\n\n{expected}");
            assert_eq!(
                preserve_update_refs(&repo, &generated, &requested).unwrap(),
                expected
            );
            assert_eq!(
                preserve_paused_update_refs(&repo, &generated, &requested).unwrap(),
                expected
            );
        }
        config.set_str("core.commentChar", "").unwrap();
        assert!(todo_comment(&repo).is_err());
        std::fs::write(repo.path().join("config"), b"[core]\ncommentChar = \xff\n").unwrap();
        assert!(todo_comment(&repo).is_err());
    }

    #[test]
    fn keeps_reference_updates_with_reordered_and_edited_commits() {
        let test = TestRepo::with_initial_commit();
        let first = test.create_commit("first", &[("first", "a")]).to_string();
        let second = test.create_commit("second", &[("second", "b")]).to_string();
        let repo = test.repo();
        let generated = format!(
            "# comment\npick {first} first\nupdate-ref refs/heads/a\nu refs/heads/b\npick {second} second\nupdate-ref refs/heads/c\n"
        );
        let requested = format!(
            "pick {second} second\nexec git commit --amend -m revised\nsquash {first} first"
        );
        assert_eq!(
            preserve_update_refs(&repo, &generated, &requested).unwrap(),
            format!(
                "pick {second} second\nexec git commit --amend -m revised\nupdate-ref refs/heads/c\nsquash {first} first\nupdate-ref refs/heads/a\nu refs/heads/b\n"
            )
        );
    }

    #[test]
    fn rejects_todos_that_cannot_preserve_the_generated_updates() {
        let test = TestRepo::with_initial_commit();
        let first = test.repo().head().unwrap().target().unwrap().to_string();
        let repo = test.repo();
        let generated = format!("pick {first} first\nupdate-ref refs/heads/a\n");
        for (native, requested) in [
            ("update-ref refs/heads/a".to_string(), String::new()),
            (
                format!("pick {first}\nupdate-ref refs/tags/a"),
                String::new(),
            ),
            (
                format!("pick {first}\nupdate-ref refs/heads/a extra"),
                String::new(),
            ),
            (
                format!("pick {first}\nupdate-ref refs/heads/a..b"),
                String::new(),
            ),
            (format!("pick {first}\nlabel one"), String::new()),
            ("pick".to_string(), String::new()),
            (generated.clone(), "pick".to_string()),
            (generated.clone(), "update-ref refs/heads/a".to_string()),
            (generated.clone(), "u refs/heads/a".to_string()),
            (generated.clone(), String::new()),
            (generated.clone(), format!("pick {first}\npick {first}")),
            ("pick missing-object".to_string(), String::new()),
            (generated.clone(), "pick missing-object".to_string()),
        ] {
            assert!(preserve_update_refs(&repo, &native, &requested).is_err());
        }
    }

    #[test]
    fn retains_drop_and_non_commit_commands_without_generated_updates() {
        let test = TestRepo::with_initial_commit();
        let oid = test.repo().head().unwrap().target().unwrap().to_string();
        let requested = format!("# plan\nbreak\ndrop {oid} initial\nexec echo done");
        assert_eq!(
            preserve_update_refs(&test.repo(), "noop\n", &requested).unwrap(),
            format!("{requested}\n")
        );
    }

    #[test]
    fn editor_merges_plan_files_and_reports_io_errors() {
        let test = TestRepo::with_initial_commit();
        let oid = test.repo().head().unwrap().target().unwrap().to_string();
        let directory = tempfile::tempdir().unwrap();
        let plan = directory.path().join("plan");
        let todo = directory.path().join("todo");
        std::fs::write(&plan, format!("pick {oid} initial\n")).unwrap();
        std::fs::write(
            &todo,
            format!("pick {oid} initial\nupdate-ref refs/heads/a\n"),
        )
        .unwrap();
        run_update_refs_editor(&test.path, &plan, &todo).unwrap();
        assert_eq!(
            std::fs::read_to_string(&todo).unwrap(),
            format!("pick {oid} initial\nupdate-ref refs/heads/a\n")
        );
        assert!(run_update_refs_editor(directory.path(), &plan, &todo).is_err());
        assert!(
            run_update_refs_editor(&test.path, &plan, &directory.path().join("missing")).is_err()
        );
        assert!(
            run_update_refs_editor(&test.path, &directory.path().join("missing"), &todo).is_err()
        );
        std::fs::write(&plan, "pick missing-object\n").unwrap();
        assert!(run_update_refs_editor(&test.path, &plan, &todo).is_err());
        let blob = test.repo().blob(b"not a commit").unwrap();
        assert!(preserve_update_refs(&test.repo(), &format!("pick {blob}"), "").is_err());
    }

    #[test]
    fn preserves_plans_with_and_without_attached_updates() {
        let test = TestRepo::with_initial_commit();
        let first = test.repo().head().unwrap().target().unwrap().to_string();
        let second = test.create_commit("second", &[("second", "b")]).to_string();
        let generated =
            format!("\n# comment\npick {first}\npick {second}\nupdate-ref refs/heads/second");
        let requested = format!("pick {first}\npick {second}");
        assert_eq!(
            preserve_update_refs(&test.repo(), &generated, &requested).unwrap(),
            format!("pick {first}\npick {second}\nupdate-ref refs/heads/second\n")
        );
    }

    #[test]
    fn preserves_pending_refs_and_commands_when_reordering() {
        let test = TestRepo::with_initial_commit();
        let first = test.create_commit("first", &[("first", "a")]).to_string();
        let second = test.create_commit("second", &[("second", "b")]).to_string();
        let existing = format!(
            "update-ref refs/heads/already-applied\npick {first} first\nexec echo first\nupdate-ref refs/heads/first\npick {second} second\nu refs/heads/second\n"
        );
        let requested = format!("pick {second} second\npick {first} first");
        assert_eq!(
            preserve_paused_update_refs(&test.repo(), &existing, &requested).unwrap(),
            format!("update-ref refs/heads/already-applied\npick {second} second\nu refs/heads/second\npick {first} first\nexec echo first\nupdate-ref refs/heads/first\n")
        );
    }

    #[test]
    fn rejects_unsafe_pending_plan_edits() {
        let test = TestRepo::with_initial_commit();
        let first = test.repo().head().unwrap().target().unwrap().to_string();
        let second = test.create_commit("second", &[("second", "b")]).to_string();
        let existing =
            format!("pick {first} first\nexec echo first\nupdate-ref refs/heads/first\n");
        for (original, edited) in [
            ("pick".to_string(), String::new()),
            ("pick missing-object".to_string(), String::new()),
            (format!("pick {first}\npick {first}"), String::new()),
            (
                format!("pick {first}\nupdate-ref refs/tags/a"),
                String::new(),
            ),
            (
                format!("pick {first}\nupdate-ref refs/heads/a extra"),
                String::new(),
            ),
            (format!("pick {first}\nu refs/heads/a..b"), String::new()),
            (format!("pick {first}\nunknown command"), String::new()),
            (existing.clone(), format!("pick {first}\npick {first}")),
            (existing.clone(), format!("pick {second}")),
            (existing.clone(), "update-ref refs/heads/first".to_string()),
            (existing.clone(), "pick".to_string()),
            (existing.clone(), "pick missing-object".to_string()),
            (existing.clone(), format!("drop {first}")),
            (existing.clone(), String::new()),
        ] {
            assert!(
                preserve_paused_update_refs(&test.repo(), &original, &edited).is_err(),
                "original: {original:?}, edited: {edited:?}"
            );
        }
    }

    #[test]
    fn accepts_pending_commands_and_unreferenced_omissions() {
        let test = TestRepo::with_initial_commit();
        let first = test.repo().head().unwrap().target().unwrap().to_string();
        let second = test.create_commit("second", &[("second", "b")]).to_string();
        let existing = format!(
            "\n# note\nx echo ready\npick {first}\nupdate-ref refs/heads/a\npick {second}\n"
        );
        assert_eq!(
            preserve_paused_update_refs(&test.repo(), &existing, &format!("drop {first}")).unwrap(),
            format!("x echo ready\ndrop {first}\nupdate-ref refs/heads/a\n")
        );
        assert_eq!(
            preserve_paused_update_refs(&test.repo(), &existing, &format!("d {first}")).unwrap(),
            format!("x echo ready\nd {first}\nupdate-ref refs/heads/a\n")
        );
    }

    #[test]
    fn preserves_control_directives_and_reorders_only_within_their_segments() {
        let test = TestRepo::with_initial_commit();
        let first = test.create_commit("first", &[("first", "a")]).to_string();
        let second = test.create_commit("second", &[("second", "b")]).to_string();
        let third = test.create_commit("third", &[("third", "c")]).to_string();
        let existing = format!(
            "pick {first}\nupdate-ref refs/heads/first\npick {second}\nlabel branch\nreset onto\nmerge -C {first} branch\nupdate-ref refs/heads/merge\nbreak\nnoop\npick {third}\n"
        );
        let requested = format!("pick {second}\npick {first}\npick {third}");
        assert_eq!(
            preserve_paused_update_refs(&test.repo(), &existing, &requested).unwrap(),
            format!("pick {second}\npick {first}\nupdate-ref refs/heads/first\nlabel branch\nreset onto\nmerge -C {first} branch\nupdate-ref refs/heads/merge\nbreak\nnoop\npick {third}\n")
        );
        let crossing = format!("pick {third}\npick {first}\npick {second}");
        assert!(
            preserve_paused_update_refs(&test.repo(), &existing, &crossing)
                .unwrap_err()
                .to_string()
                .contains("cannot be moved across")
        );
    }

    #[test]
    fn preserves_short_control_directives_when_no_commits_remain() {
        let test = TestRepo::with_initial_commit();
        let existing = "b\nl branch\nt onto\nm branch\nnoop\n";
        assert_eq!(
            preserve_paused_update_refs(&test.repo(), existing, "").unwrap(),
            existing
        );
    }
}
