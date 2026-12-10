use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InvalidPath {
    #[error("path contains a dot segment")]
    DotSegment,
    #[error("path contains an empty segment")]
    EmptySegment,
}

/// Normalizes an already percent-decoded path: NFC, lowercase, leading `/`, no trailing slash.
pub fn normalize_path(raw: &str) -> Result<String, InvalidPath> {
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    if trimmed.is_empty() {
        return Ok("/".to_string());
    }

    let mut segments = Vec::new();
    for (index, segment) in trimmed.split('/').enumerate() {
        if index == 0 && segment.is_empty() {
            continue;
        }
        if segment.is_empty() {
            return Err(InvalidPath::EmptySegment);
        }
        if segment == "." || segment == ".." {
            return Err(InvalidPath::DotSegment);
        }
        segments.push(segment.nfc().collect::<String>().to_lowercase());
    }

    Ok(format!("/{}", segments.join("/")))
}

const GRAPH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Percent-encodes each path segment for a Graph `root:` address, keeping `/` as the separator.
pub fn graph_escape(path: &str) -> String {
    let mut escaped = String::new();
    for (index, segment) in path.split('/').enumerate() {
        if index > 0 {
            escaped.push('/');
        }
        escaped.push_str(&utf8_percent_encode(segment, GRAPH_SEGMENT).to_string());
    }
    escaped
}

/// Ancestors of `path` from the root down to its parent, excluding `path` itself.
pub fn parent_dirs(path: &str) -> Vec<String> {
    let mut parents = Vec::new();
    let mut current = String::new();
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        parents.push(if current.is_empty() {
            "/".to_string()
        } else {
            current.clone()
        });
        current.push('/');
        current.push_str(segment);
    }
    parents
}

/// A configured root folder, as stored: trimmed, then normalized; blank means the drive root.
pub fn normalize_root_path(raw: &str) -> Result<String, InvalidPath> {
    normalize_path(raw.trim())
}

/// The real drive path of virtual `path` under configured `root` (both already normalized).
pub fn join_root(root: &str, path: &str) -> String {
    if root == "/" {
        path.to_string()
    } else if path == "/" {
        root.to_string()
    } else {
        format!("{root}{path}")
    }
}

