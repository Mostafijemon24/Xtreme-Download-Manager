//! Small shared helpers: time, file names, categories, MIME mapping.

use std::path::{Path, PathBuf};

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Make a file name safe for every platform: no separators, no control or reserved
/// characters, no Windows device names, no leading/trailing dots or spaces.
pub fn sanitize_file_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_matches('.').trim().to_string();
    if out.is_empty() {
        out = "download".into();
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.as_str()) {
        out = format!("_{out}");
    }
    // Keep names a sensible length while preserving the extension.
    if out.chars().count() > 180 {
        let ext = extension_of(&out);
        let base: String = out.chars().take(170).collect();
        out = match ext {
            Some(e) => format!("{base}.{e}"),
            None => base,
        };
    }
    out
}

pub fn extension_of(name: &str) -> Option<String> {
    let p = Path::new(name);
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 10)
}

pub fn stem_of(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
        .to_string()
}

pub fn with_extension(name: &str, ext: &str) -> String {
    format!("{}.{}", stem_of(name), ext)
}

/// Category used by the sidebar and folder organisation.
pub fn category_for(name: &str, mime: Option<&str>) -> &'static str {
    if let Some(ext) = extension_of(name) {
        let c = category_for_ext(&ext);
        if c != "other" {
            return c;
        }
    }
    if let Some(m) = mime {
        let m = m.to_ascii_lowercase();
        if m.starts_with("video/") {
            return "video";
        }
        if m.starts_with("audio/") {
            return "audio";
        }
        if m.starts_with("image/") {
            return "image";
        }
        if m == "application/pdf" || m.starts_with("text/") || m.contains("document") {
            return "document";
        }
        if m.contains("zip") || m.contains("compressed") || m.contains("x-tar") || m.contains("x-7z") {
            return "archive";
        }
        if m.contains("x-apple-diskimage") || m.contains("msdownload") || m.contains("x-msi") || m.contains("debian") || m.contains("x-rpm") {
            return "application";
        }
    }
    "other"
}

pub fn category_for_ext(ext: &str) -> &'static str {
    match ext {
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "flv" | "wmv" | "mpg" | "mpeg" | "3gp" | "ts" | "m2ts" | "ogv" => "video",
        "mp3" | "m4a" | "aac" | "wav" | "flac" | "ogg" | "opus" | "wma" | "aiff" | "aif" | "alac" | "oga" => "audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "rtf" | "odt" | "ods" | "odp" | "csv" | "epub" | "md" | "pages" | "numbers" | "key" => "document",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff" | "heic" | "avif" | "ico" => "image",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "tgz" | "zst" | "iso" | "lz" | "lzma" | "cab" => "archive",
        "exe" | "msi" | "dmg" | "pkg" | "deb" | "rpm" | "appimage" | "apk" | "jar" | "msix" | "appx" | "flatpak" | "snap" => "application",
        _ => "other",
    }
}

pub fn category_folder(category: &str) -> &'static str {
    match category {
        "video" => "Videos",
        "audio" => "Audio",
        "document" => "Documents",
        "image" => "Images",
        "archive" => "Archives",
        "application" => "Applications",
        _ => "Other",
    }
}

pub fn ext_for_mime(mime: &str) -> Option<&'static str> {
    let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    Some(match m.as_str() {
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/quicktime" => "mov",
        "video/x-msvideo" => "avi",
        "video/x-m4v" => "m4v",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/x-rar-compressed" | "application/vnd.rar" => "rar",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-tar" => "tar",
        "application/x-apple-diskimage" => "dmg",
        "application/vnd.debian.binary-package" => "deb",
        "application/x-rpm" => "rpm",
        "application/x-msdownload" | "application/vnd.microsoft.portable-executable" => "exe",
        "application/x-msi" => "msi",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "text/plain" => "txt",
        "text/csv" => "csv",
        "application/json" => "json",
        "text/html" => "html",
        _ => return None,
    })
}

