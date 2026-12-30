use std::path::Path;

/// Supported archive and compressed stream formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveFormat {
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarZst,
    Gzip,
    Zstd,
    Rar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatCapabilities {
    pub can_read: bool,
    pub can_write: bool,
    pub supports_password: bool,
    pub supports_parallel_extract: bool,
    pub is_streaming_container: bool,
}

impl ArchiveFormat {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::SevenZ => "7-Zip",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
            Self::TarZst => "TAR.ZST",
            Self::Gzip => "GZIP",
            Self::Zstd => "ZSTD",
            Self::Rar => "RAR",
        }
    }

    pub const fn default_extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZ => "7z",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarZst => "tar.zst",
            Self::Gzip => "gz",
            Self::Zstd => "zst",
            Self::Rar => "rar",
        }
    }

    pub const fn capabilities(self) -> FormatCapabilities {
        match self {
            Self::Zip => FormatCapabilities {
                can_read: true,
                can_write: true,
                supports_password: true,
                supports_parallel_extract: true,
                is_streaming_container: false,
            },
            Self::SevenZ => FormatCapabilities {
                can_read: true,
                can_write: true,
                supports_password: true,
                supports_parallel_extract: false,
                is_streaming_container: false,
            },
            Self::Tar => FormatCapabilities {
                can_read: true,
                can_write: true,
                supports_password: false,
                supports_parallel_extract: false,
                is_streaming_container: true,
            },
            Self::TarGz | Self::TarZst => FormatCapabilities {
                can_read: true,
                can_write: true,
                supports_password: false,
                supports_parallel_extract: false,
                is_streaming_container: true,
            },
            Self::Gzip | Self::Zstd => FormatCapabilities {
                can_read: true,
                can_write: true,
                supports_password: false,
                supports_parallel_extract: false,
                is_streaming_container: true,
            },
            Self::Rar => FormatCapabilities {
                can_read: true,
                can_write: false,
                supports_password: true,
                supports_parallel_extract: false,
                is_streaming_container: false,
            },
        }
    }

    /// Detect format from leading magic bytes, optionally disambiguating
    /// `.tar.gz` / `.tar.zst` via filename extension.
    pub fn detect_from_magic(header: &[u8], path_hint: Option<&Path>) -> Option<Self> {
        // ZIP: PK\x03\x04, PK\x05\x06 (empty), PK\x07\x08 (spanned)
        if header.len() >= 4
            && header[0] == 0x50
            && header[1] == 0x4B
            && matches!(
                (header[2], header[3]),
                (0x03, 0x04) | (0x05, 0x06) | (0x07, 0x08)
            )
        {
            return Some(Self::Zip);
        }

        // 7z: 37 7A BC AF 27 1C
        if header.len() >= 6 && header[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
            return Some(Self::SevenZ);
        }

        // RAR4: 52 61 72 21 1A 07 00
        // RAR5: 52 61 72 21 1A 07 01 00
        if header.len() >= 7 && header[..6] == [0x52, 0x61, 0x72, 0x21, 0x1A, 0x07] {
            return Some(Self::Rar);
        }

        // GZIP: 1F 8B
        if header.len() >= 2 && header[0] == 0x1F && header[1] == 0x8B {
            if let Some(p) = path_hint {
                let lower = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
                    return Some(Self::TarGz);
                }
            }
            return Some(Self::Gzip);
        }

        // ZSTD: 28 B5 2F FD
        if header.len() >= 4 && header[..4] == [0x28, 0xB5, 0x2F, 0xFD] {
            if let Some(p) = path_hint {
                let lower = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if lower.ends_with(".tar.zst")
                    || lower.ends_with(".tar.zstd")
                    || lower.ends_with(".tzst")
                {
                    return Some(Self::TarZst);
                }
            }
            return Some(Self::Zstd);
        }

        // TAR (ustar magic at offset 257)
        if header.len() >= 263 && &header[257..262] == b"ustar" {
            return Some(Self::Tar);
        }

        None
    }

    /// Fallback detection strictly from file extension.
    pub fn detect_from_extension(path: &Path) -> Option<Self> {
        let lower = path
            .file_name()
            .and_then(|s| s.to_str())?
            .to_ascii_lowercase();

        if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
            return Some(Self::TarGz);
        }
        if lower.ends_with(".tar.zst") || lower.ends_with(".tar.zstd") || lower.ends_with(".tzst") {
            return Some(Self::TarZst);
        }
        if lower.ends_with(".zip")
            || lower.ends_with(".zipx")
            || lower.ends_with(".cbz")
            || lower.ends_with(".jar")
            || lower.ends_with(".apk")
        {
            return Some(Self::Zip);
        }
        if lower.ends_with(".7z") {
            return Some(Self::SevenZ);
        }
        if lower.ends_with(".rar") || lower.ends_with(".cbr") || is_legacy_rar_part(&lower) {
            return Some(Self::Rar);
        }
        if lower.ends_with(".tar") {
            return Some(Self::Tar);
        }
        if lower.ends_with(".gz") {
            return Some(Self::Gzip);
        }
        if lower.ends_with(".zst") || lower.ends_with(".zstd") {
            return Some(Self::Zstd);
        }
        None
    }

    /// Supported extensions for Windows Shell right-click menu & associations.
    pub const fn shell_extensions() -> &'static [&'static str] {
        &[
            ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".zst", ".zstd", ".tzst",
        ]
    }
}

