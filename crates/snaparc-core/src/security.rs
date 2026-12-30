use crate::error::{SnapError, SnapResult};
use std::path::{Component, Path, PathBuf};

/// Windows reserved DOS device names that cannot be used directly as path segments.
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validate and sanitize an archive entry path against Zip Slip path traversal,
/// absolute/UNC/drive paths, and Windows-illegal filename characters.
///
/// Returns normalized slash-separated safe segments (e.g. `["dir", "file.txt"]`).
/// Returns `Ok(vec![])` for benign root placeholders like `"."` or `"./"`.
/// Returns `Err(SnapError::PathTraversal)` if the entry attempts to escape the root (`..`)
/// or carries a drive/UNC prefix.
pub fn sanitize_archive_path(raw: &str) -> SnapResult<Vec<String>> {
    if raw.contains('\0') {
        return Err(SnapError::PathTraversal(raw.to_string()));
    }

    // Reject Windows NT / UNC prefixes (`\\?\`, `\\.\`, `\\server\share`)
    if raw.starts_with("\\\\") || raw.starts_with("//") {
        return Err(SnapError::PathTraversal(raw.to_string()));
    }

    // Reject Windows drive-letter roots (`C:\...`, `C:/...`, `C:...`)
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(SnapError::PathTraversal(raw.to_string()));
    }

    // Reject leading absolute slash (`/etc/passwd`, `\Windows\System32`)
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(SnapError::PathTraversal(raw.to_string()));
    }

    let mut clean_segments: Vec<String> = Vec::new();
    for part in raw.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(SnapError::PathTraversal(raw.to_string()));
        }
        clean_segments.push(sanitize_windows_segment(part));
    }

    Ok(clean_segments)
}

/// Convert a single path segment into a Windows-safe segment while preserving Unicode/CJK.
pub fn sanitize_windows_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for ch in segment.chars() {
        let illegal = matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (ch as u32) < 0x20;
        if illegal {
            out.push('_');
        } else {
            out.push(ch);
        }
    }

    // Windows NTFS/Win32 strips trailing spaces and dots silently, which can cause collisions
    // or invalid lookups; replace trailing dots/spaces cleanly.
    let trimmed_end = out.trim_end_matches(['.', ' ']);
    if trimmed_end.len() < out.len() {
        let diff = out.len() - trimmed_end.len();
        out.truncate(trimmed_end.len());
        for _ in 0..diff {
            out.push('_');
        }
    }

    if out.is_empty() || out == "." || out == ".." {
        return "_".to_string();
    }

    // Guard reserved device names (e.g. `NUL`, `CON.txt`, `aux.log`)
    let stem = out.split('.').next().unwrap_or(&out);
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        out.insert(0, '_');
    }

    out
}

/// Join already-sanitized segments onto `base_dir` and double-check that no parent-dir
/// or prefix component sneaks in.
pub fn safe_join(base_dir: &Path, segments: &[String]) -> SnapResult<PathBuf> {
    let mut dest = base_dir.to_path_buf();
    for seg in segments {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['/', '\\', '\0']) {
            return Err(SnapError::PathTraversal(seg.clone()));
        }
        dest.push(seg);
    }

    // Defense-in-depth check on relative tail
    let rel = dest
        .strip_prefix(base_dir)
        .map_err(|_| SnapError::PathTraversal(dest.display().to_string()))?;
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return Err(SnapError::PathTraversal(dest.display().to_string())),
        }
    }

    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_zip_slip_variants() {
        assert!(sanitize_archive_path("../evil.txt").is_err());
        assert!(sanitize_archive_path("a/../../evil.txt").is_err());
        assert!(sanitize_archive_path("a\\..\\..\\evil.txt").is_err());
        assert!(sanitize_archive_path("/etc/passwd").is_err());
        assert!(sanitize_archive_path("\\Windows\\System32\\cmd.exe").is_err());
        assert!(sanitize_archive_path("C:\\Windows\\win.ini").is_err());
        assert!(sanitize_archive_path("\\\\server\\share\\x").is_err());
        assert!(sanitize_archive_path("dir/file\0.txt").is_err());
    }

    #[test]
    fn sanitizes_windows_illegal_and_reserved() {
        assert_eq!(
            sanitize_archive_path("docs/CON.txt").unwrap(),
            vec!["docs", "_CON.txt"]
        );
        assert_eq!(
            sanitize_archive_path("a/b:c*d?e/file. ").unwrap(),
            vec!["a", "b_c_d_e", "file__"]
        );
        assert_eq!(
            sanitize_archive_path("./中文目录/测试文件.txt").unwrap(),
            vec!["中文目录", "测试文件.txt"]
        );
    }
}
