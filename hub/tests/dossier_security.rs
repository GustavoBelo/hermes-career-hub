mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::json;
use tower::ServiceExt;

use career_hub::api::build_router;
use career_hub::auth::{generate_secret_token, sha256_hex};

use common::{TestHarness, body_json};

#[tokio::test]
async fn dossier_reader_enforces_confinement_denylist_and_symlink_safety() {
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

    // Populate files in shared career-ops repo, partner subfolder, and outside root.
    let outside_secret = h.root.join("outside-secret.md");
    std::fs::write(&outside_secret, "TOP SECRET OUTSIDE").unwrap();

    std::fs::write(h.alice_repo.join("candidato.yaml"), "name: sensitive\n").unwrap();
    std::fs::write(h.alice_repo.join(".env"), "API_KEY=secret\n").unwrap();
    std::fs::write(h.alice_repo.join("tls.pem"), "CERT DATA\n").unwrap();
    std::fs::write(h.alice_repo.join("private.key"), "KEY DATA\n").unwrap();
    std::fs::create_dir_all(h.alice_repo.join(".git")).unwrap();
    std::fs::write(h.alice_repo.join(".git/config"), "[remote]\nurl = secret\n").unwrap();
    std::fs::write(h.alice_repo.join("hub.db"), "SQLITE").unwrap();
    std::fs::create_dir_all(h.alice_repo.join("vagas/other-company")).unwrap();
    std::fs::write(
        h.alice_repo.join("vagas/other-company/_dossie.md"),
        "# Another job\n",
    )
    .unwrap();

    let alice_job_dir = h.alice_repo.join("vagas/acme-backend");
    std::fs::create_dir_all(&alice_job_dir).unwrap();
    std::fs::write(
        alice_job_dir.join("_dossie.md"),
        "# Acme Corp - Backend Engineer\nFit score: 92\n",
    )
    .unwrap();
    std::fs::write(alice_job_dir.join("candidato.yml"), "name: sensitive\n").unwrap();
    std::fs::write(alice_job_dir.join("notes.md"), "sibling note\n").unwrap();

    let bob_job_dir = h.bob_repo.join("vagas/globex-growth");
    std::fs::create_dir_all(&bob_job_dir).unwrap();
    std::fs::write(
        bob_job_dir.join("_dossie.md"),
        "# Globex - Growth Marketing\n",
    )
    .unwrap();

    // Create symlinks attempting escapes and blocked-file aliasing.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&outside_secret, alice_job_dir.join("escape-outside.md")).unwrap();
        symlink(
            h.alice_repo.join("candidato.yaml"),
            alice_job_dir.join("innocent-alias.md"),
        )
        .unwrap();
        symlink(
            alice_job_dir.join("_dossie.md"),
            bob_job_dir.join("escape-to-alice.md"),
        )
        .unwrap();
    }

    let app = build_router(h.state.clone());

    // Create jobs for alice and bob.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/jobs")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "company": "Acme Corp",
                        "title": "Backend Engineer",
                        "dossier_path": "vagas/acme-backend/_dossie.md"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let alice_job_id = body_json(resp).await["job"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/jobs")
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "company": "Globex",
                        "title": "Growth Marketing",
                        "dossier_path": "vagas/globex-growth/_dossie.md"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let bob_job_id = body_json(resp).await["job"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 1. Legitimate dossier reads succeed.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/jobs/{alice_job_id}/dossier"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["path"], "vagas/acme-backend/_dossie.md");
    assert!(body["content"].as_str().unwrap().contains("Fit score: 92"));

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/jobs/{bob_job_id}/dossier"))
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bob_body = body_json(resp).await;
    assert_eq!(bob_body["path"], "vagas/globex-growth/_dossie.md");

    // Siblings of the job's dossier remain readable.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/jobs/{alice_job_id}/dossier?file=vagas/acme-backend/notes.md"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 2. Traversal, absolute paths, blocked files, partner subfolder, and symlinks must be rejected with 403.
    let forbidden_for_alice = [
        "../outside-secret.md",
        "vagas/../../outside-secret.md",
        "/etc/hosts",
        "candidato.yaml",
        ".env",
        "tls.pem",
        "private.key",
        "partner/vagas/globex-growth/_dossie.md",
        // Baseline denylist: VCS metadata, databases and alternate candidate spellings.
        ".git/config",
        "hub.db",
        "vagas/acme-backend/candidato.yml",
        // Confined to the job's own dossier directory.
        "vagas/other-company/_dossie.md",
        "vagas/acme-backend/escape-outside.md",
        "vagas/acme-backend/innocent-alias.md",
    ];
    for file in forbidden_for_alice {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/jobs/{alice_job_id}/dossier?file={file}"))
                    .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "alice read of '{file}' must be forbidden"
        );
    }

    // 3. Bob cannot escape partner subfolder to reach Alice's repo files via `..` or symlink.
    let forbidden_for_bob = [
        "../vagas/acme-backend/_dossie.md",
        "../candidato.yaml",
        "vagas/globex-growth/escape-to-alice.md",
    ];
    for file in forbidden_for_bob {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/jobs/{bob_job_id}/dossier?file={file}"))
                    .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "bob read of '{file}' must be forbidden"
        );
    }
}