/// The virtual path of `real` under `root`, or `None` when `real` is not at or below the root.
pub fn strip_root(root: &str, real: &str) -> Option<String> {
    if root == "/" {
        return Some(real.to_string());
    }
    if real == root {
        return Some("/".to_string());
    }
    real.strip_prefix(root)
        .filter(|rest| rest.starts_with('/'))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_case_and_trailing_slash() {
        assert_eq!(normalize_path("/A/B/").unwrap(), "/a/b");
    }

    #[test]
    fn rejects_dot_and_empty_segments() {
        assert!(normalize_path("/a/../b").is_err());
        assert!(normalize_path("/a//b").is_err());
    }

    #[test]
    fn dot_and_empty_segments_report_their_kind() {
        assert_eq!(
            normalize_path("/a/../b").unwrap_err(),
            InvalidPath::DotSegment
        );
        assert_eq!(normalize_path("/a/.").unwrap_err(), InvalidPath::DotSegment);
        assert_eq!(
            normalize_path("/a//b").unwrap_err(),
            InvalidPath::EmptySegment
        );
        assert_eq!(
            normalize_path("//a").unwrap_err(),
            InvalidPath::EmptySegment
        );
        assert_eq!(normalize_path("//").unwrap_err(), InvalidPath::EmptySegment);
    }

    #[test]
    fn root_forms_normalize_to_root() {
        assert_eq!(normalize_path("/").unwrap(), "/");
        assert_eq!(normalize_path("").unwrap(), "/");
    }

    #[test]
    fn always_yields_a_leading_slash() {
        assert_eq!(normalize_path("a/b").unwrap(), "/a/b");
    }

    #[test]
    fn lowercases_non_ascii_and_keeps_emoji() {
        assert_eq!(
            normalize_path("/\u{c4}/\u{1f600}").unwrap(),
            "/\u{e4}/\u{1f600}"
        );
    }

    #[test]
    fn percent_escapes_are_not_decoded() {
        assert_eq!(normalize_path("/a/My%20Photos").unwrap(), "/a/my%20photos");
        assert_eq!(normalize_path("/a/%2e%2e/b").unwrap(), "/a/%2e%2e/b");
    }

    #[test]
    fn nfc_equivalence() {
        assert_eq!(
            normalize_path("/cafe\u{301}").unwrap(),
            normalize_path("/caf\u{e9}").unwrap()
        );
        assert_eq!(normalize_path("/cafe\u{301}").unwrap(), "/caf\u{e9}");
    }

    #[test]
    fn normalization_is_idempotent() {
        for raw in [
            "/",
            "/A/B/",
            "/cafe\u{301}",
            "/\u{1f600}/X",
            "/a/My%20Photos",
        ] {
            let once = normalize_path(raw).unwrap();
            assert_eq!(normalize_path(&once).unwrap(), once, "raw: {raw}");
        }
    }

    #[test]
    fn escapes_for_graph() {
        assert_eq!(graph_escape("/a b/100%/#1"), "/a%20b/100%25/%231");
    }

    #[test]
    fn escapes_keep_unreserved_characters() {
        assert_eq!(graph_escape("/a-b_c.d~e/f"), "/a-b_c.d~e/f");
        assert_eq!(graph_escape("/"), "/");
    }

    #[test]
    fn escapes_cjk_emoji_and_quotes() {
        assert_eq!(
            graph_escape("/\u{4e2d}\u{6587}/\u{1f600}/\"q\"/'s'"),
            "/%E4%B8%AD%E6%96%87/%F0%9F%98%80/%22q%22/%27s%27"
        );
        assert_eq!(graph_escape("/a?b=c&d"), "/a%3Fb%3Dc%26d");
    }

    #[test]
    fn parent_dirs_root_to_parent() {
        assert_eq!(parent_dirs("/a/b"), vec!["/".to_string(), "/a".to_string()]);
        assert_eq!(parent_dirs("/a"), vec!["/".to_string()]);
        assert_eq!(parent_dirs("/"), Vec::<String>::new());
        assert_eq!(
            parent_dirs("/a/b/"),
            vec!["/".to_string(), "/a".to_string()]
        );
        assert_eq!(
            parent_dirs("/a/b/c"),
            vec!["/".to_string(), "/a".to_string(), "/a/b".to_string()]
        );
    }

    #[test]
    fn normalize_root_path_cases() {
        assert_eq!(normalize_root_path("").unwrap(), "/");
        assert_eq!(normalize_root_path("   ").unwrap(), "/");
        assert_eq!(normalize_root_path("Photos").unwrap(), "/photos");
        assert_eq!(
            normalize_root_path(" /Photos/2024/ ").unwrap(),
            "/photos/2024"
        );
        assert_eq!(normalize_root_path("/").unwrap(), "/");
        assert_eq!(
            normalize_root_path("/a/../b").unwrap_err(),
            InvalidPath::DotSegment
        );
        assert_eq!(
            normalize_root_path("/a//b").unwrap_err(),
            InvalidPath::EmptySegment
        );
    }

    #[test]
    fn join_and_strip_root_cases() {
        assert_eq!(join_root("/", "/a/b"), "/a/b");
        assert_eq!(join_root("/", "/"), "/");
        assert_eq!(join_root("/photos", "/"), "/photos");
        assert_eq!(join_root("/photos", "/2024/x.mp4"), "/photos/2024/x.mp4");
        // 往返：strip 是 join 在根下路径上的逆
        assert_eq!(strip_root("/photos", "/photos"), Some("/".to_string()));
        assert_eq!(
            strip_root("/photos", "/photos/2024"),
            Some("/2024".to_string())
        );
        assert_eq!(strip_root("/", "/a"), Some("/a".to_string()));
        assert_eq!(strip_root("/photos", "/other"), None);
        assert_eq!(strip_root("/photos", "/photos-other"), None);
    }
}
