use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use walkdir::WalkDir;

use crate::config::{AccountConfig, Config};
use crate::db::{AccountDb, UpsertOutcome};
use crate::dossier::is_path_blocked;
use crate::models::{CreateJobRequest, JobStage};

#[derive(Debug, Clone)]
pub struct DiscoveredLegacyJob {
    pub external_key: String,
    pub dossier_rel_path: String,
    pub request: CreateJobRequest,
}

#[derive(Debug, Clone, Default)]
pub struct ImportSummary {
    pub dry_run: bool,
    pub discovered: usize,
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub entries: Vec<String>,
}

pub fn run_import_legacy(
    config: &Config,
    account_id: &str,
    from_dir: &Path,
    apply: bool,
) -> Result<ImportSummary> {
    let account = config
        .account(account_id)
        .with_context(|| format!("account '{account_id}' not found in config"))?;

    let discovered = discover_legacy_jobs(from_dir, account)?;
    let mut summary = ImportSummary {
        dry_run: !apply,
        discovered: discovered.len(),
        ..Default::default()
    };

    if !apply {
        for item in &discovered {
            summary.entries.push(format!(
                "[dry-run] {} | {} - {} ({})",
                item.external_key,
                item.request.company,
                item.request.title,
                item.request.stage.unwrap_or(JobStage::Triaged)
            ));
        }
        return Ok(summary);
    }

    let db = AccountDb::new(config.account_db_path(account_id), account_id.to_string())?;
    for item in &discovered {
        // emit_outbox = false so legacy imports never fire retroactive notifications.
        let (job, outcome) = db
            .upsert_job(&item.request, "import-legacy", false)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        match outcome {
            UpsertOutcome::Created => {
                summary.created += 1;
                summary
                    .entries
                    .push(format!("[created] {} ({})", item.external_key, job.id));
            }
            UpsertOutcome::Updated => {
                summary.updated += 1;
                summary
                    .entries
                    .push(format!("[updated] {} ({})", item.external_key, job.id));
            }
            UpsertOutcome::Unchanged => {
                summary.unchanged += 1;
                summary
                    .entries
                    .push(format!("[unchanged] {} ({})", item.external_key, job.id));
            }
        }
    }

    Ok(summary)
}

pub fn discover_legacy_jobs(
    from_dir: &Path,
    account: &AccountConfig,
) -> Result<Vec<DiscoveredLegacyJob>> {
    if !from_dir.is_dir() {
        bail!(
            "import source directory does not exist: {}",
            from_dir.display()
        );
    }
    let canonical_base = std::fs::canonicalize(from_dir)
        .with_context(|| format!("cannot canonicalize {}", from_dir.display()))?;
    let vagas_dir = canonical_base.join("vagas");
    if !vagas_dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut md_files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in WalkDir::new(&vagas_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| !e.eq_ignore_ascii_case("md"))
            .unwrap_or(true)
        {
            continue;
        }
        let Ok(canonical_file) = std::fs::canonicalize(path) else {
            continue;
        };
        if !canonical_file.starts_with(&canonical_base) {
            continue;
        }
        let Ok(rel_ref) = canonical_file.strip_prefix(&canonical_base) else {
            continue;
        };
        let rel = rel_ref.to_path_buf();
        if is_path_blocked(&rel, &account.blocked_files) {
            continue;
        }
        md_files.push((canonical_file, rel));
    }

    // Group files by parent directory: if a job directory contains a canonical
    // dossier file (`_dossie.md`, `dossie.md`, `dossier.md`), import only that
    // primary file for the directory so auxiliary files (letters, notes) are not
    // double-counted as separate jobs. Also track directories that already have
    // a main non-`*-descricao.md` job file so companion description files are
    // skipped unless they are the only markdown file in that directory.
    let mut dirs_with_dossier: BTreeSet<PathBuf> = BTreeSet::new();
    let mut dirs_with_main_md: BTreeSet<PathBuf> = BTreeSet::new();
    for (_, rel) in &md_files {
        let file_name_lower = rel
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(file_name_lower.as_str(), "readme.md" | "index.md") {
            continue;
        }
        if let Some(parent) = rel.parent() {
            if is_primary_dossier_filename(rel) {
                dirs_with_dossier.insert(parent.to_path_buf());
            }
            if !is_companion_descricao_filename(rel) {
                dirs_with_main_md.insert(parent.to_path_buf());
            }
        }
    }

    let mut selected: BTreeMap<String, (PathBuf, PathBuf)> = BTreeMap::new();
    for (abs, rel) in md_files {
        let parent = rel.parent().map(Path::to_path_buf).unwrap_or_default();
        if dirs_with_dossier.contains(&parent) && !is_primary_dossier_filename(&rel) {
            continue;
        }
        let file_name_lower = rel
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(file_name_lower.as_str(), "readme.md" | "index.md") {
            continue;
        }
        if is_companion_descricao_filename(&rel) && dirs_with_main_md.contains(&parent) {
            continue;
        }
        let key = rel.to_string_lossy().replace('\\', "/");
        selected.insert(key, (abs, rel));
    }

    let mut jobs = Vec::new();
    for (rel_posix, (abs_path, _)) in selected {
        let content = std::fs::read_to_string(&abs_path)
            .with_context(|| format!("failed to read {}", abs_path.display()))?;
        let parsed = parse_legacy_markdown(&rel_posix, &content);
        jobs.push(parsed);
    }

    Ok(jobs)
}

