//! Drive paths as the frontend sees them: split, join, and cross the URL boundary correctly.
//!
//! Normalisation itself (case folding, NFC, rejecting `..`) belongs to the backend, so nothing
//! here rewrites a segment's characters — the frontend's only job is to make sure the server
//! receives the name the visitor meant. Two boundaries matter:
//!
//! - **The query** is built by Task 3's client with form-urlencoding; [`encode_api_path`] is the
//!   path-form equivalent, used for URLs the frontend puts in the address bar.
//! - **The router's splat** may arrive still percent-encoded (`%E7%9B%B8%E5%86%8C/x` for
//!   `/相册/x`), so [`decode_splat_param`] turns it back into a drive path. [`canonical_pathname`]
//!   is the other direction: it repairs an address bar that never went through the encoder.

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use unicode_normalization::UnicodeNormalization;

/// The label for the drive root, where a path has no last segment to show.
const ROOT_LABEL: &str = "根目录";

/// Percent-encode set matching JavaScript's `encodeURIComponent`: everything except
/// `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is escaped (with uppercase hex).
const SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

fn encode_segment(segment: &str) -> String {
    utf8_percent_encode(segment, SEGMENT_ENCODE_SET).to_string()
}

/// The segments of a drive path, without the leading empty one a leading slash produces.
///
/// Empty segments are dropped rather than kept: the backend answers 400 for `/a//b`, so a
/// doubled slash in a hand-typed URL must not be sent on. A segment that *is* `.` or `..`
/// survives — the server rejects those, and silently rewriting them here would hide the
/// reason a path fails.
pub fn split_path(p: &str) -> Vec<&str> {
    p.split('/').filter(|segment| !segment.is_empty()).collect()
}

/// Joins segments (or whole paths) into an absolute drive path.
///
/// Each argument is split first, so joining `["/相册/", "2024"]` and `["相册", "2024"]` agree.
/// With nothing to join the answer is the root.
pub fn join_path(segments: &[&str]) -> String {
    let parts: Vec<&str> = segments
        .iter()
        .flat_map(|segment| split_path(segment))
        .collect();
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Reduces a drive path to the shape the app uses internally: one leading slash, no trailing
/// one. The root is `/`, never `""`.
pub fn normalize_drive_path(p: &str) -> String {
    join_path(&[p])
}

/// The directory one level up, or `/` when already at the root.
pub fn parent_path(p: &str) -> String {
    let mut parts = split_path(p);
    parts.pop();
    join_path(&parts)
}

/// The path of `name` inside `dir`.
pub fn child_path(dir: &str, name: &str) -> String {
    join_path(&[dir, name])
}

/// Percent-encodes a drive path for use as a *path*, segment by segment, matching
/// `encodeURIComponent` per segment (the `/` separators stay literal).
pub fn encode_api_path(p: &str) -> String {
    let parts = split_path(p);
    if parts.is_empty() {
        "/".to_string()
    } else {
        let encoded: Vec<String> = parts
            .iter()
            .map(|segment| encode_segment(segment))
            .collect();
        format!("/{}", encoded.join("/"))
    }
}

/// Decodes one URL segment, and refuses a decode that would change the path's shape.
///
/// Two failures are both answered by keeping the segment as it stands: a malformed escape
/// (`100%`, `%E4%B8%`) whose `decode_utf8` fails, and a decode that yields `/` (`%2F`), which
/// would turn one segment into two. A file really called `100%` must yield a listing request
/// for that name, not a crashed page.
fn decode_segment(segment: &str) -> String {
    if !segment.contains('%') {
        return segment.to_string();
    }
    match percent_encoding::percent_decode_str(segment).decode_utf8() {
        Ok(decoded) if !decoded.contains('/') => decoded.into_owned(),
        _ => segment.to_string(),
    }
}

/// The drive path a router splat param stands for.
///
/// The splat is handed over still encoded, segment by segment, so each is decoded on its own
/// (which is what makes the `%2F` rule above expressible). An absent or empty splat is the
/// drive root.
pub fn decode_splat_param(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "/".to_string();
    };
    if raw.is_empty() {
        return "/".to_string();
    }
    let decoded: Vec<String> = split_path(raw).iter().map(|s| decode_segment(s)).collect();
    if decoded.is_empty() {
        return "/".to_string();
    }
    let refs: Vec<&str> = decoded.iter().map(String::as_str).collect();
    join_path(&refs)
}

