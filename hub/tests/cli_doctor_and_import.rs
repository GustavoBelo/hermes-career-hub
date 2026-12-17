use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use axum::Json;
use axum::Router;
use axum::routing::get;
use serde_json::json;
use tempfile::TempDir;
use walkdir::WalkDir;

use career_hub::AppState;
use career_hub::config::Config;
use career_hub::db::AccountDb;
use career_hub::doctor::{CheckStatus, run_doctor};
use career_hub::importer::run_import_legacy;

fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut map = BTreeMap::new();
    if !root.exists() {
        return map;
    }
    for entry in WalkDir::new(root).into_iter().filter_map(Result::ok) {
        if let Ok(meta) = entry.metadata()
            && meta.is_file()
        {
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            map.insert(entry.path().to_path_buf(), (meta.len(), mtime));
        }
    }
    map
}

fn write_test_config(
    path: &Path,
    data_dir: &Path,
    repo_root: &Path,
    secret_file: Option<&Path>,
    gateway_url: Option<&str>,
) {
    let secret_line = secret_file
        .map(|p| format!("telegram_bot_token_file = \"{}\"\n", p.display()))
        .unwrap_or_default();
    let gw_line = gateway_url
        .map(|u| format!("agenttalk_gateway_url = \"{u}\"\n"))
        .unwrap_or_default();
    let toml = format!(
        r#"[server]
bind = "127.0.0.1:0"
data_dir = "{}"

[integrations]
{}{}

[[accounts]]
id = "alice"
agent_profile = "career-agent"
approval_mode = "two_stage"
repo_root = "{}"
blocked_files = ["candidato.yaml", ".env", "*.pem", "*.key"]
"#,
        data_dir.display(),
        secret_line,
        gw_line,
        repo_root.display()
    );
    std::fs::write(path, toml).unwrap();
}

#[tokio::test]
async fn doctor_is_strictly_read_only_and_reports_checks() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    let repo_root = tmp.path().join("repo");
    std::fs::create_dir_all(&repo_root).unwrap();

    let secret_file = tmp.path().join("telegram.token");
    std::fs::write(&secret_file, "token-value\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&secret_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    // Mock agenttalk-gateway /v1/voice/status endpoint.
    let mock_gw = Router::new().route(
        "/v1/voice/status",
        get(|| async { Json(json!({"status": "ok", "tier": "local-cascade"})) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_addr = listener.local_addr().unwrap();
    let gw_task = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_gw).await;
    });

    let cfg_path = tmp.path().join("config.toml");
    write_test_config(
        &cfg_path,
        &data_dir,
        &repo_root,
        Some(&secret_file),
        Some(&format!("http://{gw_addr}")),
    );

    // Phase 1: Uninitialized data_dir. Doctor must NOT create data_dir or any file.
    let before = snapshot_tree(tmp.path());
    let report = run_doctor(&cfg_path).await;
    let after = snapshot_tree(tmp.path());
    assert!(!data_dir.exists(), "doctor must never create data_dir");
    assert_eq!(before, after, "doctor must not create or modify any files");
    assert!(!report.has_failures(), "table:\n{}", report.format_table());
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.name == "service.agenttalk_gateway" && c.status == CheckStatus::Ok)
    );
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.name == "policy.alice.candidato_block" && c.status == CheckStatus::Ok)
    );

    // Phase 2: Initialized WAL databases. Doctor must verify WAL + integrity without creating sidecars.
    let cfg = Config::load(&cfg_path).unwrap();
    let _state = AppState::initialize(cfg).unwrap();
    drop(_state);

    let before_init = snapshot_tree(tmp.path());
    let bin = env!("CARGO_BIN_EXE_career-hub");
    let out = Command::new(bin)
        .args(["doctor", "--config", cfg_path.to_str().unwrap()])
        .output()
        .unwrap();
    let after_init = snapshot_tree(tmp.path());

    assert!(
        out.status.success(),
        "doctor exited non-zero:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(
        before_init, after_init,
        "doctor modified or created files inside initialized data_dir"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("db.hub"));
    assert!(stdout.contains("WAL active"));
    assert!(stdout.contains("secret.telegram_bot_token"));

    // Phase 3: Loose permissions on secret file must fail doctor.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&secret_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let bad_report = run_doctor(&cfg_path).await;
        assert!(bad_report.has_failures());
        assert!(
            bad_report
                .checks
                .iter()
                .any(|c| c.name == "secret.telegram_bot_token" && c.status == CheckStatus::Fail)
        );
    }

    gw_task.abort();
}

