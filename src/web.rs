// SPDX-License-Identifier: GPL-3.0-or-later
//! Static files of the bundled web map (tar1090), served by the status
//! server under `/` next to `/data/*`. tar1090 only uses relative URLs, so it
//! works unchanged behind a path prefix such as Home Assistant ingress.
//!
//! Paths are whitelisted by shape (short ASCII segments, no dot files, no
//! `..`) and must name a regular file inside the web root; symlinks are not
//! followed.

use std::path::{Path, PathBuf};

const MAX_PATH: usize = 200;
const MAX_SEGMENTS: usize = 4;
const MAX_FILE_BYTES: u64 = 16 << 20;
/// Revalidated on every load: they name the cache-busted files.
const NO_CACHE: &[&str] = &["index.html", "config.js", "version.json"];

/// A file to send.
#[derive(Debug, PartialEq, Eq)]
pub struct WebFile {
    pub path: PathBuf,
    pub content_type: &'static str,
    /// tar1090's aircraft database files are stored gzip-compressed.
    pub encoding: Option<&'static str>,
    pub cache: &'static str,
}

fn segment_ok(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Media type by extension.
pub fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "geojson") => "application/json",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("gif") => "image/gif",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Maps a request path (`/`, `/script_<hash>.js`, `/db-x/ab.js` ...) to a
/// file under `root`, or `None` (404).
pub fn resolve(root: &Path, url_path: &str) -> Option<WebFile> {
    let rel = url_path.strip_prefix('/')?;
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if rel.len() > MAX_PATH {
        return None;
    }
    let segs: Vec<&str> = rel.split('/').collect();
    if segs.len() > MAX_SEGMENTS || !segs.iter().all(|s| segment_ok(s)) {
        return None;
    }
    let mut path = root.to_path_buf();
    for (i, s) in segs.iter().enumerate() {
        path.push(s);
        let m = std::fs::symlink_metadata(&path).ok()?;
        let last = i + 1 == segs.len();
        let ok = if last {
            m.is_file() && m.len() <= MAX_FILE_BYTES
        } else {
            m.is_dir()
        };
        if !ok {
            return None;
        }
    }
    let name = segs[segs.len() - 1];
    let db = segs.len() == 2 && segs[0].starts_with("db-") && name.ends_with(".js");
    Some(WebFile {
        content_type: if db {
            "application/json"
        } else {
            content_type(name)
        },
        encoding: db.then_some("gzip"),
        cache: if segs.len() == 1 && NO_CACHE.contains(&name) {
            "no-cache"
        } else {
            "public, max-age=1209600"
        },
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        let d = std::env::temp_dir().join(format!("sdrh-web-{}", std::process::id()));
        std::fs::create_dir_all(d.join("db-abc")).unwrap();
        std::fs::create_dir_all(d.join("libs")).unwrap();
        std::fs::write(d.join("index.html"), "<html>").unwrap();
        std::fs::write(d.join("config.js"), "x=1;").unwrap();
        std::fs::write(d.join("script_0f.js"), "y=2;").unwrap();
        std::fs::write(d.join(".hidden"), "no").unwrap();
        std::fs::write(d.join("db-abc/A1.js"), [0x1f, 0x8b]).unwrap();
        std::fs::write(d.join("libs/ol.js"), "z").unwrap();
        d
    }

    #[test]
    fn serves_the_index_and_assets_with_types_and_caching() {
        let r = root();
        let f = resolve(&r, "/").unwrap();
        assert_eq!(f.path, r.join("index.html"));
        assert_eq!(f.content_type, "text/html; charset=utf-8");
        assert_eq!(f.cache, "no-cache");
        assert_eq!(resolve(&r, "/config.js").unwrap().cache, "no-cache");
        let s = resolve(&r, "/script_0f.js").unwrap();
        assert_eq!(s.content_type, "text/javascript; charset=utf-8");
        assert_eq!(s.cache, "public, max-age=1209600");
        assert_eq!(s.encoding, None);
        assert!(resolve(&r, "/libs/ol.js").is_some());
    }

    #[test]
    fn database_files_are_sent_as_gzip_json() {
        let f = resolve(&root(), "/db-abc/A1.js").unwrap();
        assert_eq!(f.encoding, Some("gzip"));
        assert_eq!(f.content_type, "application/json");
    }

    #[test]
    fn traversal_dot_files_and_odd_paths_are_refused() {
        let r = root();
        for p in [
            "/../etc/passwd",
            "/libs/../index.html",
            "/.hidden",
            "//index.html",
            "/libs/",
            "/index.html%00",
            "/a b",
            "/missing.js",
            "/libs",
            "index.html",
            "/a/b/c/d/e.js",
        ] {
            assert_eq!(resolve(&r, p), None, "{p}");
        }
        assert_eq!(resolve(&r, &format!("/{}", "a".repeat(MAX_PATH + 1))), None);
    }

    #[test]
    fn symlinks_are_not_followed() {
        let r = root();
        let l = r.join("link.html");
        let _ = std::fs::remove_file(&l);
        std::os::unix::fs::symlink(r.join("index.html"), &l).unwrap();
        assert_eq!(resolve(&r, "/link.html"), None);
        let d = r.join("linkdir");
        let _ = std::fs::remove_file(&d);
        std::os::unix::fs::symlink(r.join("libs"), &d).unwrap();
        assert!(resolve(&r, "/libs/ol.js").is_some());
        assert_eq!(resolve(&r, "/linkdir/ol.js"), None);
    }

    #[test]
    fn types_by_extension() {
        assert_eq!(content_type("a.png"), "image/png");
        assert_eq!(content_type("a.svg"), "image/svg+xml");
        assert_eq!(content_type("a.geojson"), "application/json");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