/// The encoded form a splat param *should* have, or `""` when it already does.
///
/// A canonical path is always its own canonical form, so a caller that navigates only on a
/// difference cannot loop.
pub fn canonical_splat(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    let parts = split_path(raw);
    if parts.is_empty() {
        // The root in whichever spelling (`""`, `"/"`, `"//"`): `""` tells the caller to
        // leave the URL alone.
        return String::new();
    }
    let canonical: Vec<String> = parts
        .iter()
        .map(|segment| encode_segment(&decode_segment(segment)))
        .collect();
    let canonical = canonical.join("/");
    if canonical == raw {
        String::new()
    } else {
        canonical
    }
}

/// The canonical form of a whole `location.pathname`, or `""` when it is already canonical.
///
/// The query and the hash are carried through untouched: only the path part goes through the
/// encoder, and only the path part can carry a broken escape. Idempotent, so a caller that
/// rewrites only on a difference cannot loop.
pub fn canonical_pathname(pathname: &str) -> String {
    let cut = pathname.find(['?', '#']);
    let (bare, suffix) = match cut {
        Some(index) => (&pathname[..index], &pathname[index..]),
        None => (pathname, ""),
    };
    // `canonical_splat` compares in splat form (no leading slash), so strip exactly one.
    let splat = bare.strip_prefix('/').unwrap_or(bare);
    let canonical = canonical_splat(Some(splat));
    if canonical.is_empty() {
        String::new()
    } else {
        format!("/{canonical}{suffix}")
    }
}

/// One crumb of the breadcrumb: what it says, and where clicking it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    pub name: String,
    pub path: String,
}

/// The chain of directories from the root down to `p`, `p` included.
///
/// Each crumb carries its own absolute path, so a component can link every one of them without
/// rebuilding prefixes. The root is named rather than left blank.
pub fn breadcrumb_segments(p: &str) -> Vec<Crumb> {
    let parts = split_path(p);
    let mut crumbs = vec![Crumb {
        name: ROOT_LABEL.to_string(),
        path: "/".to_string(),
    }];
    for (index, name) in parts.iter().enumerate() {
        crumbs.push(Crumb {
            name: (*name).to_string(),
            path: join_path(&parts[..=index]),
        });
    }
    crumbs
}

/// The name to show for a path: its last segment, or 根目录 for the root itself.
pub fn display_name(p: &str) -> &str {
    match split_path(p).last() {
        Some(last) => last,
        None => ROOT_LABEL,
    }
}

/// The one fold that lets two spellings of the same directory be compared: NFC, then
/// locale-independent lowercase (Rust's `to_lowercase`, like the server's).
fn fold_segment(segment: &str) -> String {
    let nfc: String = segment.nfc().collect();
    nfc.to_lowercase()
}

/// Whether two names mean the same file, ignoring case and Unicode spelling.
///
/// The single fold the whole frontend uses for name comparisons. This decides *identity*,
/// not display order.
pub fn same_name(a: &str, b: &str) -> bool {
    fold_segment(a) == fold_segment(b)
}

