use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use tauri::command;

use super::{get_file_blame, BlameLine, BlameResult};
use crate::commands::path_utils::validate_path_within_repo;
use crate::error::{GitnadoError, Result};
use crate::utils::create_command;

const IGNORE_FILE: &str = ".git-blame-ignore-revs";

fn invalid_blame_output() -> GitnadoError {
    GitnadoError::OperationFailed("Invalid output from git blame".to_string())
}

// Git C-quotes pathnames containing control characters, quotes or backslashes.
fn blame_path(value: &str) -> Result<String> {
    if !value.starts_with('"') {
        return Ok(value.to_string());
    }
    let bytes = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or_else(invalid_blame_output)?
        .as_bytes();
    let mut decoded = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            decoded.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        let escaped = *bytes.get(i).ok_or_else(invalid_blame_output)?;
        match escaped {
            b'\\' | b'"' => decoded.push(escaped),
            b'a' => decoded.push(7),
            b'b' => decoded.push(8),
            b't' => decoded.push(b'\t'),
            b'n' => decoded.push(b'\n'),
            b'v' => decoded.push(11),
            b'f' => decoded.push(12),
            b'r' => decoded.push(b'\r'),
            b'0'..=b'7' => {
                let digits = bytes.get(i..i + 3).ok_or_else(invalid_blame_output)?;
                if !digits.iter().all(|b| (b'0'..=b'7').contains(b)) {
                    return Err(invalid_blame_output());
                }
                let value = (digits[0] - b'0') as u16 * 64
                    + (digits[1] - b'0') as u16 * 8
                    + (digits[2] - b'0') as u16;
                decoded.push(u8::try_from(value).map_err(|_| invalid_blame_output())?);
                i += 2;
            }
            _ => return Err(invalid_blame_output()),
        }
        i += 1;
    }
    Ok(String::from_utf8_lossy(&decoded).into_owned())
}

fn parse_blame(output: &[u8], file_path: &str) -> Result<HashMap<usize, BlameLine>> {
    let text = String::from_utf8_lossy(output);
    let mut input = text.lines();
    let mut result = HashMap::new();
    while let Some(header) = input.next() {
        let mut fields = header.split_whitespace();
        let oid = fields.next().ok_or_else(invalid_blame_output)?;
        if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid_blame_output());
        }
        fields.next().ok_or_else(invalid_blame_output)?;
        let line_number: usize = fields
            .next()
            .ok_or_else(invalid_blame_output)?
            .parse()
            .map_err(|_| invalid_blame_output())?;
        let mut line = BlameLine {
            line_number,
            content: String::new(),
            commit_oid: oid.to_string(),
            commit_short_id: oid[..7].to_string(),
            author_name: String::new(),
            author_email: String::new(),
            timestamp: 0,
            summary: String::new(),
            is_boundary: false,
            orig_path: None,
        };
        let mut found_content = false;
        for field in input.by_ref() {
            if let Some(content) = field.strip_prefix('\t') {
                line.content = content.to_string();
                found_content = true;
                break;
            } else if let Some(name) = field.strip_prefix("author ") {
                line.author_name = name.to_string();
            } else if let Some(email) = field.strip_prefix("author-mail ") {
                line.author_email = email
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_string();
            } else if let Some(time) = field.strip_prefix("author-time ") {
                line.timestamp = time.parse().map_err(|_| invalid_blame_output())?;
            } else if let Some(summary) = field.strip_prefix("summary ") {
                line.summary = summary.to_string();
            } else if let Some(path) = field.strip_prefix("filename ") {
                let path = blame_path(path)?;
                line.orig_path = (path != file_path).then_some(path);
            } else if field == "boundary" {
                line.is_boundary = true;
            }
        }
        if !found_content {
            return Err(invalid_blame_output());
        }
        if oid.bytes().all(|b| b == b'0') {
            line.author_name = "Not Committed Yet".to_string();
            line.author_email.clear();
            line.timestamp = 0;
            line.summary.clear();
            line.orig_path = None;
        }
        result.insert(line_number, line);
    }
    Ok(result)
}

