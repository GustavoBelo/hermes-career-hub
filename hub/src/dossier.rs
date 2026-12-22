use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::config::{AccountConfig, BASELINE_BLOCKED_FILES};
use crate::error::{AppError, AppResult};

const MAX_DOSSIER_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ARTIFACT_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct DossierFile {
    pub canonical_rel_path: String,
    pub content: String,
    pub sha256: String,
    pub bytes: usize,
}

pub fn read_dossier(account: &AccountConfig, rel_path: &str) -> AppResult<DossierFile> {
    read_dossier_confined(account, rel_path, None)
}

/// Reads a dossier file. With `anchor`, the target must live in the same directory tree as
/// the job's own `dossier_path` (or be that exact file when it sits at the repo root), so a
/// job cannot be used to browse the rest of the shared repository.
pub fn read_dossier_confined(
    account: &AccountConfig,
    rel_path: &str,
    anchor: Option<&str>,
) -> AppResult<DossierFile> {
    let (canonical_root, canonical_target) = resolve_confined(account, rel_path)?;
    let canonical_rel = canonical_target
        .strip_prefix(&canonical_root)
        .map_err(|_| AppError::Forbidden("path escapes account repo_root".to_string()))?;

    if let Some(anchor) = anchor {
        validate_relative_input(anchor)?;
        let anchor_dir = Path::new(anchor)
            .parent()
            .filter(|p| !p.as_os_str().is_empty());
        let allowed = match anchor_dir {
            Some(dir) => {
                let canonical_dir = std::fs::canonicalize(canonical_root.join(dir))
                    .map_err(|_| AppError::NotFound("dossier directory not found".to_string()))?;
                canonical_target.starts_with(&canonical_dir)
            }
            None => std::fs::canonicalize(canonical_root.join(anchor))
                .is_ok_and(|exact| exact == canonical_target),
        };
        if !allowed {
            return Err(AppError::Forbidden(
                "file is outside the job's dossier directory".to_string(),
            ));
        }
    }

    let raw = read_regular_file(&canonical_target, MAX_DOSSIER_BYTES)?;
    let content = String::from_utf8(raw)
        .map_err(|_| AppError::BadRequest("dossier file is not valid UTF-8".to_string()))?;

    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    let sha256 = hex::encode(hasher.finalize());
    let bytes = content.len();

    Ok(DossierFile {
        canonical_rel_path: path_to_posix(canonical_rel),
        content,
        sha256,
        bytes,
    })
}

/// Reads a file an agent listed in an approval, for the person deciding it. Agents list absolute
/// paths, so one under repo_root counts as relative to it. A file that changed since it was hashed is
/// refused: what is on screen must be what gets approved.
pub fn read_artifact(
    account: &AccountConfig,
    path: &str,
    expected_sha256: Option<&str>,
) -> AppResult<Vec<u8>> {
    let rel_path = account
        .repo_root
        .as_deref()
        .and_then(|root| Path::new(path).strip_prefix(root).ok())
        .and_then(Path::to_str)
        .unwrap_or(path);
    let (_, target) = resolve_confined(account, rel_path)?;
    let bytes = read_regular_file(&target, MAX_ARTIFACT_BYTES)?;
    if expected_sha256.is_some_and(|sha| sha != hex::encode(Sha256::digest(&bytes))) {
        return Err(AppError::Conflict(
            "the file changed after this approval was created".to_string(),
        ));
    }
    Ok(bytes)
}