/// The real spelling of a path the server echoed in normalised form.
///
/// The server lowercases and NFC-normalises its echo, so the answer is taken from `requested`
/// — which a folder click built out of the listing's own `name`. Falls back to the normalised
/// path whenever the two do not line up.
pub fn spell_like(requested: &str, normalized: &str) -> String {
    let wanted = split_path(normalized);
    let parts = split_path(requested);
    if wanted.is_empty() || wanted.len() > parts.len() {
        return normalize_drive_path(normalized);
    }
    let prefix = &parts[..wanted.len()];
    let lines_up = prefix
        .iter()
        .zip(wanted.iter())
        .all(|(part, want)| fold_segment(part) == *want);
    if lines_up {
        join_path(prefix)
    } else {
        normalize_drive_path(normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_path_drops_empty_segments() {
        assert_eq!(split_path("/相册/2024"), vec!["相册", "2024"]);
        assert_eq!(split_path("相册/2024"), vec!["相册", "2024"]);
        assert_eq!(split_path("/相册/2024/"), vec!["相册", "2024"]);
        assert_eq!(split_path("/"), Vec::<&str>::new());
        assert_eq!(split_path(""), Vec::<&str>::new());
        assert_eq!(split_path("/a//b"), vec!["a", "b"]);
        // `.`/`..` survive: the server rejects them, frontend must not rewrite silently.
        assert_eq!(split_path("/a/../b"), vec!["a", "..", "b"]);
        assert_eq!(split_path("/./a"), vec![".", "a"]);
        assert_eq!(split_path("/相册/100% #1.mp4"), vec!["相册", "100% #1.mp4"]);
        assert_eq!(split_path("/My%20Photos"), vec!["My%20Photos"]);
    }

    #[test]
    fn join_and_normalize() {
        assert_eq!(join_path(&[]), "/");
        assert_eq!(join_path(&[""]), "/");
        assert_eq!(join_path(&["/"]), "/");
        assert_eq!(join_path(&["相册", "2024"]), "/相册/2024");
        assert_eq!(join_path(&["/相册", "/2024/"]), "/相册/2024");
        assert_eq!(join_path(&["/相册/", "2024", "春节"]), "/相册/2024/春节");
        for path in ["/", "/相册", "/相册/2024/春节", "/a/b/c"] {
            let parts = split_path(path);
            assert_eq!(join_path(&parts), path);
        }
        assert_eq!(normalize_drive_path(""), "/");
        assert_eq!(normalize_drive_path("/"), "/");
        assert_eq!(normalize_drive_path("相册"), "/相册");
        assert_eq!(normalize_drive_path("/相册/"), "/相册");
        assert_eq!(normalize_drive_path("//相册//2024//"), "/相册/2024");
    }

    #[test]
    fn parent_and_child() {
        assert_eq!(parent_path("/相册/2024"), "/相册");
        assert_eq!(parent_path("/相册"), "/");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(child_path("/", "相册"), "/相册");
        assert_eq!(child_path("/相册", "2024"), "/相册/2024");
        assert_eq!(child_path("/相册", "a/b"), "/相册/a/b");
    }

    #[test]
    fn encode_api_path_cases() {
        // Brief-verbatim case.
        assert_eq!(
            encode_api_path("/相册/100% #1"),
            "/%E7%9B%B8%E5%86%8C/100%25%20%231"
        );
        assert_eq!(encode_api_path("/相册/2024"), "/%E7%9B%B8%E5%86%8C/2024");
        assert_eq!(encode_api_path("/a b/c#d"), "/a%20b/c%23d");
        assert_eq!(encode_api_path("/"), "/");
        assert_eq!(encode_api_path("/My%20Photos"), "/My%2520Photos");
        assert_eq!(encode_api_path("/100% #1.mp4"), "/100%25%20%231.mp4");
        assert_eq!(encode_api_path("/a?b"), "/a%3Fb");
        assert_eq!(encode_api_path("/a+b"), "/a%2Bb");
        assert_eq!(encode_api_path("/it's"), "/it's");
        // encodeURIComponent unreserved punctuation stays literal.
        assert_eq!(encode_api_path("/-_.!~*'()"), "/-_.!~*'()");
    }

    #[test]
    fn decode_splat_param_cases() {
        // Brief-verbatim case.
        assert_eq!(decode_splat_param(Some("a%2Fb")), "/a%2Fb");
        assert_eq!(decode_splat_param(Some("%E7%9B%B8%E5%86%8C/x")), "/相册/x");
        assert_eq!(decode_splat_param(Some("相册/x")), "/相册/x");
        assert_eq!(decode_splat_param(None), "/");
        assert_eq!(decode_splat_param(Some("")), "/");
        assert_eq!(decode_splat_param(Some("/")), "/");
        assert_eq!(decode_splat_param(Some("a%20b/c%23d")), "/a b/c#d");
        assert_eq!(decode_splat_param(Some("a%3Fb/%2B")), "/a?b/+");
        assert_eq!(decode_splat_param(Some("it%27s")), "/it's");
        assert_eq!(decode_splat_param(Some("%F0%9F%93%B7")), "/📷");
        assert_eq!(decode_splat_param(Some("My%2520Photos")), "/My%20Photos");
        assert_eq!(decode_splat_param(Some("My%20Photos")), "/My Photos");
        assert_eq!(decode_splat_param(Some("a%2fb")), "/a%2fb");
        // Malformed escapes keep the raw segment; good segments still decode.
        assert_eq!(decode_splat_param(Some("100%")), "/100%");
        assert_eq!(decode_splat_param(Some("a/%E4%B8%")), "/a/%E4%B8%");
        assert_eq!(decode_splat_param(Some("bad%zz")), "/bad%zz");
        assert_eq!(decode_splat_param(Some("%E7%9B%B8%E5%86%8C/%")), "/相册/%");
    }

    #[test]
    fn encode_then_decode_round_trips() {
        for path in [
            "/",
            "/相册",
            "/相册/100% #1.mp4",
            "/My%20Photos",
            "/a?b/c#d",
            "/📷 相册",
            "/it's",
        ] {
            let encoded = encode_api_path(path);
            assert_eq!(
                decode_splat_param(Some(encoded.trim_start_matches('/'))),
                path
            );
        }
    }

    #[test]
    fn canonical_splat_cases() {
        for raw in [
            "",
            "/",
            "//",
            "a",
            "a/b",
            "%E7%9B%B8%E5%86%8C/2024",
            "a%20b",
            "My%2520Photos",
            "a%3Fb",
        ] {
            assert_eq!(canonical_splat(Some(raw)), "", "raw={raw}");
        }
        assert_eq!(canonical_splat(None), "");
        assert_eq!(canonical_splat(Some("100%")), "100%25");
        assert_eq!(canonical_splat(Some("a/%")), "a/%25");
        assert_eq!(canonical_splat(Some("a%2Fb")), "a%252Fb");
        assert_eq!(canonical_splat(Some("%e7%9b%b8")), "%E7%9B%B8");
        assert_eq!(canonical_splat(Some("a//b")), "a/b");
        // Idempotent: a canonical splat never rewrites (no redirect loop).
        for raw in ["100%", "a%2Fb", "%e7%9b%b8", "/", "a//b", "相册/x"] {
            let once = canonical_splat(Some(raw));
            let again_input = if once.is_empty() { raw } else { once.as_str() };
            assert_eq!(canonical_splat(Some(again_input)), "", "raw={raw}");
        }
        // Rewriting must not change which directory the splat means.
        for raw in [
            "100%",
            "a%2Fb",
            "%E7%9B%B8%E5%86%8C/x",
            "My%2520Photos",
            "a%20b",
        ] {
            let canonical = canonical_splat(Some(raw));
            let effective = if canonical.is_empty() {
                raw
            } else {
                canonical.as_str()
            };
            assert_eq!(
                decode_splat_param(Some(effective)),
                decode_splat_param(Some(raw)),
                "raw={raw}"
            );
        }
    }

    #[test]
    fn canonical_pathname_cases() {
        // Brief-verbatim case.
        assert_eq!(canonical_pathname("/100%?preview=x"), "/100%25?preview=x");
        for pathname in [
            "/",
            "",
            "/a",
            "/a/b",
            "/%E7%9B%B8%E5%86%8C/2024",
            "/setup",
            "/login?next=/x",
        ] {
            assert_eq!(canonical_pathname(pathname), "", "pathname={pathname}");
        }
        assert_eq!(canonical_pathname("/100%"), "/100%25");
        assert_eq!(canonical_pathname("/a/%"), "/a/%25");
        assert_eq!(canonical_pathname("/a%2Fb"), "/a%252Fb");
        // Query and hash carried through untouched.
        assert_eq!(canonical_pathname("/100%?x=1"), "/100%25?x=1");
        assert_eq!(canonical_pathname("/100%#top"), "/100%25#top");
        assert_eq!(canonical_pathname("/100%?x=1#top"), "/100%25?x=1#top");
        // Idempotent (no replaceState loop).
        for pathname in ["/100%", "/a%2Fb", "/%e7%9b%b8", "/a//b", "/相册/x"] {
            let once = canonical_pathname(pathname);
            let again_input = if once.is_empty() {
                pathname
            } else {
                once.as_str()
            };
            assert_eq!(canonical_pathname(again_input), "", "pathname={pathname}");
        }
        // Same directory before and after the rewrite.
        for pathname in [
            "/100%",
            "/a%2Fb",
            "/%E7%9B%B8%E5%86%8C/x",
            "/My%2520Photos",
            "/a%20b",
        ] {
            let canonical = canonical_pathname(pathname);
            let after = if canonical.is_empty() {
                pathname.to_string()
            } else {
                canonical
            };
            let bare_after = after
                .split(['?', '#'])
                .next()
                .unwrap()
                .trim_start_matches('/');
            let bare_before = pathname
                .split(['?', '#'])
                .next()
                .unwrap()
                .trim_start_matches('/');
            assert_eq!(
                decode_splat_param(Some(bare_after)),
                decode_splat_param(Some(bare_before)),
                "pathname={pathname}"
            );
        }
    }

    #[test]
    fn same_name_cases() {
        // Brief-verbatim case (full-width folds to ASCII lowercase).
        assert!(same_name("ＡＢＣ.JPG", "ａｂｃ.jpg"));
        assert!(same_name("A.JPG", "a.jpg"));
        assert!(same_name("caf\u{0065}\u{0301}", "caf\u{00e9}"));
        assert!(!same_name("a.jpg", "b.jpg"));
        assert!(!same_name("a.jpg", "a.jpg "));
        // Rust/JS toLowerCase folds İ (U+0130) to "i\u{307}", not "i".
        assert!(!same_name("İ", "i"));
        assert!(same_name("IMG_001.JPG", "img_001.jpg"));
    }

    #[test]
    fn spell_like_cases() {
        assert_eq!(spell_like("/相册/Photos", "/相册/photos"), "/相册/Photos");
        assert_eq!(
            spell_like("/MyPhotos/2024", "/myphotos/2024"),
            "/MyPhotos/2024"
        );
        assert_eq!(spell_like("/相册", "/"), "/");
        assert_eq!(spell_like("/", "/"), "/");
        assert_eq!(spell_like("/相册", "/其他"), "/其他");
        assert_eq!(spell_like("/相册", "/相册/2024"), "/相册/2024");
        // NFC fold: decomposed requested spelling wins over precomposed echo.
        let decomposed = "/caf\u{0065}\u{0301}/2024";
        let precomposed = "/caf\u{00e9}/2024";
        assert_eq!(spell_like(decomposed, precomposed), decomposed);
    }

    #[test]
    fn breadcrumb_and_display_name() {
        assert_eq!(
            breadcrumb_segments("/相册/2024"),
            vec![
                Crumb {
                    name: "根目录".to_string(),
                    path: "/".to_string()
                },
                Crumb {
                    name: "相册".to_string(),
                    path: "/相册".to_string()
                },
                Crumb {
                    name: "2024".to_string(),
                    path: "/相册/2024".to_string()
                },
            ]
        );
        assert_eq!(
            breadcrumb_segments("/"),
            vec![Crumb {
                name: "根目录".to_string(),
                path: "/".to_string()
            }]
        );
        assert_eq!(breadcrumb_segments(""), breadcrumb_segments("/"));
        assert_eq!(
            breadcrumb_segments("/相册/100% #1"),
            vec![
                Crumb {
                    name: "根目录".to_string(),
                    path: "/".to_string()
                },
                Crumb {
                    name: "相册".to_string(),
                    path: "/相册".to_string()
                },
                Crumb {
                    name: "100% #1".to_string(),
                    path: "/相册/100% #1".to_string()
                },
            ]
        );
        assert_eq!(display_name("/"), "根目录");
        assert_eq!(display_name(""), "根目录");
        assert_eq!(display_name("/相册/2024"), "2024");
        assert_eq!(display_name("/相册/2024/"), "2024");
        assert_eq!(display_name("/相册/100% #1"), "100% #1");
    }
}