fn is_primary_dossier_filename(rel: &Path) -> bool {
    let name = rel
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "_dossie.md" | "dossie.md" | "dossier.md" | "_dossier.md"
    )
}

fn is_companion_descricao_filename(rel: &Path) -> bool {
    let name = rel
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    name.ends_with("-descricao.md")
}

fn parse_legacy_markdown(rel_posix: &str, content: &str) -> DiscoveredLegacyJob {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut heading: Option<String> = None;

    let lines: Vec<&str> = content.lines().collect();
    let mut idx = 0;

    // Parse optional YAML frontmatter (`--- ... ---`).
    if lines.first().map(|l| l.trim()) == Some("---") {
        idx = 1;
        while idx < lines.len() {
            let line = lines[idx].trim();
            if line == "---" {
                idx += 1;
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = trim_quotes(v.trim());
                if !val.is_empty() {
                    fields.insert(key, val);
                }
            }
            idx += 1;
        }
    }

    for line in &lines[idx..] {
        let trimmed = line.trim();
        if heading.is_none()
            && let Some(h) = trimmed.strip_prefix("# ")
        {
            let h = h.trim();
            if !h.is_empty() {
                heading = Some(h.to_string());
            }
            continue;
        }
        // Match `- **Key:** Value` or `**Key:** Value` or `Key: Value` metadata lines.
        let cleaned = trimmed
            .trim_start_matches('-')
            .trim_start_matches('*')
            .trim();
        if let Some((raw_k, raw_v)) = cleaned.split_once(':') {
            let k = raw_k.replace('*', "").trim().to_ascii_lowercase();
            let v = raw_v.trim_start_matches('*').trim();
            let v = trim_quotes(v);
            if !v.is_empty()
                && matches!(
                    k.as_str(),
                    "company"
                        | "empresa"
                        | "title"
                        | "role"
                        | "cargo"
                        | "stage"
                        | "estagio"
                        | "estágio"
                        | "status"
                        | "url"
                        | "source_url"
                        | "link"
                        | "location"
                        | "local"
                        | "compensation"
                        | "salario"
                        | "salário"
                        | "currency"
                        | "moeda"
                        | "work_model"
                        | "modelo"
                        | "score"
                )
            {
                fields.entry(k).or_insert(v);
            }
        }
    }

    let (fallback_company, fallback_title) =
        derive_from_heading_or_path(heading.as_deref(), rel_posix);

    let company = first_field(&fields, &["company", "empresa"]).unwrap_or(fallback_company);
    let title = first_field(&fields, &["title", "role", "cargo"]).unwrap_or(fallback_title);
    let stage = first_field(&fields, &["stage", "estagio", "estágio", "status"])
        .and_then(|s| JobStage::from_str(&s).ok())
        .unwrap_or(JobStage::Triaged);
    let source_url = first_field(&fields, &["source_url", "url", "link"]);
    let location = first_field(&fields, &["location", "local"]);
    let compensation = first_field(&fields, &["compensation", "salario", "salário"]);
    let currency = first_field(&fields, &["currency", "moeda"]);
    let work_model = first_field(&fields, &["work_model", "modelo"]);
    let score = first_field(&fields, &["score"]).and_then(|s| s.parse::<f64>().ok());

    let external_key = format!("legacy:{rel_posix}");
    let request = CreateJobRequest {
        external_key: Some(external_key.clone()),
        company,
        title,
        stage: Some(stage),
        stage_since: None,
        source_url,
        location,
        compensation,
        currency,
        work_model,
        score,
        dossier_path: Some(rel_posix.to_string()),
        notes: Some(format!("Imported from {rel_posix}")),
    };

    DiscoveredLegacyJob {
        external_key,
        dossier_rel_path: rel_posix.to_string(),
        request,
    }
}