fn is_legacy_rar_part(lower_name: &str) -> bool {
    if let Some((_, ext)) = lower_name.rsplit_once('.')
        && ext.len() == 3
        && ext.starts_with('r')
        && ext[1..].bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    false
}

/// Strip archive extensions cleanly, including compound suffixes (`.tar.gz`, `.tar.zst`)
/// and multi-volume RAR suffixes (`.part01.rar`, `.part1.rar`, `.r00`).
pub fn strip_archive_stem(path: &Path) -> String {
    let raw = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    let lower = raw.to_ascii_lowercase();

    for compound in [".tar.gz", ".tar.zst", ".tar.zstd"] {
        if lower.ends_with(compound) && raw.len() > compound.len() {
            return raw[..raw.len() - compound.len()].to_string();
        }
    }

    // Handle `.part01.rar` / `.part1.rar`
    if lower.ends_with(".rar") {
        let without_rar = &raw[..raw.len() - 4];
        let lower_wo = &lower[..lower.len() - 4];
        if let Some(dot_idx) = lower_wo.rfind(".part") {
            let suffix = &lower_wo[dot_idx + 5..];
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) && dot_idx > 0 {
                return without_rar[..dot_idx].to_string();
            }
        }
        if !without_rar.is_empty() {
            return without_rar.to_string();
        }
    }

    // Handle `.7z.001` multi-volume naming
    if let Some(idx) = lower.rfind(".7z.") {
        let suffix = &lower[idx + 4..];
        if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) && idx > 0 {
            return raw[..idx].to_string();
        }
    }

    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("archive")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_stem_handles_compound_and_multivolume() {
        assert_eq!(strip_archive_stem(Path::new("foo.tar.gz")), "foo");
        assert_eq!(strip_archive_stem(Path::new("backup.TAR.ZST")), "backup");
        assert_eq!(strip_archive_stem(Path::new("movie.part01.rar")), "movie");
        assert_eq!(strip_archive_stem(Path::new("data.7z.001")), "data");
        assert_eq!(strip_archive_stem(Path::new("demo.zip")), "demo");
    }

    #[test]
    fn detect_magic_bytes() {
        assert_eq!(
            ArchiveFormat::detect_from_magic(&[0x50, 0x4B, 0x03, 0x04], None),
            Some(ArchiveFormat::Zip)
        );
        assert_eq!(
            ArchiveFormat::detect_from_magic(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C], None),
            Some(ArchiveFormat::SevenZ)
        );
        assert_eq!(
            ArchiveFormat::detect_from_magic(
                &[0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x01, 0x00],
                None
            ),
            Some(ArchiveFormat::Rar)
        );
        assert_eq!(
            ArchiveFormat::detect_from_magic(&[0x1F, 0x8B, 0x08], Some(Path::new("a.tar.gz"))),
            Some(ArchiveFormat::TarGz)
        );
        assert_eq!(
            ArchiveFormat::detect_from_magic(
                &[0x28, 0xB5, 0x2F, 0xFD],
                Some(Path::new("a.tar.zst"))
            ),
            Some(ArchiveFormat::TarZst)
        );
    }
}
