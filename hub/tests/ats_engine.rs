mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::json;
use tower::ServiceExt;

use career_hub::api::build_router;
use career_hub::ats::{
    DEFAULT_MAX_PDF_BYTES, analyze_resume, build_extraction_metrics, extract_pdf_text,
    extract_pdf_text_with_bin,
};
use career_hub::auth::{generate_secret_token, sha256_hex};

use crate::common::{TestHarness, body_json};

/// Builds a minimal valid PDF 1.4 containing selectable text lines for `pdftotext -layout`.
fn build_minimal_pdf(lines: &[&str]) -> Vec<u8> {
    let mut stream_body = String::from("BT\n/F1 11 Tf\n72 760 Td\n14 TL\n");
    for line in lines {
        let escaped = line
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        stream_body.push_str(&format!("({escaped}) Tj\nT*\n"));
    }
    stream_body.push_str("ET\n");

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");

    let mut offsets = vec![0usize];
    let objects = vec![
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_string(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
            stream_body.len(),
            stream_body
        ),
    ];

    for obj in &objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj.as_bytes());
    }

    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in offsets.iter().skip(1) {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_offset
        )
        .as_bytes(),
    );
    pdf
}

#[tokio::test]
async fn ats_pdf_multipart_extraction_deterministic_scoring_and_isolation() {
    let h = TestHarness::new();
    let alice_tok = generate_secret_token("cht_");
    let bob_tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&alice_tok), "alice", "career-agent")
        .unwrap();
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&bob_tok), "bob", "career-agent-partner")
        .unwrap();
    let app = build_router(h.state.clone());

    let pdf_bytes = build_minimal_pdf(&[
        "Alex Rivera",
        "alex.rivera@example.com | +1 555-010-2030 | https://github.com/alexrivera",
        "SUMMARY",
        "Senior Rust and distributed systems engineer with 8 years building reliable APIs.",
        "EXPERIENCE",
        "Senior Software Engineer - Acme Cloud (2021 - 2026)",
        "- Built Rust and Axum services reducing p99 latency by 45% across 10k+ req/s.",
        "- Designed Kubernetes and PostgreSQL deployments improving uptime to 99.95%.",
        "- Automated CI/CD pipelines with GitHub Actions cutting release time by 60%.",
        "SKILLS",
        "Rust, TypeScript, SQL, PostgreSQL, Kubernetes, Docker, Linux, CI/CD, REST API",
        "EDUCATION",
        "B.S. Computer Science (2018)",
    ]);

    let jd = "\
Senior Software Engineer (Backend)
Required:
- Strong experience with Rust, PostgreSQL, Kubernetes, and REST API design.
- Experience automating CI/CD pipelines.
Nice to have:
- Terraform and observability with Prometheus.
";

    let boundary = "----AtsBoundary999";
    let mut mp = Vec::new();
    mp.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"job_description\"\r\n\r\n{jd}\r\n"
        )
        .as_bytes(),
    );
    mp.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"template\"\r\n\r\nsoftware-engineering\r\n"
        )
        .as_bytes(),
    );
    mp.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"resume.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"
        )
        .as_bytes(),
    );
    mp.extend_from_slice(&pdf_bytes);
    mp.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let resp1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/ats/analyze")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp1.status(), StatusCode::CREATED);
    let body1 = body_json(resp1).await;

    let resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/ats/analyze")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::CREATED);
    let body2 = body_json(resp2).await;

    // 100% deterministic across repeated runs.
    assert_eq!(
        body1["analysis"]["overall_score"],
        body2["analysis"]["overall_score"]
    );
    assert_eq!(body1["analysis"]["mode"], "job_targeted");
    assert_eq!(body1["analysis"]["detected_resume_language"], "en");
    assert_eq!(
        body1["analysis"]["dimensions"].as_object().unwrap().len(),
        7
    );
    assert!(body1["analysis"]["overall_score"].as_f64().unwrap() >= 75.0);
    assert!(body1["analysis"]["blockers"].as_array().unwrap().is_empty());

    let analysis_id = body1["id"].as_str().unwrap();

    // Stored analysis is isolated to Alice; Bob gets 404.
    let resp_bob = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/ats/analyses/{analysis_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_bob.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn ats_blockers_bilingual_pt_br_and_guardrail() {
    // 1. Blank/scanned PDF triggers critical unparseable_text blocker.
    let blank_pdf = build_minimal_pdf(&[""]);
    let ex_blank = extract_pdf_text(&blank_pdf, DEFAULT_MAX_PDF_BYTES, Duration::from_secs(5))
        .await
        .unwrap();
    let res_blank = analyze_resume(&ex_blank, None, "general");
    assert_eq!(res_blank.mode, "general");
    assert_eq!(res_blank.dimensions.len(), 5);
    assert!(
        res_blank
            .blockers
            .iter()
            .any(|b| b.code == "unparseable_text")
    );

    // 2. PT-BR marketing resume + PT-BR JD with mandatory skill missing triggers blocker.
    let pt_resume = "\
Ana Silva
ana.silva@example.com | +55 11 98888-7777 | https://linkedin.com/in/anasilva

RESUMO
Especialista em marketing de performance e gestao de funil com 6 anos de atuacao.

EXPERIENCIA PROFISSIONAL
Coordenadora de Marketing - Loja Exemplo (2022 - 2026)
- Otimizei campanhas de Google Ads e Meta Ads aumentando o ROAS em 35%.
- Estruturei funil inbound no RDStation reduzindo CAC em 22%.
- Gerenciei orcamento anual de R$ 500k+ com foco em aquisicao e retencao.

HABILIDADES
SEO, Google Ads, Meta Ads, GA4, CRM, RDStation, Copywriting, Funil, ROAS

FORMACAO
Bacharelado em Publicidade e Propaganda (2019)
";
    let pt_jd = "\
Coordenadora de Marketing de Performance
Requisitos obrigatorios:
- Dominio de Google Ads, Meta Ads, GA4 e HubSpot CRM.
- Experiencia com gestao de funil e otimizacao de ROAS.
";
    let ex_pt = build_extraction_metrics(pt_resume, "text");
    let res_pt = analyze_resume(&ex_pt, Some(pt_jd), "marketing");
    assert_eq!(res_pt.detected_resume_language, "pt-br");
    assert_eq!(res_pt.detected_job_language.as_deref(), Some("pt-br"));
    assert!(
        res_pt
            .blockers
            .iter()
            .any(|b| b.code == "missing_mandatory_requirement" && b.message.contains("hubspot"))
    );

    // 3. Anti-hallucination guardrail via API catches invented skills & dropped bullets.
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/ats/guardrail")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "base_resume_text": "- Built Rust APIs\n- Managed PostgreSQL databases",
                        "proposed_resume_text": "- Built Rust and Kubernetes APIs with Terraform"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let g = body_json(resp).await;
    assert_eq!(g["guardrail"]["passed"], false);
    assert_eq!(g["guardrail"]["removed_bullets"], 1);
    let invented: Vec<String> = g["guardrail"]["invented_skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(invented.contains(&"kubernetes".to_string()));
    assert!(invented.contains(&"terraform".to_string()));
}

#[tokio::test]
async fn ats_enforces_pdf_size_limit_and_subprocess_timeout() {
    // 1. Oversized PDF is rejected before spawning pdftotext.
    let fake_pdf = b"%PDF-1.4\n1234567890";
    let err_size = extract_pdf_text(fake_pdf, 10, Duration::from_secs(2))
        .await
        .unwrap_err();
    assert!(
        err_size
            .to_string()
            .contains("exceeds maximum allowed size")
    );

    // 2. Slow pdftotext subprocess is killed when timeout elapses.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let slow_bin = tmp.path().join("slow-pdftotext.sh");
        std::fs::write(&slow_bin, "#!/bin/sh\nsleep 5\n").unwrap();
        std::fs::set_permissions(&slow_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let pdf_bytes = build_minimal_pdf(&["Test timeout"]);
        let err_timeout = extract_pdf_text_with_bin(
            slow_bin.to_str().unwrap(),
            &pdf_bytes,
            DEFAULT_MAX_PDF_BYTES,
            Duration::from_millis(80),
        )
        .await
        .unwrap_err();
        assert!(err_timeout.to_string().contains("timed out"));
    }
}