fn first_field(fields: &BTreeMap<String, String>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = fields.get(*k) {
            return Some(v.clone());
        }
    }
    None
}

fn trim_quotes(s: &str) -> String {
    let trimmed = s.trim();
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn derive_from_heading_or_path(heading: Option<&str>, rel_posix: &str) -> (String, String) {
    let path_company = company_from_vagas_path(rel_posix);

    if let Some(h) = heading {
        let h = h.trim();
        if let Some((left, right)) = split_heading_dot_space(h) {
            return orient_company_and_title(left, right, path_company.as_deref(), false);
        }
        if let Some((left, right)) = split_heading_middot(h) {
            return orient_company_and_title(left, right, path_company.as_deref(), true);
        }
        if let Some(ref pc) = path_company {
            for sep in [" - ", " | "] {
                if let Some((left, right)) = h.split_once(sep) {
                    if matches_company(left, pc) {
                        return (left.trim().to_string(), right.trim().to_string());
                    }
                    if matches_company(right, pc) {
                        return (right.trim().to_string(), left.trim().to_string());
                    }
                }
            }
            return (pc.clone(), h.to_string());
        }
        if let Some((left, right)) = h.split_once(" - ") {
            return (left.trim().to_string(), right.trim().to_string());
        }
        if let Some((left, right)) = h.split_once(" | ") {
            return (left.trim().to_string(), right.trim().to_string());
        }
        return ("Unknown Company".to_string(), h.to_string());
    }

    let path = Path::new(rel_posix);
    let slug = if is_primary_dossier_filename(path) {
        path.parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("legacy-job")
    } else {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("legacy-job")
    };

    if let Some(company) = path_company {
        let lower_slug = slug.to_ascii_lowercase();
        let lower_company = company.to_ascii_lowercase();
        let role_slug = lower_slug
            .strip_prefix(&format!("{lower_company}-"))
            .or_else(|| lower_slug.strip_prefix(&format!("{lower_company}_")))
            .map(|rest| &slug[slug.len() - rest.len()..])
            .unwrap_or(slug);
        return (company, title_case_slug(role_slug));
    }

    if let Some((company, role)) = slug.split_once('-') {
        (title_case_slug(company), title_case_slug(role))
    } else {
        (title_case_slug(slug), "Role".to_string())
    }
}

fn split_heading_middot(h: &str) -> Option<(&str, &str)> {
    let mut parts = h
        .split('\u{00b7}')
        .map(str::trim)
        .filter(|part| !part.is_empty());
    let first = parts.next()?;
    let second = parts.next()?;
    Some((first, second))
}

fn split_heading_dot_space(h: &str) -> Option<(&str, &str)> {
    let (left, right) = h.split_once(". ")?;
    let left = left.trim();
    let right = right.trim();
    if left.is_empty() || right.is_empty() {
        return None;
    }
    let last_token = left
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        last_token.as_str(),
        "sr" | "jr" | "dr" | "mr" | "mrs" | "ms" | "st" | "no" | "vs" | "inc" | "ltd"
    ) {
        return None;
    }
    Some((left, right))
}

fn matches_company(candidate: &str, path_company: &str) -> bool {
    fn norm(s: &str) -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
    let c = norm(candidate);
    let p = norm(path_company);
    !c.is_empty() && !p.is_empty() && (c == p || c.starts_with(&p) || p.starts_with(&c))
}

fn orient_company_and_title(
    left: &str,
    right: &str,
    path_company: Option<&str>,
    prefer_right_company: bool,
) -> (String, String) {
    if let Some(pc) = path_company {
        if left.eq_ignore_ascii_case(pc) {
            return (left.to_string(), right.to_string());
        }
        if right.eq_ignore_ascii_case(pc) {
            return (right.to_string(), left.to_string());
        }
    }
    let left_is_role = looks_like_role_title(left);
    let right_is_role = looks_like_role_title(right);
    match (left_is_role, right_is_role) {
        (true, false) => (right.to_string(), left.to_string()),
        (false, true) => (left.to_string(), right.to_string()),
        _ if prefer_right_company => (right.to_string(), left.to_string()),
        _ => (left.to_string(), right.to_string()),
    }
}

