//! Object ID parsing and formatting for both SHA-1 and SHA-256 repositories.

use git2::{ObjectFormat, Oid, Repository};

/// All-zero SHA-1 OID (40 hex zeros).
pub const ZERO_OID_SHA1: &str = "0000000000000000000000000000000000000000";

/// All-zero SHA-256 OID (64 hex zeros).
pub const ZERO_OID_SHA256: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// Empty tree OID for SHA-1 repositories.
pub const EMPTY_TREE_OID_SHA1: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Empty tree OID for SHA-256 repositories.
pub const EMPTY_TREE_OID_SHA256: &str =
    "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";

/// Parse a hex OID string using the repository's object format (SHA-1 or SHA-256).
///
/// `git2::Oid::from_str` hardcodes `ObjectFormat::Sha1` even when `unstable-sha256`
/// is enabled, so parsing 64-character SHA-256 OIDs requires `Oid::from_str_ext`.
pub fn parse_oid(repo: &Repository, s: &str) -> Result<Oid, git2::Error> {
    Oid::from_str_ext(s, repo.object_format())
}

/// Return the all-zero OID hex string matching the repository's object format.
pub fn zero_oid_str(repo: &Repository) -> &'static str {
    match repo.object_format() {
        ObjectFormat::Sha256 => ZERO_OID_SHA256,
        _ => ZERO_OID_SHA1,
    }
}

/// Return the empty-tree OID hex string matching the repository's object format.
pub fn empty_tree_oid_str(repo: &Repository) -> &'static str {
    match repo.object_format() {
        ObjectFormat::Sha256 => EMPTY_TREE_OID_SHA256,
        _ => EMPTY_TREE_OID_SHA1,
    }
}

/// Expected full hex length of an OID for this repository (40 for SHA-1, 64 for SHA-256).
pub fn full_oid_hex_len(repo: &Repository) -> usize {
    match repo.object_format() {
        ObjectFormat::Sha256 => 64,
        _ => 40,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use git2::RepositoryInitOptions;
    use tempfile::TempDir;

    fn init_repo(format: ObjectFormat) -> (TempDir, Repository) {
        let dir = TempDir::new().unwrap();
        let mut opts = RepositoryInitOptions::new();
        opts.object_format(format);
        let repo = Repository::init_opts(dir.path(), &opts).unwrap();
        (dir, repo)
    }

    #[test]
    fn sha1_helpers_handle_40_char_oids() {
        let (_dir, repo) = init_repo(ObjectFormat::Sha1);
        assert_eq!(full_oid_hex_len(&repo), 40);
        assert_eq!(zero_oid_str(&repo), ZERO_OID_SHA1);
        assert_eq!(empty_tree_oid_str(&repo), EMPTY_TREE_OID_SHA1);

        let valid = "a".repeat(40);
        let oid = parse_oid(&repo, &valid).unwrap();
        assert_eq!(oid.to_string(), valid);

        // A 64-char SHA-256 hex string is rejected in a SHA-1 repo
        assert!(parse_oid(&repo, &"b".repeat(64)).is_err());
        assert!(parse_oid(&repo, "not-hex").is_err());
    }

    #[test]
    fn sha256_helpers_handle_64_char_oids() {
        let (_dir, repo) = init_repo(ObjectFormat::Sha256);
        assert_eq!(full_oid_hex_len(&repo), 64);
        assert_eq!(zero_oid_str(&repo), ZERO_OID_SHA256);
        assert_eq!(empty_tree_oid_str(&repo), EMPTY_TREE_OID_SHA256);

        let valid = "a".repeat(64);
        let oid = parse_oid(&repo, &valid).unwrap();
        assert_eq!(oid.to_string(), valid);

        assert!(parse_oid(&repo, "not-hex").is_err());
    }
}