#[tokio::test]
async fn doctor_sends_agenttalk_bearer_token_when_configured() {
    use axum::http::{HeaderMap, StatusCode, header};

    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    let repo_root = tmp.path().join("repo");
    std::fs::create_dir_all(&repo_root).unwrap();

    let token_file = tmp.path().join("agenttalk.token");
    std::fs::write(&token_file, "at_secret_gateway_token\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    let mock_gw = Router::new().route(
        "/v1/voice/status",
        get(|headers: HeaderMap| async move {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if auth == "Bearer at_secret_gateway_token" {
                (StatusCode::OK, Json(json!({"status": "ok"})))
            } else {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "missing or invalid bearer token"})),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_addr = listener.local_addr().unwrap();
    let gw_task = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_gw).await;
    });

    let cfg_path = tmp.path().join("config.toml");
    let toml = format!(
        r#"[server]
bind = "127.0.0.1:0"
data_dir = "{}"

[integrations]
agenttalk_gateway_url = "http://{}"

[[accounts]]
id = "alice"
agent_profile = "career-agent"
approval_mode = "two_stage"
repo_root = "{}"
agenttalk_token_file = "{}"
blocked_files = ["candidato.yaml", ".env", "*.pem", "*.key"]
"#,
        data_dir.display(),
        gw_addr,
        repo_root.display(),
        token_file.display()
    );
    std::fs::write(&cfg_path, toml).unwrap();

    let report = run_doctor(&cfg_path).await;
    let gw_check = report
        .checks
        .iter()
        .find(|c| c.name == "service.agenttalk_gateway")
        .expect("gateway check present");
    assert_eq!(
        gw_check.status,
        CheckStatus::Ok,
        "expected OK, got {:?}: {}",
        gw_check.status,
        gw_check.detail
    );

    gw_task.abort();
}

#[test]
fn import_legacy_dry_run_and_apply_are_idempotent_without_outbox_events() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    let legacy_dir = tmp.path().join("career-ops");
    let job_a_dir = legacy_dir.join("vagas/acme-staff-eng");
    std::fs::create_dir_all(&job_a_dir).unwrap();

    // Primary dossier + auxiliary file in the same directory.
    std::fs::write(
        job_a_dir.join("_dossie.md"),
        "# Acme Corp - Staff Backend Engineer\n- **Stage:** preparing\n- **Score:** 91.5\n- **URL:** https://example.com/jobs/1\n",
    )
    .unwrap();
    std::fs::write(job_a_dir.join("carta.md"), "Auxiliary cover letter").unwrap();

    // Standalone markdown file with YAML frontmatter.
    std::fs::write(
        legacy_dir.join("vagas/globex-platform.md"),
        "---\ncompany: Globex\ntitle: Platform Engineer\nstage: applied\ncurrency: USD\n---\nNotes here.\n",
    )
    .unwrap();

    // Ignored / blocked files.
    std::fs::write(legacy_dir.join("vagas/README.md"), "# Index").unwrap();
    std::fs::write(legacy_dir.join("vagas/candidato.yaml"), "secret: true").unwrap();

    let cfg_path = tmp.path().join("config.toml");
    write_test_config(&cfg_path, &data_dir, &legacy_dir, None, None);
    let cfg = Config::load(&cfg_path).unwrap();

    // 1. Dry-run discovers 2 jobs and writes nothing.
    let dry = run_import_legacy(&cfg, "alice", &legacy_dir, false).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.discovered, 2);
    assert!(!cfg.account_db_path("alice").exists());

    // 2. First --apply creates 2 jobs and fires 0 outbox events.
    let first = run_import_legacy(&cfg, "alice", &legacy_dir, true).unwrap();
    assert!(!first.dry_run);
    assert_eq!(first.discovered, 2);
    assert_eq!(first.created, 2);
    assert_eq!(first.updated, 0);
    assert_eq!(first.unchanged, 0);

    let db = AccountDb::new(cfg.account_db_path("alice"), "alice".to_string()).unwrap();
    let jobs = db.list_jobs(None, None).unwrap();
    assert_eq!(jobs.len(), 2);
    let outbox = db.list_outbox(None, 100).unwrap();
    assert!(
        outbox.is_empty(),
        "import-legacy must not create outbox notifications"
    );

    // 3. Second --apply is 100% idempotent.
    let second = run_import_legacy(&cfg, "alice", &legacy_dir, true).unwrap();
    assert_eq!(second.created, 0);
    assert_eq!(second.updated, 0);
    assert_eq!(second.unchanged, 2);
    assert_eq!(db.list_jobs(None, None).unwrap().len(), 2);
    assert!(db.list_outbox(None, 100).unwrap().is_empty());
}

