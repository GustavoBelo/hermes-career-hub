use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::error::{AppError, AppResult};

pub const DEFAULT_MAX_PDF_BYTES: usize = 10 * 1024 * 1024;
pub const DEFAULT_PDFTOTEXT_TIMEOUT: Duration = Duration::from_secs(5);
const PDF_RENDER_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy)]
pub struct TemplateWeights {
    pub parseability: f64,
    pub structure: f64,
    pub contact: f64,
    pub keywords: f64,
    pub requirements: f64,
    pub content_quality: f64,
    pub language_consistency: f64,
}

impl TemplateWeights {
    pub fn for_template(template: &str) -> Self {
        match template.trim().to_ascii_lowercase().as_str() {
            "software-engineering" | "engineering" | "ti" => Self {
                parseability: 20.0,
                structure: 10.0,
                contact: 5.0,
                keywords: 30.0,
                requirements: 15.0,
                content_quality: 10.0,
                language_consistency: 10.0,
            },
            "marketing" => Self {
                parseability: 20.0,
                structure: 10.0,
                contact: 5.0,
                keywords: 25.0,
                requirements: 15.0,
                content_quality: 15.0,
                language_consistency: 10.0,
            },
            _ => Self {
                parseability: 20.0,
                structure: 10.0,
                contact: 5.0,
                keywords: 25.0,
                requirements: 15.0,
                content_quality: 15.0,
                language_consistency: 10.0,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfExtraction {
    pub text: String,
    pub page_count: usize,
    pub char_count: usize,
    pub printable_ratio: f64,
    pub multi_column_lines: usize,
    pub source_format: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DimensionScore {
    pub score: f64,
    pub weight: f64,
    pub weighted_points: f64,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtsFinding {
    pub code: String,
    pub severity: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtsAnalysisResult {
    pub mode: String,
    pub template: String,
    pub overall_score: f64,
    pub detected_resume_language: String,
    pub detected_job_language: Option<String>,
    pub page_count: usize,
    pub word_count: usize,
    pub dimensions: BTreeMap<String, DimensionScore>,
    pub matched_keywords: Vec<String>,
    pub missing_keywords: Vec<String>,
    pub detected_sections: Vec<String>,
    pub missing_sections: Vec<String>,
    pub blockers: Vec<AtsFinding>,
    pub advisories: Vec<AtsFinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailReport {
    pub passed: bool,
    pub invented_skills: Vec<String>,
    pub base_bullet_count: usize,
    pub proposed_bullet_count: usize,
    pub removed_bullets: usize,
    pub warnings: Vec<String>,
}

/// Extracts layout-preserved text from a PDF via a short-lived `pdftotext -layout`
/// subprocess guarded by both a byte limit and a hard timeout.
pub async fn extract_pdf_text(
    pdf_bytes: &[u8],
    max_bytes: usize,
    timeout: Duration,
) -> AppResult<PdfExtraction> {
    extract_pdf_text_with_bin("pdftotext", pdf_bytes, max_bytes, timeout).await
}

pub async fn extract_pdf_text_with_bin(
    pdftotext_bin: &str,
    pdf_bytes: &[u8],
    max_bytes: usize,
    timeout: Duration,
) -> AppResult<PdfExtraction> {
    if pdf_bytes.is_empty() {
        return Err(AppError::BadRequest("PDF payload is empty".to_string()));
    }
    if pdf_bytes.len() > max_bytes {
        return Err(AppError::BadRequest(format!(
            "PDF exceeds maximum allowed size of {} bytes",
            max_bytes
        )));
    }
    let tmp = write_temp_pdf(pdf_bytes)?;

    let mut cmd = Command::new(pdftotext_bin);
    cmd.arg("-layout")
        .arg(tmp.path())
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = cmd
        .spawn()
        .map_err(|e| AppError::Internal(format!("failed to spawn '{pdftotext_bin}': {e}")))?;

    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| {
            AppError::BadRequest(format!(
                "pdftotext timed out after {} ms",
                timeout.as_millis()
            ))
        })?
        .map_err(|e| AppError::Internal(format!("pdftotext failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::BadRequest(format!(
            "pdftotext could not parse PDF: {}",
            stderr.trim()
        )));
    }

    let raw_text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok(build_extraction_metrics(&raw_text, "pdf"))
}

fn write_temp_pdf(pdf_bytes: &[u8]) -> AppResult<tempfile::NamedTempFile> {
    if !pdf_bytes.starts_with(b"%PDF-") {
        return Err(AppError::BadRequest(
            "invalid PDF file: missing %PDF- header".to_string(),
        ));
    }

    let mut tmp = tempfile::Builder::new()
        .prefix("career-hub-ats-")
        .suffix(".pdf")
        .tempfile()
        .map_err(|e| AppError::Internal(format!("failed to create temp PDF file: {e}")))?;
    tmp.write_all(pdf_bytes)
        .map_err(|e| AppError::Internal(format!("failed to write temp PDF file: {e}")))?;
    tmp.flush()
        .map_err(|e| AppError::Internal(format!("failed to flush temp PDF file: {e}")))?;

    Ok(tmp)
}

/// Renders one page as PNG, or `None` past the last one. Uses `pdftoppm`, from the same poppler
/// package as `pdftotext`: a phone shows only the first page of an embedded PDF, and an installed PWA
/// has no way back from one opened by itself.
pub async fn render_pdf_page(pdf_bytes: &[u8], page: u32) -> AppResult<Option<Vec<u8>>> {
    let tmp = write_temp_pdf(pdf_bytes)?;
    let page = page.to_string();
    let render = Command::new("pdftoppm")
        .args(["-png", "-r", "130", "-f", &page, "-l", &page])
        .arg(tmp.path())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(PDF_RENDER_TIMEOUT, render)
        .await
        .map_err(|_| AppError::Internal("pdftoppm timed out".to_string()))?
        .map_err(|e| AppError::Internal(format!("failed to run pdftoppm: {e}")))?;
    match output.status.code() {
        Some(0) if !output.stdout.is_empty() => Ok(Some(output.stdout)),
        // Poppler's exit code for a page range outside the document.
        Some(99) => Ok(None),
        _ => Err(AppError::Internal(format!(
            "pdftoppm could not render the page: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

pub fn build_extraction_metrics(raw_text: &str, source_format: &str) -> PdfExtraction {
    let raw_pages: Vec<&str> = raw_text.split('\u{000c}').collect();
    let non_empty_pages = raw_pages.iter().filter(|p| !p.trim().is_empty()).count();
    let page_count = non_empty_pages.max(1);

    let total_chars = raw_text.chars().count();
    let printable_chars = raw_text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\r' || *c == '\t' || *c == '\u{000c}')
        .count();
    let printable_ratio = if total_chars == 0 {
        0.0
    } else {
        printable_chars as f64 / total_chars as f64
    };

    let multi_column_lines = raw_text
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed.len() >= 20 && trimmed.contains("      ")
        })
        .count();

    let clean_text = raw_text.replace('\u{000c}', "\n");
    PdfExtraction {
        char_count: clean_text.trim().chars().count(),
        text: clean_text,
        page_count,
        printable_ratio,
        multi_column_lines,
        source_format: source_format.to_string(),
    }
}

/// Deterministic clean-room ATS evaluator (no LLM).
/// Runs 7-dimension job-targeted scoring when `job_description` is provided,
/// or 5-dimension general resume scoring otherwise.
pub fn analyze_resume(
    extraction: &PdfExtraction,
    job_description: Option<&str>,
    template: &str,
) -> AtsAnalysisResult {
    let weights = TemplateWeights::for_template(template);
    let resume_text = extraction.text.as_str();
    let resume_norm = normalize_ascii_lower(resume_text);
    let resume_tokens = extract_meaningful_tokens(&resume_norm);
    let resume_phrases = extract_known_phrases(&resume_norm);
    let word_count = resume_text.split_whitespace().count();

    let mut blockers = Vec::new();
    let mut advisories = Vec::new();

    // 1. Parseability
    let (parse_score, parse_summary) =
        score_parseability(extraction, &mut blockers, &mut advisories);

    // 2. Structure (bilingual EN + PT-BR sections)
    let (struct_score, detected_sections, missing_sections, struct_summary) =
        score_structure(resume_text, &mut advisories);

    // 3. Contact information
    let (contact_score, contact_summary) =
        score_contact(resume_text, &mut blockers, &mut advisories);

    // 4. Content quality (bullets, metrics, action verbs, length)
    let (quality_score, quality_summary) =
        score_content_quality(resume_text, word_count, &mut advisories);

    // 5. Language consistency
    let detected_resume_language = detect_language(&resume_norm);
    let jd_clean = job_description.map(str::trim).filter(|s| !s.is_empty());
    let detected_job_language = jd_clean.map(|jd| detect_language(&normalize_ascii_lower(jd)));
    let (lang_score, lang_summary) = score_language_consistency(
        &detected_resume_language,
        detected_job_language.as_deref(),
        resume_text,
        &mut advisories,
    );

    let mut dimensions = BTreeMap::new();
    let mut matched_keywords = Vec::new();
    let mut missing_keywords = Vec::new();
    let mode;
    let overall_score;

    if let Some(jd) = jd_clean {
        mode = "job_targeted".to_string();
        let jd_norm = normalize_ascii_lower(jd);

        let (kw_score, matched, missing, kw_summary) = score_keywords(
            &resume_tokens,
            &resume_phrases,
            &jd_norm,
            template,
            &mut advisories,
        );
        matched_keywords = matched;
        missing_keywords = missing;

        let (req_score, req_summary) = score_requirements(
            &resume_norm,
            &resume_tokens,
            &resume_phrases,
            jd,
            &jd_norm,
            &mut blockers,
            &mut advisories,
        );

        let entries = [
            (
                "parseability",
                parse_score,
                weights.parseability,
                parse_summary,
            ),
            ("structure", struct_score, weights.structure, struct_summary),
            ("contact", contact_score, weights.contact, contact_summary),
            ("keywords", kw_score, weights.keywords, kw_summary),
            ("requirements", req_score, weights.requirements, req_summary),
            (
                "content_quality",
                quality_score,
                weights.content_quality,
                quality_summary,
            ),
            (
                "language_consistency",
                lang_score,
                weights.language_consistency,
                lang_summary,
            ),
        ];

        let total_weight: f64 = entries.iter().map(|e| e.2).sum();
        let mut weighted_sum = 0.0;
        for (name, score, w, summary) in entries {
            let pts = round2((score * w) / total_weight);
            weighted_sum += pts;
            dimensions.insert(
                name.to_string(),
                DimensionScore {
                    score: round2(score),
                    weight: w,
                    weighted_points: pts,
                    summary,
                },
            );
        }
        overall_score = round2(weighted_sum.clamp(0.0, 100.0));
    } else {
        mode = "general".to_string();
        let entries = [
            (
                "parseability",
                parse_score,
                weights.parseability,
                parse_summary,
            ),
            ("structure", struct_score, weights.structure, struct_summary),
            ("contact", contact_score, weights.contact, contact_summary),
            (
                "content_quality",
                quality_score,
                weights.content_quality,
                quality_summary,
            ),
            (
                "language_consistency",
                lang_score,
                weights.language_consistency,
                lang_summary,
            ),
        ];
        let total_weight: f64 = entries.iter().map(|e| e.2).sum();
        let mut weighted_sum = 0.0;
        for (name, score, w, summary) in entries {
            let norm_w = round2((w / total_weight) * 100.0);
            let pts = round2((score * w) / total_weight);
            weighted_sum += pts;
            dimensions.insert(
                name.to_string(),
                DimensionScore {
                    score: round2(score),
                    weight: norm_w,
                    weighted_points: pts,
                    summary,
                },
            );
        }
        overall_score = round2(weighted_sum.clamp(0.0, 100.0));
    }

    AtsAnalysisResult {
        mode,
        template: template.to_string(),
        overall_score,
        detected_resume_language,
        detected_job_language,
        page_count: extraction.page_count,
        word_count,
        dimensions,
        matched_keywords,
        missing_keywords,
        detected_sections,
        missing_sections,
        blockers,
        advisories,
    }
}

/// Deterministic anti-hallucination guardrail verifying that an agent rewrite
/// neither invents skills absent from the base resume nor silently drops bullets.
pub fn validate_rewrite_guardrail(
    base_resume_text: &str,
    proposed_resume_text: &str,
) -> GuardrailReport {
    let base_norm = normalize_ascii_lower(base_resume_text);
    let prop_norm = normalize_ascii_lower(proposed_resume_text);

    let base_skills = extract_domain_skills(&base_norm);
    let prop_skills = extract_domain_skills(&prop_norm);

    let invented_skills: Vec<String> = prop_skills.difference(&base_skills).cloned().collect();

    let base_bullet_count = count_bullets(base_resume_text);
    let proposed_bullet_count = count_bullets(proposed_resume_text);
    let removed_bullets = base_bullet_count.saturating_sub(proposed_bullet_count);

    let mut warnings = Vec::new();
    if !invented_skills.is_empty() {
        warnings.push(format!(
            "Proposed rewrite introduces {} skill(s) not present in base resume: {}",
            invented_skills.len(),
            invented_skills.join(", ")
        ));
    }
    if removed_bullets > 0 {
        warnings.push(format!(
            "Proposed rewrite removes {removed_bullets} bullet point(s) ({base_bullet_count} -> {proposed_bullet_count})"
        ));
    }

    let passed = invented_skills.is_empty() && removed_bullets == 0;
    GuardrailReport {
        passed,
        invented_skills,
        base_bullet_count,
        proposed_bullet_count,
        removed_bullets,
        warnings,
    }
}

fn score_parseability(
    ex: &PdfExtraction,
    blockers: &mut Vec<AtsFinding>,
    advisories: &mut Vec<AtsFinding>,
) -> (f64, String) {
    if ex.char_count < 80 {
        blockers.push(AtsFinding {
            code: "unparseable_text".to_string(),
            severity: "critical".to_string(),
            message:
                "Resume contains almost no selectable text (likely scanned image or empty PDF)."
                    .to_string(),
        });
        return (
            0.0,
            format!(
                "Critical: only {} selectable characters extracted",
                ex.char_count
            ),
        );
    }

    let mut score: f64 = 100.0;
    if ex.printable_ratio < 0.95 {
        score -= 30.0;
        advisories.push(AtsFinding {
            code: "garbled_encoding".to_string(),
            severity: "warning".to_string(),
            message: "Non-printable or garbled characters detected in extracted text.".to_string(),
        });
    }
    if ex.page_count > 3 {
        score -= 15.0;
        advisories.push(AtsFinding {
            code: "long_page_count".to_string(),
            severity: "info".to_string(),
            message: format!(
                "Resume spans {} pages; 1-2 pages is preferred for ATS readability.",
                ex.page_count
            ),
        });
    }
    if ex.multi_column_lines >= 12 {
        score -= 15.0;
        advisories.push(AtsFinding {
            code: "multi_column_layout".to_string(),
            severity: "warning".to_string(),
            message: "Wide horizontal column gaps detected; single-column layouts parse more reliably in ATS."
                .to_string(),
        });
    }

    let final_score = score.clamp(0.0, 100.0);
    (
        final_score,
        format!(
            "{} chars across {} page(s), {:.0}% printable",
            ex.char_count,
            ex.page_count,
            ex.printable_ratio * 100.0
        ),
    )
}

fn score_structure(
    resume_text: &str,
    advisories: &mut Vec<AtsFinding>,
) -> (f64, Vec<String>, Vec<String>, String) {
    let section_patterns: &[(&str, &[&str], bool)] = &[
        (
            "summary",
            &[
                "summary",
                "profile",
                "about",
                "objective",
                "resumo",
                "perfil",
                "objetivo",
                "sobre",
            ],
            false,
        ),
        (
            "experience",
            &[
                "experience",
                "work experience",
                "professional experience",
                "employment",
                "experiencia",
                "experiencia profissional",
                "historico profissional",
            ],
            true,
        ),
        (
            "skills",
            &[
                "skills",
                "technical skills",
                "core competencies",
                "technologies",
                "habilidades",
                "competencias",
                "tecnologias",
            ],
            true,
        ),
        (
            "education",
            &[
                "education",
                "academic",
                "formacao",
                "formacao academica",
                "educacao",
            ],
            true,
        ),
        ("projects", &["projects", "projetos", "portfolio"], false),
        (
            "certifications",
            &["certifications", "certificates", "certificacoes", "cursos"],
            false,
        ),
    ];

    let lines_norm: Vec<String> = resume_text
        .lines()
        .map(|l| normalize_ascii_lower(l.trim()))
        .filter(|l| !l.is_empty())
        .collect();

    let mut detected = Vec::new();
    let mut missing = Vec::new();
    let mut core_found = 0usize;
    let mut bonus_found = 0usize;

    for (sec_name, aliases, is_core) in section_patterns {
        let present = lines_norm.iter().any(|line| {
            let clean = line.trim_matches(|c: char| !c.is_alphanumeric() && !c.is_whitespace());
            let clean = clean.trim();
            if clean.len() > 48 {
                return false;
            }
            aliases
                .iter()
                .any(|a| clean == *a || clean.starts_with(&format!("{a}:")))
        });
        if present {
            detected.push((*sec_name).to_string());
            if *is_core {
                core_found += 1;
            } else {
                bonus_found += 1;
            }
        } else if *is_core {
            missing.push((*sec_name).to_string());
        }
    }

    if !missing.is_empty() {
        advisories.push(AtsFinding {
            code: "missing_sections".to_string(),
            severity: "warning".to_string(),
            message: format!("Missing standard resume section(s): {}", missing.join(", ")),
        });
    }

    let core_score = (core_found as f64 / 3.0) * 75.0;
    let bonus_score = (bonus_found.min(2) as f64 / 2.0) * 25.0;
    let total = (core_score + bonus_score).clamp(0.0, 100.0);
    let summary = format!(
        "Detected {}/{} tracked sections",
        detected.len(),
        section_patterns.len()
    );
    (total, detected, missing, summary)
}

fn score_contact(
    resume_text: &str,
    blockers: &mut Vec<AtsFinding>,
    advisories: &mut Vec<AtsFinding>,
) -> (f64, String) {
    let has_email = resume_text.split_whitespace().any(|tok| {
        let t = tok.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | ',' | ';' | '|'));
        if let Some((local, domain)) = t.split_once('@') {
            !local.is_empty() && domain.contains('.') && !domain.ends_with('.')
        } else {
            false
        }
    });

    let has_phone = resume_text.lines().any(|line| {
        let mut run = 0usize;
        let mut max_run = 0usize;
        for ch in line.chars() {
            if ch.is_ascii_digit() {
                run += 1;
                max_run = max_run.max(run);
            } else if matches!(ch, ' ' | '-' | '(' | ')' | '+' | '.') {
                continue;
            } else {
                run = 0;
            }
        }
        (8..=15).contains(&max_run)
    });

    let lower = resume_text.to_ascii_lowercase();
    let has_profile_url = lower.contains("linkedin.com")
        || lower.contains("github.com")
        || lower.contains("https://")
        || lower.contains("http://");

    if !has_email && !has_phone {
        blockers.push(AtsFinding {
            code: "missing_contact_info".to_string(),
            severity: "critical".to_string(),
            message: "No email address or phone number found in resume.".to_string(),
        });
        return (0.0, "Missing email and phone contact details".to_string());
    }

    let mut score: f64 = 0.0;
    if has_email {
        score += 50.0;
    } else {
        advisories.push(AtsFinding {
            code: "missing_email".to_string(),
            severity: "warning".to_string(),
            message: "No email address detected.".to_string(),
        });
    }
    if has_phone {
        score += 25.0;
    }
    if has_profile_url {
        score += 25.0;
    } else {
        advisories.push(AtsFinding {
            code: "missing_profile_url".to_string(),
            severity: "info".to_string(),
            message: "Consider adding a LinkedIn, GitHub, or portfolio URL.".to_string(),
        });
    }

    (
        score.clamp(0.0, 100.0),
        format!(
            "email={}, phone={}, profile_url={}",
            has_email, has_phone, has_profile_url
        ),
    )
}

fn score_keywords(
    resume_tokens: &BTreeSet<String>,
    resume_phrases: &BTreeSet<String>,
    jd_norm: &str,
    template: &str,
    advisories: &mut Vec<AtsFinding>,
) -> (f64, Vec<String>, Vec<String>, String) {
    let jd_phrases = extract_known_phrases(jd_norm);
    let jd_freq = token_frequencies(jd_norm);
    let domain_vocab = domain_vocabulary_for_template(template);

    let mut targets: BTreeSet<String> = BTreeSet::new();
    for p in &jd_phrases {
        targets.insert(p.clone());
    }
    for (tok, count) in &jd_freq {
        if domain_vocab.contains(tok.as_str()) || *count >= 2 {
            targets.insert(tok.clone());
        }
    }
    // Fall back to top salient tokens for short job descriptions.
    if targets.is_empty() {
        let mut sorted: Vec<(&String, &usize)> = jd_freq.iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (tok, _) in sorted.into_iter().take(15) {
            targets.insert(tok.clone());
        }
    }

    let mut matched = Vec::new();
    let mut missing = Vec::new();
    for kw in &targets {
        let hit = resume_phrases.contains(kw)
            || resume_tokens.contains(kw)
            || resume_tokens.iter().any(|rt| stems_match(rt, kw));
        if hit {
            matched.push(kw.clone());
        } else {
            missing.push(kw.clone());
        }
    }

    let score = if targets.is_empty() {
        100.0
    } else {
        (matched.len() as f64 / targets.len() as f64) * 100.0
    };

    if !missing.is_empty() && score < 70.0 {
        let sample: Vec<&str> = missing.iter().take(8).map(String::as_str).collect();
        advisories.push(AtsFinding {
            code: "missing_keywords".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "Key job description terms not found in resume: {}",
                sample.join(", ")
            ),
        });
    }

    let summary = format!(
        "{}/{} target job keywords matched",
        matched.len(),
        targets.len()
    );
    (score.clamp(0.0, 100.0), matched, missing, summary)
}

fn score_requirements(
    resume_norm: &str,
    resume_tokens: &BTreeSet<String>,
    resume_phrases: &BTreeSet<String>,
    jd_raw: &str,
    jd_norm: &str,
    blockers: &mut Vec<AtsFinding>,
    advisories: &mut Vec<AtsFinding>,
) -> (f64, String) {
    let mut mandatory_terms: BTreeSet<String> = BTreeSet::new();
    let mut in_required_section = false;

    for line in jd_raw.lines() {
        let norm_line = normalize_ascii_lower(line);
        if norm_line.contains("nice to have")
            || norm_line.contains("diferencial")
            || norm_line.contains("desejavel")
            || norm_line.contains("preferred")
        {
            in_required_section = false;
            continue;
        }
        let line_is_required = norm_line.contains("required")
            || norm_line.contains("must have")
            || norm_line.contains("mandatory")
            || norm_line.contains("obrigatorio")
            || norm_line.contains("requisitos");
        if line_is_required {
            in_required_section = true;
        }
        if in_required_section || line_is_required {
            for skill in extract_domain_skills(&norm_line) {
                mandatory_terms.insert(skill);
            }
        }
    }

    let mut score: f64 = 100.0;
    let mut missing_mandatory = Vec::new();
    if !mandatory_terms.is_empty() {
        let mut hits = 0usize;
        for term in &mandatory_terms {
            let found = resume_phrases.contains(term)
                || resume_tokens.contains(term)
                || resume_norm.contains(term.as_str());
            if found {
                hits += 1;
            } else {
                missing_mandatory.push(term.clone());
            }
        }
        score = (hits as f64 / mandatory_terms.len() as f64) * 100.0;
        if !missing_mandatory.is_empty() {
            blockers.push(AtsFinding {
                code: "missing_mandatory_requirement".to_string(),
                severity: "critical".to_string(),
                message: format!(
                    "Missing required job skill(s): {}",
                    missing_mandatory.join(", ")
                ),
            });
        }
    }

    // Check seniority alignment when explicitly stated in JD.
    let seniority_levels: &[(&str, &[&str])] = &[
        ("staff_principal", &["staff", "principal", "distinguished"]),
        ("senior", &["senior", "sr", "lead", "tech lead", "lider"]),
        ("mid", &["pleno", "mid-level", "mid level"]),
        ("junior", &["junior", "jr", "entry-level", "estagio"]),
    ];
    let jd_seniority = seniority_levels
        .iter()
        .find(|(_, kws)| kws.iter().any(|k| contains_whole_phrase(jd_norm, k)))
        .map(|(lvl, _)| *lvl);
    let resume_seniority = seniority_levels
        .iter()
        .find(|(_, kws)| kws.iter().any(|k| contains_whole_phrase(resume_norm, k)))
        .map(|(lvl, _)| *lvl);

    if let Some(req_lvl) = jd_seniority
        && resume_seniority != Some(req_lvl)
        && !(req_lvl == "senior" && resume_seniority == Some("staff_principal"))
    {
        score = (score - 15.0).max(0.0);
        advisories.push(AtsFinding {
            code: "seniority_signal".to_string(),
            severity: "info".to_string(),
            message: format!(
                "Job targets '{req_lvl}' seniority; make matching scope and leadership impact explicit."
            ),
        });
    }

    let summary = if mandatory_terms.is_empty() {
        "No explicit mandatory skill list parsed from job description".to_string()
    } else {
        format!(
            "{}/{} mandatory requirement(s) satisfied",
            mandatory_terms.len() - missing_mandatory.len(),
            mandatory_terms.len()
        )
    };
    (score.clamp(0.0, 100.0), summary)
}

fn score_content_quality(
    resume_text: &str,
    word_count: usize,
    advisories: &mut Vec<AtsFinding>,
) -> (f64, String) {
    let bullet_count = count_bullets(resume_text);
    let metric_count = resume_text
        .split_whitespace()
        .filter(|tok| {
            tok.contains('%')
                || tok.starts_with('$')
                || tok.starts_with("R$")
                || tok.starts_with("US$")
                || (tok.chars().any(|c| c.is_ascii_digit())
                    && (tok.ends_with('x')
                        || tok.ends_with('+')
                        || tok.ends_with('k')
                        || tok.ends_with('M')))
        })
        .count();

    let norm = normalize_ascii_lower(resume_text);
    let action_verbs = [
        "built",
        "designed",
        "led",
        "implemented",
        "reduced",
        "increased",
        "improved",
        "architected",
        "launched",
        "delivered",
        "optimized",
        "scaled",
        "managed",
        "automated",
        "migrated",
        "developed",
        "created",
        "drove",
        "grew",
        "desenvolvi",
        "liderei",
        "implementei",
        "reduzi",
        "aumentei",
        "otimizei",
        "criei",
        "estruturei",
        "lancei",
        "gerenciei",
        "entreguei",
        "automatizei",
    ];
    let verb_hits = action_verbs
        .iter()
        .filter(|v| contains_whole_phrase(&norm, v))
        .count();

    let mut score: f64 = 0.0;
    score += ((bullet_count.min(10) as f64) / 10.0) * 35.0;
    score += ((metric_count.min(5) as f64) / 5.0) * 35.0;
    score += ((verb_hits.min(6) as f64) / 6.0) * 20.0;
    if (200..=1400).contains(&word_count) {
        score += 10.0;
    } else {
        advisories.push(AtsFinding {
            code: "word_count_range".to_string(),
            severity: "info".to_string(),
            message: format!(
                "Resume has {word_count} words; concise resumes typically fall between 200 and 1200 words."
            ),
        });
    }

    if metric_count < 2 {
        advisories.push(AtsFinding {
            code: "low_quantified_impact".to_string(),
            severity: "warning".to_string(),
            message:
                "Few quantified metrics (%, $, R$, 2x, 10k+) detected; add measurable outcomes."
                    .to_string(),
        });
    }
    if bullet_count < 3 {
        advisories.push(AtsFinding {
            code: "few_bullets".to_string(),
            severity: "info".to_string(),
            message: "Use concise bullet points under experience entries for fast ATS and recruiter scanning."
                .to_string(),
        });
    }

    (
        score.clamp(0.0, 100.0),
        format!(
            "{bullet_count} bullets, {metric_count} quantified metrics, {verb_hits} action verbs"
        ),
    )
}

fn score_language_consistency(
    resume_lang: &str,
    jd_lang: Option<&str>,
    resume_text: &str,
    advisories: &mut Vec<AtsFinding>,
) -> (f64, String) {
    let mut score: f64 = 100.0;
    if resume_lang == "mixed" {
        score -= 25.0;
        advisories.push(AtsFinding {
            code: "mixed_resume_language".to_string(),
            severity: "warning".to_string(),
            message: "Resume mixes English and Portuguese prose; keep one consistent language."
                .to_string(),
        });
    }
    if let Some(target) = jd_lang
        && target != "unknown"
        && resume_lang != "unknown"
        && target != resume_lang
        && resume_lang != "mixed"
    {
        score -= 40.0;
        advisories.push(AtsFinding {
            code: "language_mismatch".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "Resume language ({resume_lang}) does not match job description language ({target})."
            ),
        });
    }

    let has_year_dates = resume_text
        .split(|c: char| !c.is_ascii_digit())
        .any(|chunk| chunk.len() == 4 && (chunk.starts_with("20") || chunk.starts_with("19")));
    if !has_year_dates {
        score -= 15.0;
        advisories.push(AtsFinding {
            code: "missing_dates".to_string(),
            severity: "info".to_string(),
            message: "No employment or education years (YYYY) detected.".to_string(),
        });
    }

    let summary = match jd_lang {
        Some(j) => format!("resume={resume_lang}, job={j}, dates={has_year_dates}"),
        None => format!("resume={resume_lang}, dates={has_year_dates}"),
    };
    (score.clamp(0.0, 100.0), summary)
}

fn detect_language(norm_text: &str) -> String {
    let en_markers = [
        "the",
        "and",
        "with",
        "experience",
        "skills",
        "education",
        "developed",
        "years",
        "team",
        "responsible",
        "building",
    ];
    let pt_markers = [
        "com",
        "para",
        "experiencia",
        "habilidades",
        "formacao",
        "desenvolvimento",
        "anos",
        "equipe",
        "projetos",
        "resultados",
        "gestao",
        "atuacao",
    ];
    let en_hits = en_markers
        .iter()
        .filter(|w| contains_whole_phrase(norm_text, w))
        .count();
    let pt_hits = pt_markers
        .iter()
        .filter(|w| contains_whole_phrase(norm_text, w))
        .count();

    if en_hits == 0 && pt_hits == 0 {
        return "unknown".to_string();
    }
    if en_hits >= 3 && pt_hits >= 3 && (en_hits as isize - pt_hits as isize).abs() <= 2 {
        return "mixed".to_string();
    }
    if pt_hits > en_hits {
        "pt-br".to_string()
    } else {
        "en".to_string()
    }
}

fn count_bullets(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let t = line.trim_start();
            t.starts_with("- ")
                || t.starts_with("* ")
                || t.starts_with("• ")
                || t.starts_with("▪ ")
                || t.starts_with("– ")
                || t.starts_with("· ")
        })
        .count()
}

fn normalize_ascii_lower(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'É' | 'È' | 'Ê' | 'Ë' | 'é' | 'è' | 'ê' | 'ë' => 'e',
            'Í' | 'Ì' | 'Î' | 'Ï' | 'í' | 'ì' | 'î' | 'ï' => 'i',
            'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' | 'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'Ú' | 'Ù' | 'Û' | 'Ü' | 'ú' | 'ù' | 'û' | 'ü' => 'u',
            'Ç' | 'ç' => 'c',
            'Ñ' | 'ñ' => 'n',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

fn extract_meaningful_tokens(norm_text: &str) -> BTreeSet<String> {
    token_frequencies(norm_text).into_keys().collect()
}

fn token_frequencies(norm_text: &str) -> HashMap<String, usize> {
    let mut freq = HashMap::new();
    for raw in
        norm_text.split(|c: char| !c.is_ascii_alphanumeric() && c != '+' && c != '#' && c != '.')
    {
        let tok = raw.trim_matches('.');
        if tok.len() < 2 || is_stopword(tok) || tok.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        *freq.entry(tok.to_string()).or_insert(0) += 1;
    }
    freq
}

const KNOWN_PHRASES: &[&str] = &[
    "ci/cd",
    "node.js",
    "next.js",
    "react native",
    "machine learning",
    "deep learning",
    "system design",
    "distributed systems",
    "rest api",
    "google ads",
    "meta ads",
    "paid media",
    "go-to-market",
    "content marketing",
    "product marketing",
    "email marketing",
    "lead generation",
    "conversion rate",
    "brand strategy",
    "social media",
    "google analytics",
    "power bi",
    "data analysis",
    "spring boot",
    "ruby on rails",
    "github actions",
];

const TECH_VOCAB: &[&str] = &[
    "rust",
    "python",
    "typescript",
    "javascript",
    "java",
    "kotlin",
    "go",
    "golang",
    "c++",
    "c#",
    "ruby",
    "php",
    "swift",
    "sql",
    "postgresql",
    "postgres",
    "mysql",
    "sqlite",
    "redis",
    "mongodb",
    "kafka",
    "rabbitmq",
    "docker",
    "kubernetes",
    "k8s",
    "terraform",
    "aws",
    "gcp",
    "azure",
    "linux",
    "git",
    "graphql",
    "grpc",
    "http",
    "webrtc",
    "react",
    "vue",
    "angular",
    "tailwind",
    "vite",
    "axum",
    "tokio",
    "fastapi",
    "django",
    "flask",
    "microservices",
    "observability",
    "prometheus",
    "grafana",
    "opentelemetry",
    "security",
    "oauth",
    "jwt",
    "testing",
    "pytest",
];

const MARKETING_VOCAB: &[&str] = &[
    "seo",
    "sem",
    "crm",
    "hubspot",
    "salesforce",
    "rdstation",
    "copywriting",
    "branding",
    "growth",
    "funnel",
    "funil",
    "analytics",
    "ga4",
    "kpi",
    "roi",
    "roas",
    "cac",
    "ltv",
    "campaigns",
    "campanhas",
    "midia",
    "conteudo",
    "inbound",
    "outbound",
    "social",
    "figma",
    "canva",
    "notion",
    "attribution",
    "retention",
    "acquisition",
    "aquisicao",
    "retencao",
    "segmentation",
    "segmentacao",
    "performance",
    "editorial",
    "lancamento",
];

fn extract_known_phrases(norm_text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for phrase in KNOWN_PHRASES {
        if contains_whole_phrase(norm_text, phrase) {
            found.insert((*phrase).to_string());
        }
    }
    found
}

fn extract_domain_skills(norm_text: &str) -> BTreeSet<String> {
    let mut skills = extract_known_phrases(norm_text);
    let tokens = extract_meaningful_tokens(norm_text);
    for &kw in TECH_VOCAB.iter().chain(MARKETING_VOCAB.iter()) {
        if tokens.contains(kw) || contains_whole_phrase(norm_text, kw) {
            skills.insert(kw.to_string());
        }
    }
    skills
}

fn domain_vocabulary_for_template(template: &str) -> BTreeSet<&'static str> {
    let mut set = BTreeSet::new();
    match template.trim().to_ascii_lowercase().as_str() {
        "marketing" => {
            for &w in MARKETING_VOCAB {
                set.insert(w);
            }
        }
        "software-engineering" | "engineering" | "ti" => {
            for &w in TECH_VOCAB {
                set.insert(w);
            }
        }
        _ => {
            for &w in TECH_VOCAB.iter().chain(MARKETING_VOCAB.iter()) {
                set.insert(w);
            }
        }
    }
    set
}

fn contains_whole_phrase(haystack: &str, needle: &str) -> bool {
    let h_bytes = haystack.as_bytes();
    let n_bytes = needle.as_bytes();
    if n_bytes.is_empty() || n_bytes.len() > h_bytes.len() {
        return false;
    }
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let before_ok = idx == 0 || !h_bytes[idx - 1].is_ascii_alphanumeric();
        let after_idx = idx + n_bytes.len();
        let after_ok = after_idx == h_bytes.len() || !h_bytes[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn stems_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a.len() >= 5 && b.len() >= 5 {
        return a.starts_with(b) || b.starts_with(a);
    }
    false
}

fn is_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "the"
            | "and"
            | "for"
            | "with"
            | "from"
            | "that"
            | "this"
            | "your"
            | "you"
            | "our"
            | "are"
            | "was"
            | "were"
            | "will"
            | "have"
            | "has"
            | "had"
            | "not"
            | "but"
            | "can"
            | "all"
            | "any"
            | "into"
            | "about"
            | "over"
            | "under"
            | "more"
            | "less"
            | "than"
            | "also"
            | "such"
            | "who"
            | "what"
            | "when"
            | "where"
            | "how"
            | "why"
            | "role"
            | "job"
            | "work"
            | "working"
            | "team"
            | "company"
            | "experience"
            | "years"
            | "required"
            | "must"
            | "preferred"
            | "strong"
            | "good"
            | "great"
            | "ability"
            | "skills"
            | "using"
            | "used"
            | "across"
            | "within"
            | "including"
            | "etc"
            | "que"
            | "com"
            | "para"
            | "por"
            | "uma"
            | "uns"
            | "umas"
            | "dos"
            | "das"
            | "nos"
            | "nas"
            | "pelo"
            | "pela"
            | "como"
            | "mais"
            | "menos"
            | "entre"
            | "sobre"
            | "apos"
            | "ate"
            | "sem"
            | "sob"
            | "ser"
            | "ter"
            | "seu"
            | "sua"
            | "seus"
            | "suas"
            | "esse"
            | "essa"
            | "este"
            | "esta"
            | "isso"
            | "isto"
            | "vaga"
            | "cargo"
            | "empresa"
            | "equipe"
            | "anos"
            | "experiencia"
            | "requisitos"
            | "obrigatorio"
            | "desejavel"
            | "diferencial"
            | "conhecimento"
            | "conhecimentos"
            | "atuacao"
            | "trabalho"
            | "trabalhar"
            | "busca"
            | "buscamos"
    )
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_pt_br_job_mentioning_software_detects_pt() {
        let norm = normalize_ascii_lower("Engenheiro de software para desenvolvimento iOS");
        assert_eq!(detect_language(&norm), "pt-br");

        let short_with_one_pt = normalize_ascii_lower("Desenvolvedor de software com Rust");
        assert_eq!(detect_language(&short_with_one_pt), "pt-br");
    }
}