/// Extensions that are the same container family, so a detected signature of one
/// doesn't mean a file named with the other is mislabelled.
pub fn same_family(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    const GROUPS: &[&[&str]] = &[
        &["jpg", "jpeg"],
        &["tif", "tiff"],
        &["mp4", "m4v", "m4a", "m4b", "mov", "3gp", "f4v"],
        &["zip", "docx", "xlsx", "pptx", "jar", "apk", "epub", "odt", "ods", "odp", "xpi", "crx", "ipa", "msix", "appx", "pages", "numbers", "key", "aar", "whl", "nupkg", "vsix"],
        &["gz", "tgz"],
        &["cfb", "msi", "doc", "xls", "ppt", "msg"],
        &["ogg", "oga", "ogv", "opus", "ogx"],
        &["mpg", "mpeg", "ts", "m2ts"],
        &["exe", "dll", "scr", "sys", "com"],
        &["aif", "aiff"],
        &["xml", "svg", "rss", "html", "htm", "plist"],
    ];
    GROUPS.iter().any(|g| g.contains(&a) && g.contains(&b))
}

/// Pick "name (1).ext", "name (2).ext"... until the path is free.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = stem_of(name);
    let ext = extension_of(name);
    for i in 1..10_000 {
        let n = match &ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let p = dir.join(&n);
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{}-{}", uuid::Uuid::new_v4(), name))
}

/// True when `child` is inside `parent` after normalisation (path traversal guard).
pub fn is_within(parent: &Path, child: &Path) -> bool {
    let norm = |p: &Path| -> PathBuf {
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                other => out.push(other.as_os_str()),
            }
        }
        out
    };
    norm(child).starts_with(norm(parent))
}

/// Parse RFC 6266 Content-Disposition, preferring filename* (RFC 5987).
pub fn filename_from_disposition(v: &str) -> Option<String> {
    let mut plain = None;
    for part in v.split(';') {
        let part = part.trim();
        let lower = part.to_ascii_lowercase();
        if lower.starts_with("filename*=") {
            let val = &part[10..];
            let val = val.trim_matches('"');
            // charset'lang'value
            let encoded = val.splitn(3, '\'').nth(2).unwrap_or(val);
            if let Ok(dec) = percent_encoding::percent_decode_str(encoded).decode_utf8() {
                let s = dec.to_string();
                if !s.trim().is_empty() {
                    return Some(s);
                }
            }
        } else if lower.starts_with("filename=") {
            let val = part[9..].trim().trim_matches('"').to_string();
            if !val.trim().is_empty() {
                plain = Some(val);
            }
        }
    }
    plain
}

pub fn filename_from_url(u: &url::Url) -> Option<String> {
    let seg = u.path_segments()?.filter(|s| !s.is_empty()).last()?.to_string();
    let dec = percent_encoding::percent_decode_str(&seg).decode_utf8().ok()?.to_string();
    if dec.trim().is_empty() {
        None
    } else {
        Some(dec)
    }
}

pub fn human_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Looks like an HTML document (used to refuse web pages posing as media).
pub fn looks_like_html(head: &[u8]) -> bool {
    let s = String::from_utf8_lossy(&head[..head.len().min(2048)]).to_ascii_lowercase();
    let t = s.trim_start_matches('\u{feff}').trim_start();
    t.starts_with("<!doctype html") || t.starts_with("<html") || (t.starts_with('<') && (t.contains("<head") || t.contains("<body")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sanitize() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("  .hidden. "), "hidden");
        assert_eq!(sanitize_file_name("a:b?.mp4"), "a_b_.mp4");
    }
    #[test]
    fn disposition() {
        assert_eq!(filename_from_disposition("attachment; filename=\"a b.zip\"").unwrap(), "a b.zip");
        assert_eq!(filename_from_disposition("attachment; filename=x.zip; filename*=UTF-8''%E2%82%AC%20rates.zip").unwrap(), "€ rates.zip");
    }
    #[test]
    fn categories() {
        assert_eq!(category_for("x.MKV", None), "video");
        assert_eq!(category_for("noext", Some("audio/mpeg")), "audio");
        assert_eq!(category_for("setup.dmg", None), "application");
    }
    #[test]
    fn traversal() {
        assert!(is_within(Path::new("/a/b"), Path::new("/a/b/c.txt")));
        assert!(!is_within(Path::new("/a/b"), Path::new("/a/b/../c.txt")));
    }
    #[test]
    fn html_sniff() {
        assert!(looks_like_html(b"\n  <!DOCTYPE html><html>"));
        assert!(!looks_like_html(b"\x00\x00\x00\x18ftypmp42"));
    }
}