/// Resolves a path written by an agent into `(root, file)`, refusing whatever leaves the account's
/// repo_root or matches its denylist.
fn resolve_confined(account: &AccountConfig, rel_path: &str) -> AppResult<(PathBuf, PathBuf)> {
    let repo_root = account.repo_root.as_ref().ok_or_else(|| {
        AppError::NotFound("repo_root is not configured for this account".to_string())
    })?;

    validate_relative_input(rel_path)?;

    if is_path_blocked(Path::new(rel_path), &account.blocked_files) {
        return Err(AppError::Forbidden(
            "requested file is blocked by account policy".to_string(),
        ));
    }

    let canonical_root = std::fs::canonicalize(repo_root)
        .map_err(|_| AppError::NotFound("configured repo_root is not accessible".to_string()))?;

    let candidate = canonical_root.join(rel_path);
    let canonical_target = std::fs::canonicalize(&candidate).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound("dossier file not found".to_string())
        } else {
            AppError::Forbidden("dossier path cannot be resolved".to_string())
        }
    })?;

    // Strict canonical confinement prevents `..` and symlinks from escaping repo_root.
    if !canonical_target.starts_with(&canonical_root) {
        return Err(AppError::Forbidden(
            "path escapes account repo_root".to_string(),
        ));
    }

    let canonical_rel = canonical_target
        .strip_prefix(&canonical_root)
        .map_err(|_| AppError::Forbidden("path escapes account repo_root".to_string()))?;

    if is_path_blocked(canonical_rel, &account.blocked_files) {
        return Err(AppError::Forbidden(
            "resolved file is blocked by account policy".to_string(),
        ));
    }

    Ok((canonical_root, canonical_target))
}

fn read_regular_file(path: &Path, max_bytes: u64) -> AppResult<Vec<u8>> {
    let metadata = std::fs::metadata(path)
        .map_err(|_| AppError::NotFound("dossier file not found".to_string()))?;
    if !metadata.is_file() {
        return Err(AppError::BadRequest(
            "dossier path must refer to a regular file".to_string(),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(AppError::BadRequest(
            "dossier file exceeds maximum size limit".to_string(),
        ));
    }
    std::fs::read(path).map_err(|e| AppError::Internal(format!("failed to read dossier file: {e}")))
}

fn validate_relative_input(rel_path: &str) -> AppResult<()> {
    if rel_path.trim().is_empty() {
        return Err(AppError::BadRequest(
            "dossier path must not be empty".to_string(),
        ));
    }
    if rel_path.contains('\0') || rel_path.contains('\\') {
        return Err(AppError::Forbidden("invalid dossier path".to_string()));
    }
    let path = Path::new(rel_path);
    if path.is_absolute() {
        return Err(AppError::Forbidden(
            "absolute dossier paths are not allowed".to_string(),
        ));
    }
    for comp in path.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::Forbidden(
                    "path traversal is not allowed".to_string(),
                ));
            }
        }
    }
    Ok(())
}

/// Checks whether a relative path matches either the account's configured
/// `blocked_files` patterns or the hardcoded baseline security denylist.
pub fn is_path_blocked(rel_path: &Path, configured_patterns: &[String]) -> bool {
    let posix = path_to_posix(rel_path);
    let file_name = rel_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();

    let all_patterns = configured_patterns
        .iter()
        .map(String::as_str)
        .chain(BASELINE_BLOCKED_FILES.iter().copied());

    for raw_pat in all_patterns {
        let pat = raw_pat.trim();
        if pat.is_empty() {
            continue;
        }
        if pat.contains('/') {
            if wildcard_match(pat, &posix) {
                return true;
            }
            if let Some(prefix) = pat.strip_suffix("/**")
                && (posix == prefix || posix.starts_with(&format!("{prefix}/")))
            {
                return true;
            }
        } else {
            if wildcard_match(pat, file_name) {
                return true;
            }
            for comp in rel_path.components() {
                if let Component::Normal(part) = comp
                    && let Some(s) = part.to_str()
                    && wildcard_match(pat, s)
                {
                    return true;
                }
            }
        }
    }

    false
}

/// Checks whether `candidato.yaml` is explicitly listed in the account's
/// configured denylist (used by `career-hub doctor`).
pub fn is_candidato_blocked_in_config(configured_patterns: &[String]) -> bool {
    let target = Path::new("candidato.yaml");
    let posix = "candidato.yaml";
    for raw_pat in configured_patterns {
        let pat = raw_pat.trim();
        if !pat.is_empty()
            && (wildcard_match(pat, posix) || wildcard_match(pat, &path_to_posix(target)))
        {
            return true;
        }
    }
    false
}

fn path_to_posix(path: &Path) -> String {
    let mut parts = Vec::new();
    for comp in path.components() {
        if let Component::Normal(part) = comp {
            parts.push(part.to_string_lossy().into_owned());
        }
    }
    PathBuf::from(parts.join("/"))
        .to_string_lossy()
        .into_owned()
}

/// Case-insensitive glob matcher supporting `*` and `?`.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star_idx: Option<usize> = None;
    let mut match_idx: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}