fn apply_blame(result: &mut BlameResult, mut parsed: HashMap<usize, BlameLine>) -> Result<()> {
    if parsed.len() != result.total_lines as usize {
        return Err(GitnadoError::OperationFailed(
            "File changed while loading blame; please retry".to_string(),
        ));
    }
    for line in &mut result.lines {
        let replacement = parsed
            .remove(&line.line_number)
            .ok_or_else(invalid_blame_output)?;
        if replacement.content != line.content {
            return Err(GitnadoError::OperationFailed(
                "File changed while loading blame; please retry".to_string(),
            ));
        }
        *line = replacement;
    }
    Ok(())
}

fn load_ignored_blame(
    path: &str,
    result: &mut BlameResult,
    commit_oid: Option<String>,
) -> Result<()> {
    let repo = git2::Repository::open(Path::new(path))?;
    let root = repo.workdir().ok_or_else(|| {
        GitnadoError::OperationFailed("Repository has no working tree".to_string())
    })?;
    // libgit2's blame API cannot ignore revisions; Git also reads its configured ignore files.
    let mut git = create_command("git");
    git.current_dir(root)
        .args(["-c", "core.quotepath=false", "blame", "--line-porcelain"]);
    let ignore_file = root.join(IGNORE_FILE);
    if ignore_file.is_file() {
        git.arg("--ignore-revs-file").arg(ignore_file);
    }
    if let Some(revision) = commit_oid {
        let commit = repo.revparse_single(&revision)?.peel_to_commit()?;
        git.arg(commit.id().to_string());
    }
    let output = git.arg("--").arg(&result.path).output()?;
    if !output.status.success() {
        return Err(GitnadoError::OperationFailed(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    let parsed = parse_blame(&output.stdout, &result.path)?;
    apply_blame(result, parsed)
}

#[command]
pub async fn get_file_blame_ignoring_revisions(
    path: String,
    file_path: String,
    commit_oid: Option<String>,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> Result<BlameResult> {
    let mut result = get_file_blame(
        path.clone(),
        file_path,
        commit_oid.clone(),
        start_line,
        end_line,
    )
    .await?;
    crate::utils::blocking_git(move || {
        load_ignored_blame(&path, &mut result, commit_oid)?;
        Ok(result)
    })
    .await
}

#[command]
pub async fn add_blame_ignored_revision(path: String, commit_oid: String) -> Result<bool> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(Path::new(&path))?;
        let root = repo.workdir().ok_or_else(|| {
            GitnadoError::OperationFailed("Repository has no working tree".to_string())
        })?;
        let oid = crate::utils::parse_oid(&repo, &commit_oid)?;
        let commit = repo.find_commit(oid)?;
        let oid = commit.id().to_string();
        let ignore_file = validate_path_within_repo(root, IGNORE_FILE)?;
        let content = match std::fs::read_to_string(&ignore_file) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.into()),
        };
        if content
            .lines()
            .any(|line| line.split('#').next().unwrap_or("").trim() == oid)
        {
            return Ok(false);
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(ignore_file)?;
        if !content.is_empty() && !content.ends_with('\n') {
            file.write_all(b"\n")?;
        }
        writeln!(file, "{oid}")?;
        Ok(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    #[test]
    fn commands_accept_camel_case_arguments_over_ipc() {
        let repo = TestRepo::with_initial_commit();
        let oid = repo.head_oid().to_string();
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![
                get_file_blame_ignoring_revisions,
                add_blame_ignored_revision
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let request = |command: &str, body: serde_json::Value| tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(any(windows, target_os = "android")) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_string(),
        };
        let added = tauri::test::get_ipc_response(
            &webview,
            request(
                "add_blame_ignored_revision",
                serde_json::json!({
                    "path": repo.path_str(),
                    "commitOid": oid,
                }),
            ),
        )
        .unwrap()
        .deserialize::<bool>()
        .unwrap();
        assert!(added);
        let result = tauri::test::get_ipc_response(
            &webview,
            request(
                "get_file_blame_ignoring_revisions",
                serde_json::json!({
                    "path": repo.path_str(),
                    "filePath": "README.md",
                    "commitOid": null,
                    "startLine": null,
                    "endLine": null,
                }),
            ),
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(result["path"], "README.md");
        assert_eq!(result["totalLines"], 1);
        for command in [
            "get_file_blame_ignoring_revisions",
            "add_blame_ignored_revision",
        ] {
            assert!(tauri::test::get_ipc_response(
                &webview,
                request(command, serde_json::json!({ "path": repo.path_str() })),
            )
            .is_err());
        }
        for body in [
            serde_json::json!({}),
            serde_json::json!({ "path": repo.path_str(), "filePath": "README.md", "commitOid": 1 }),
            serde_json::json!({ "path": repo.path_str(), "filePath": "README.md", "startLine": "bad" }),
            serde_json::json!({ "path": repo.path_str(), "filePath": "README.md", "endLine": "bad" }),
        ] {
            assert!(tauri::test::get_ipc_response(
                &webview,
                request("get_file_blame_ignoring_revisions", body),
            )
            .is_err());
        }
    }

    #[tokio::test]
    async fn ignores_default_file_and_preserves_normal_blame() {
        let repo = TestRepo::with_initial_commit();
        let original = repo.create_commit("Original", &[("code.txt", "alpha = one\nother line\n")]);
        let formatting = repo.create_commit("Format", &[("code.txt", "alpha=one\nother line\n")]);
        let normal = get_file_blame(repo.path_str(), "code.txt".into(), None, None, None)
            .await
            .unwrap();
        assert_eq!(normal.lines[0].commit_oid, formatting.to_string());

        let without_file =
            get_file_blame_ignoring_revisions(repo.path_str(), "code.txt".into(), None, None, None)
                .await
                .unwrap();
        assert_eq!(without_file.lines[0].commit_oid, formatting.to_string());

        assert!(
            add_blame_ignored_revision(repo.path_str(), formatting.to_string())
                .await
                .unwrap()
        );
        assert!(
            !add_blame_ignored_revision(repo.path_str(), formatting.to_string())
                .await
                .unwrap()
        );
        let ignored =
            get_file_blame_ignoring_revisions(repo.path_str(), "code.txt".into(), None, None, None)
                .await
                .unwrap();
        assert_eq!(ignored.lines[0].commit_oid, original.to_string());
        assert_eq!(ignored.lines[0].content, "alpha=one");
        assert_eq!(ignored.lines[0].summary, "Original");
        assert_eq!(ignored.lines[0].author_name, "Test User");
        assert_eq!(ignored.total_lines, 2);
    }

    #[tokio::test]
    async fn blames_a_filename_containing_pathspec_metacharacters() {
        let repo = TestRepo::with_initial_commit();
        let original = repo.create_commit(
            "Original",
            &[
                ("pattern[1].txt", "alpha = one\n"),
                ("pattern1.txt", "other\n"),
            ],
        );
        let formatting = repo.create_commit("Format", &[("pattern[1].txt", "alpha=one\n")]);
        add_blame_ignored_revision(repo.path_str(), formatting.to_string())
            .await
            .unwrap();
        let result = get_file_blame_ignoring_revisions(
            repo.path_str(),
            "pattern[1].txt".to_string(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(result.path, "pattern[1].txt");
        assert_eq!(result.lines[0].commit_oid, original.to_string());
    }

    #[tokio::test]
    async fn uses_configured_file_ranges_revisions_and_working_tree() {
        let repo = TestRepo::with_initial_commit();
        let original =
            repo.create_commit("Original", &[("code.txt", "first\nalpha = one\nthird\n")]);
        let formatting = repo.create_commit("Format", &[("code.txt", "first\nalpha=one\nthird\n")]);
        repo.create_file("ignore-list", &format!("{formatting}\n"));
        repo.repo()
            .config()
            .unwrap()
            .set_str("blame.ignoreRevsFile", "ignore-list")
            .unwrap();

        let historic = get_file_blame_ignoring_revisions(
            repo.path_str(),
            "code.txt".into(),
            Some(formatting.to_string()),
            Some(2),
            Some(2),
        )
        .await
        .unwrap();
        assert_eq!(historic.total_lines, 3);
        assert_eq!(historic.lines.len(), 1);
        assert_eq!(historic.lines[0].line_number, 2);
        assert_eq!(historic.lines[0].commit_oid, original.to_string());

        repo.create_file("code.txt", "first\nalpha=one\nuncommitted\n");
        let working =
            get_file_blame_ignoring_revisions(repo.path_str(), "code.txt".into(), None, None, None)
                .await
                .unwrap();
        assert_eq!(working.lines[1].commit_oid, original.to_string());
        assert!(working.lines[2].commit_oid.bytes().all(|b| b == b'0'));
        assert_eq!(working.lines[2].author_name, "Not Committed Yet");
        assert_eq!(working.lines[2].summary, "");
    }

    #[tokio::test]
    async fn reports_git_errors_and_keeps_existing_ignore_file_content() {
        let repo = TestRepo::with_initial_commit();
        let oid = repo.head_oid().to_string();
        repo.create_file(IGNORE_FILE, "# existing comment");
        assert!(add_blame_ignored_revision(repo.path_str(), oid.clone())
            .await
            .unwrap());
        assert_eq!(
            std::fs::read_to_string(repo.path.join(IGNORE_FILE)).unwrap(),
            format!("# existing comment\n{oid}\n")
        );
        let another = repo
            .create_commit("Another", &[("new.txt", "content")])
            .to_string();
        assert!(add_blame_ignored_revision(repo.path_str(), another.clone())
            .await
            .unwrap());
        assert_eq!(
            std::fs::read_to_string(repo.path.join(IGNORE_FILE)).unwrap(),
            format!("# existing comment\n{oid}\n{another}\n")
        );
        assert!(
            add_blame_ignored_revision(repo.path_str(), "not-an-oid".into())
                .await
                .is_err()
        );
        assert!(add_blame_ignored_revision(
            repo.path_str(),
            "1111111111111111111111111111111111111111".into()
        )
        .await
        .is_err());
        repo.create_file(IGNORE_FILE, "invalid revision\n");
        let error = get_file_blame_ignoring_revisions(
            repo.path_str(),
            "README.md".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("invalid"), "{error}");
    }

    #[tokio::test]
    async fn rejects_invalid_repositories_missing_files_and_unreadable_ignore_files() {
        let repo = TestRepo::with_initial_commit();
        let oid = repo.head_oid().to_string();
        assert!(add_blame_ignored_revision(
            repo.path.join("missing").to_string_lossy().into(),
            oid.clone()
        )
        .await
        .is_err());
        assert!(get_file_blame_ignoring_revisions(
            repo.path_str(),
            "missing".into(),
            None,
            None,
            None
        )
        .await
        .is_err());
        std::fs::create_dir(repo.path.join(IGNORE_FILE)).unwrap();
        assert!(add_blame_ignored_revision(repo.path_str(), oid.clone())
            .await
            .is_err());
        let bare = tempfile::tempdir().unwrap();
        git2::Repository::init_bare(bare.path()).unwrap();
        let bare_path = bare.path().to_string_lossy().to_string();
        let error = add_blame_ignored_revision(bare_path.clone(), oid)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no working tree"));
        let mut empty = BlameResult {
            path: "README.md".into(),
            lines: vec![],
            total_lines: 0,
        };
        assert!(load_ignored_blame(&bare_path, &mut empty, None).is_err());
        assert!(load_ignored_blame("/nonexistent/repository", &mut empty, None).is_err());
        assert!(
            load_ignored_blame(&repo.path_str(), &mut empty, Some("not-a-revision".into()))
                .is_err()
        );
    }

    #[tokio::test]
    async fn accepts_sha256_commit_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mut options = git2::RepositoryInitOptions::new();
        options.object_format(git2::ObjectFormat::Sha256);
        let repo = git2::Repository::init_opts(dir.path(), &options).unwrap();
        std::fs::write(dir.path().join("file.txt"), "hello\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("file.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = git2::Signature::now("Test", "test@example.com").unwrap();
        let oid = repo
            .commit(Some("HEAD"), &signature, &signature, "Initial", &tree, &[])
            .unwrap();
        let path = dir.path().to_string_lossy().to_string();
        assert_eq!(oid.to_string().len(), 64);
        assert!(add_blame_ignored_revision(path.clone(), oid.to_string())
            .await
            .unwrap());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(IGNORE_FILE)).unwrap(),
            format!("{oid}\n")
        );
        let result = get_file_blame_ignoring_revisions(path, "file.txt".into(), None, None, None)
            .await
            .unwrap();
        assert_eq!(result.lines[0].commit_oid.len(), 64);
    }

    #[tokio::test]
    async fn follows_renames_with_quoted_paths() {
        let repo = TestRepo::with_initial_commit();
        git2::Repository::open(&repo.path)
            .unwrap()
            .config()
            .unwrap()
            .set_bool("core.quotepath", true)
            .unwrap();
        let old_path = "old-é-name.txt";
        let new_path = "new-é-name.txt";
        let original = repo.create_commit("Original", &[(old_path, "alpha = one\nother line\n")]);
        let status = create_command("git")
            .current_dir(&repo.path)
            .args(["mv", old_path, new_path])
            .status()
            .unwrap();
        assert!(status.success());
        repo.create_commit("Rename", &[(new_path, "alpha = one\nother line\n")]);
        let formatting = repo.create_commit("Format", &[(new_path, "alpha=one\nother line\n")]);
        repo.create_file(IGNORE_FILE, &format!("{formatting}\n"));
        let output = create_command("git")
            .current_dir(&repo.path)
            .args(["blame", "--line-porcelain", "--", new_path])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("filename \"old-"));
        let result =
            get_file_blame_ignoring_revisions(repo.path_str(), new_path.into(), None, None, None)
                .await
                .unwrap();
        assert_eq!(result.lines[0].commit_oid, original.to_string());
        assert_eq!(result.lines[0].orig_path.as_deref(), Some(old_path));
    }

    #[test]
    fn decodes_git_quoted_paths() {
        assert_eq!(blame_path("plain é").unwrap(), "plain é");
        assert_eq!(
            blame_path(r#""a\tb\nc\rd\\e\"f\141""#).unwrap(),
            "a\tb\nc\rd\\e\"fa"
        );
        assert_eq!(blame_path(r#""\a\b\v\f""#).unwrap(), "\x07\x08\x0b\x0c");
        for value in [
            r#""unterminated"#,
            r#""bad\q""#,
            r#""bad\"#,
            r#""bad\""#,
            r#""\12""#,
            r#""\128""#,
            r#""\777""#,
        ] {
            assert!(blame_path(value).is_err(), "{value}");
        }
    }

    #[test]
    fn parses_porcelain_lines_and_rejects_malformed_records() {
        let oid = "1234567890123456789012345678901234567890";
        let output = format!("{oid} 1 1 1\nauthor Alice\nauthor-mail <a@example.com>\nauthor-time 42\nsummary Change\nboundary\nfilename \"old\\tname\"\n\tcontent\n");
        let records = parse_blame(output.as_bytes(), "new").unwrap();
        let line = &records[&1];
        assert_eq!(line.orig_path.as_deref(), Some("old\tname"));
        assert_eq!(line.author_email, "a@example.com");
        assert_eq!(line.timestamp, 42);
        assert!(line.is_boundary);
        assert_eq!(line.content, "content");
        let zero = format!("{} 1 1\nfilename new\n\twork\n", "0".repeat(40));
        assert_eq!(
            parse_blame(zero.as_bytes(), "new").unwrap()[&1].author_name,
            "Not Committed Yet"
        );
        for invalid in [
            "bad\n".to_string(),
            "\n".to_string(),
            format!("{} 1 1\n\tcontent\n", "g".repeat(40)),
            format!("{oid}\n"),
            format!("{oid} 1\n"),
            format!("{oid} 1 invalid\n"),
            format!("{oid} 1 1\nauthor-time invalid\n"),
            format!("{oid} 1 1\nfilename new\n"),
            format!("{oid} 1 1\nfilename \"bad\n\tcontent\n"),
        ] {
            assert!(parse_blame(invalid.as_bytes(), "new").is_err(), "{invalid}");
        }
    }

    #[test]
    fn refuses_missing_or_changed_lines_when_applying_blame() {
        let oid = "1234567890123456789012345678901234567890";
        let output = format!("{oid} 1 1\nfilename new\n\tcontent\n");
        let parsed = parse_blame(output.as_bytes(), "new").unwrap();
        let mut result = BlameResult {
            path: "new".into(),
            lines: vec![parsed[&1].clone()],
            total_lines: 1,
        };
        assert!(apply_blame(&mut result, HashMap::new()).is_err());
        let mut wrong_line = HashMap::new();
        wrong_line.insert(2, parsed[&1].clone());
        assert!(apply_blame(&mut result, wrong_line).is_err());
        result.lines[0].content = "changed".into();
        assert!(apply_blame(&mut result, parsed.clone())
            .unwrap_err()
            .to_string()
            .contains("changed"));
        result.lines[0].content = "content".into();
        assert!(apply_blame(&mut result, parsed).is_ok());
    }
}