fn looks_like_role_title(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .any(|tok| {
            let lower = tok.to_lowercase();
            matches!(
                lower.as_str(),
                "engineer"
                    | "developer"
                    | "dev"
                    | "architect"
                    | "manager"
                    | "lead"
                    | "staff"
                    | "senior"
                    | "sr"
                    | "junior"
                    | "jr"
                    | "principal"
                    | "director"
                    | "head"
                    | "ios"
                    | "android"
                    | "mobile"
                    | "backend"
                    | "frontend"
                    | "fullstack"
                    | "software"
                    | "swe"
                    | "sre"
                    | "devops"
                    | "data"
                    | "product"
                    | "designer"
                    | "analyst"
                    | "specialist"
                    | "engenheiro"
                    | "engenheira"
                    | "desenvolvedor"
                    | "desenvolvedora"
                    | "pleno"
                    | "sênior"
                    | "gerente"
                    | "analista"
                    | "arquiteto"
                    | "especialista"
                    | "tech"
            )
        })
}

fn company_from_vagas_path(rel_posix: &str) -> Option<String> {
    let parts: Vec<&str> = rel_posix.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }
    let start_idx = parts
        .iter()
        .position(|p| p.eq_ignore_ascii_case("vagas"))
        .map(|i| i + 1)
        .unwrap_or(0);
    // Exclude the filename itself (last segment).
    let dir_segments = &parts[start_idx..parts.len().saturating_sub(1)];
    for &seg in dir_segments {
        let trimmed = seg.trim();
        if trimmed.is_empty() || trimmed.starts_with('_') || is_location_folder(trimmed) {
            continue;
        }
        return Some(trimmed.to_string());
    }
    None
}

fn is_location_folder(name: &str) -> bool {
    let normalized = name.trim().to_lowercase();
    matches!(
        normalized.as_str(),
        "remoto"
            | "remote"
            | "hibrido"
            | "híbrido"
            | "hybrid"
            | "presencial"
            | "onsite"
            | "on-site"
            | "london"
            | "londres"
            | "berlin"
            | "berlim"
            | "paris"
            | "sao paulo"
            | "são paulo"
            | "sao-paulo"
            | "são-paulo"
            | "sp"
            | "osasco"
            | "barueri"
            | "curitiba"
            | "rio de janeiro"
            | "belo horizonte"
            | "florianopolis"
            | "florianópolis"
            | "porto alegre"
            | "campinas"
            | "lisbon"
            | "lisboa"
            | "porto"
            | "amsterdam"
            | "dublin"
            | "madrid"
            | "barcelona"
            | "munich"
            | "zurich"
            | "new york"
            | "nyc"
            | "san francisco"
            | "seattle"
            | "austin"
            | "toronto"
            | "brasil"
            | "brazil"
            | "usa"
            | "us"
            | "uk"
            | "eu"
            | "europe"
            | "europa"
            | "latam"
            | "global"
    )
}

fn title_case_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|p| !p.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_with_middot_and_dot_space_and_path_fallback() {
        let (company, title) =
            derive_from_heading_or_path(Some("Senior iOS · Brex"), "vagas/misc/role.md");
        assert_eq!(company, "Brex");
        assert_eq!(title, "Senior iOS");

        let (company, title) = derive_from_heading_or_path(
            Some("Senior iOS Engineer. Affirm"),
            "vagas/Affirm/Remoto/affirm-senior.md",
        );
        assert_eq!(company, "Affirm");
        assert_eq!(title, "Senior iOS Engineer");

        // Heading without separator falls back to company directory under vagas/ skipping _encerradas and locations.
        let (company, title) = derive_from_heading_or_path(
            Some("Senior iOS Engineer"),
            "vagas/_encerradas/SumUp/London/sumup-ios.md",
        );
        assert_eq!(company, "SumUp");
        assert_eq!(title, "Senior iOS Engineer");

        // Abbreviation "Sr. iOS Engineer" must not split on ". " and falls back to path company.
        let (company, title) = derive_from_heading_or_path(
            Some("Sr. iOS Engineer"),
            "vagas/Affirm/Remoto/affirm-senior.md",
        );
        assert_eq!(company, "Affirm");
        assert_eq!(title, "Sr. iOS Engineer");

        // No separator and no parent company directory falls back to Unknown Company.
        let (company, title) =
            derive_from_heading_or_path(Some("Staff Engineer"), "vagas/standalone.md");
        assert_eq!(company, "Unknown Company");
        assert_eq!(title, "Staff Engineer");
    }
}