#[test]
fn import_legacy_skips_companion_descricao_and_derives_companies() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    let legacy_dir = tmp.path().join("career-ops");

    // 1. Folder with main job + companion *-descricao.md -> only main job imported, company Affirm.
    let affirm_dir = legacy_dir.join("vagas/Affirm/Remoto");
    std::fs::create_dir_all(&affirm_dir).unwrap();
    std::fs::write(
        affirm_dir.join("affirm-senior.md"),
        "# Senior Backend Engineer\n- **Stage:** triaged\n",
    )
    .unwrap();
    std::fs::write(
        affirm_dir.join("affirm-senior-descricao.md"),
        "# Full Job Description\nRaw JD text.\n",
    )
    .unwrap();

    // 2. Archived job under _encerradas/<Company>/<Location> -> skips _encerradas and London.
    let sumup_dir = legacy_dir.join("vagas/_encerradas/SumUp/London");
    std::fs::create_dir_all(&sumup_dir).unwrap();
    std::fs::write(sumup_dir.join("sumup-ios.md"), "# Staff iOS Engineer\n").unwrap();

    // 3. Heading using middle dot `Senior iOS · Brex`.
    let brex_dir = legacy_dir.join("vagas/misc");
    std::fs::create_dir_all(&brex_dir).unwrap();
    std::fs::write(brex_dir.join("role.md"), "# Senior iOS · Brex\n").unwrap();

    // 4. Folder containing ONLY *-descricao.md -> still imported.
    let solo_dir = legacy_dir.join("vagas/Nubank/São Paulo");
    std::fs::create_dir_all(&solo_dir).unwrap();
    std::fs::write(
        solo_dir.join("nubank-staff-descricao.md"),
        "# Staff Engineer\nOnly description exists here.\n",
    )
    .unwrap();

    let cfg_path = tmp.path().join("config.toml");
    write_test_config(&cfg_path, &data_dir, &legacy_dir, None, None);
    let cfg = Config::load(&cfg_path).unwrap();

    let summary = run_import_legacy(&cfg, "alice", &legacy_dir, true).unwrap();
    assert_eq!(summary.discovered, 4);
    assert_eq!(summary.created, 4);

    let db = AccountDb::new(cfg.account_db_path("alice"), "alice".to_string()).unwrap();
    let jobs = db.list_jobs(None, None).unwrap();
    assert_eq!(jobs.len(), 4);

    let affirm = jobs
        .iter()
        .find(|j| j.dossier_path.as_deref() == Some("vagas/Affirm/Remoto/affirm-senior.md"))
        .expect("affirm job imported");
    assert_eq!(affirm.company, "Affirm");
    assert_eq!(affirm.title, "Senior Backend Engineer");
    assert!(
        jobs.iter()
            .all(|j| j.dossier_path.as_deref()
                != Some("vagas/Affirm/Remoto/affirm-senior-descricao.md")),
        "companion *-descricao.md must not be imported as a separate job"
    );

    let sumup = jobs
        .iter()
        .find(|j| j.dossier_path.as_deref() == Some("vagas/_encerradas/SumUp/London/sumup-ios.md"))
        .expect("sumup job imported");
    assert_eq!(sumup.company, "SumUp");
    assert_eq!(sumup.title, "Staff iOS Engineer");

    let brex = jobs
        .iter()
        .find(|j| j.dossier_path.as_deref() == Some("vagas/misc/role.md"))
        .expect("brex job imported");
    assert_eq!(brex.company, "Brex");
    assert_eq!(brex.title, "Senior iOS");

    let nubank = jobs
        .iter()
        .find(|j| {
            j.dossier_path.as_deref() == Some("vagas/Nubank/São Paulo/nubank-staff-descricao.md")
        })
        .expect("solo *-descricao.md job imported");
    assert_eq!(nubank.company, "Nubank");
    assert_eq!(nubank.title, "Staff Engineer");
}

#[test]
fn cli_user_add_and_agent_token_create_work_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    let repo_root = tmp.path().join("repo");
    std::fs::create_dir_all(&repo_root).unwrap();
    let cfg_path = tmp.path().join("config.toml");
    write_test_config(&cfg_path, &data_dir, &repo_root, None, None);

    let bin = env!("CARGO_BIN_EXE_career-hub");

    // Create user via --password-stdin.
    let mut child = Command::new(bin)
        .args([
            "user",
            "add",
            "--config",
            cfg_path.to_str().unwrap(),
            "--username",
            "alice",
            "--account",
            "alice",
            "--password-stdin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"super-secret-pass\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "user add failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Create agent token.
    let tok_out = Command::new(bin)
        .args([
            "agent-token",
            "create",
            "--config",
            cfg_path.to_str().unwrap(),
            "--account",
            "alice",
            "--label",
            "career-agent",
        ])
        .output()
        .unwrap();
    assert!(
        tok_out.status.success(),
        "agent-token create failed: {}",
        String::from_utf8_lossy(&tok_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&tok_out.stdout);
    let raw_token = stdout
        .lines()
        .find_map(|l| l.strip_prefix("Token:"))
        .map(str::trim)
        .expect("printed token line");
    assert!(raw_token.starts_with("cht_"));

    // Verify stored user and hashed agent token in hub.db.
    let cfg = Config::load(&cfg_path).unwrap();
    let state = AppState::initialize(cfg).unwrap();
    let user = state
        .hub_db
        .find_user_by_username("alice")
        .unwrap()
        .unwrap();
    assert!(career_hub::auth::verify_password(
        "super-secret-pass",
        &user.password_hash
    ));
    let tok_rec = state
        .hub_db
        .validate_agent_token(&career_hub::auth::sha256_hex(raw_token))
        .unwrap()
        .unwrap();
    assert_eq!(tok_rec.account_id, "alice");
    assert_eq!(tok_rec.label, "career-agent");
}
