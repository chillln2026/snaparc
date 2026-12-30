use crate::format::strip_archive_stem;
use crate::tree::TopLevelSummary;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Strategy when an extraction destination path already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Automatically append ` (1)`, ` (2)`, etc. Never overwrite user data silently.
    #[default]
    AutoRename,
    Overwrite,
    Skip,
    Ask,
}

/// How extraction chooses its destination directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmartExtractMode {
    /// Single top-level folder -> extract directly into target parent;
    /// multiple scattered items or a single loose file -> create `<archive_stem>/`.
    #[default]
    Smart,
    /// Extract directly into target directory without wrapping.
    Direct,
    /// Always create `<archive_stem>/` subfolder.
    AlwaysSubfolder,
}

/// Computed plan for an extraction job.
#[derive(Debug, Clone)]
pub struct ExtractPlan {
    /// Directory into which archive entries will be written.
    pub output_dir: PathBuf,
    /// Optional remapping of the archive's single top-level directory name when
    /// Smart Extract detects an existing folder with the same name and `AutoRename` is active.
    pub remap_top_dir: Option<(String, String)>,
    /// The path to open or highlight in Explorer if "open folder after extract" is enabled.
    pub highlight_path: PathBuf,
    /// Whether `output_dir` was newly created as a wrapper folder.
    pub created_wrapper_folder: bool,
}

/// Plan the destination folder for an extraction job according to Smart Extract rules.
pub fn plan_extract_destination(
    archive_path: &Path,
    parent_dir: &Path,
    summary: &TopLevelSummary,
    mode: SmartExtractMode,
    conflict_policy: ConflictPolicy,
) -> ExtractPlan {
    let wrap_in_folder = match mode {
        SmartExtractMode::Direct => false,
        SmartExtractMode::AlwaysSubfolder => true,
        SmartExtractMode::Smart => summary.single_top_dir.is_none(),
    };

    if wrap_in_folder {
        let stem = strip_archive_stem(archive_path);
        let candidate = parent_dir.join(&stem);
        let final_dir = match conflict_policy {
            ConflictPolicy::AutoRename => resolve_unique_dir_path(&candidate),
            _ => candidate,
        };
        ExtractPlan {
            highlight_path: final_dir.clone(),
            output_dir: final_dir,
            remap_top_dir: None,
            created_wrapper_folder: true,
        }
    } else if let Some(top_dir) = &summary.single_top_dir {
        let candidate = parent_dir.join(top_dir);
        let (remap, highlight) =
            if conflict_policy == ConflictPolicy::AutoRename && candidate.exists() {
                let unique = resolve_unique_dir_path(&candidate);
                let new_name = unique
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(top_dir)
                    .to_string();
                (Some((top_dir.clone(), new_name)), unique)
            } else {
                (None, candidate)
            };
        ExtractPlan {
            output_dir: parent_dir.to_path_buf(),
            remap_top_dir: remap,
            highlight_path: highlight,
            created_wrapper_folder: false,
        }
    } else {
        ExtractPlan {
            output_dir: parent_dir.to_path_buf(),
            remap_top_dir: None,
            highlight_path: parent_dir.to_path_buf(),
            created_wrapper_folder: false,
        }
    }
}

/// Produce a non-colliding directory path: `dir` -> `dir (1)` -> `dir (2)` ...
pub fn resolve_unique_dir_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("extracted");
    for n in 1..100_000u32 {
        let candidate = parent.join(format!("{name} ({n})"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{name}_{}", std::process::id()))
}

/// Produce a non-colliding file path: `file.txt` -> `file (1).txt` -> `file (2).txt` ...
pub fn resolve_unique_file_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str());
    for n in 1..100_000u32 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}_{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn smart_extract_single_dir_vs_scattered() {
        let tmp = tempdir().unwrap();

        // Scattered files -> creates `<stem>` subfolder
        let scattered = TopLevelSummary {
            top_level_count: 3,
            single_top_dir: None,
            total_files: 3,
            total_dirs: 0,
            total_unpacked_bytes: 100,
            total_packed_bytes: 50,
            has_encrypted_entries: false,
        };
        let plan = plan_extract_destination(
            Path::new("photos.zip"),
            tmp.path(),
            &scattered,
            SmartExtractMode::Smart,
            ConflictPolicy::AutoRename,
        );
        assert!(plan.created_wrapper_folder);
        assert_eq!(plan.output_dir, tmp.path().join("photos"));

        // Single top-level dir with existing collision -> remaps to `app (1)`
        std::fs::create_dir(tmp.path().join("app")).unwrap();
        let single = TopLevelSummary {
            top_level_count: 1,
            single_top_dir: Some("app".to_string()),
            total_files: 5,
            total_dirs: 1,
            total_unpacked_bytes: 500,
            total_packed_bytes: 200,
            has_encrypted_entries: false,
        };
        let plan2 = plan_extract_destination(
            Path::new("release.zip"),
            tmp.path(),
            &single,
            SmartExtractMode::Smart,
            ConflictPolicy::AutoRename,
        );
        assert!(!plan2.created_wrapper_folder);
        assert_eq!(plan2.output_dir, tmp.path());
        assert_eq!(
            plan2.remap_top_dir,
            Some(("app".to_string(), "app (1)".to_string()))
        );
        assert_eq!(plan2.highlight_path, tmp.path().join("app (1)"));
    }
}
