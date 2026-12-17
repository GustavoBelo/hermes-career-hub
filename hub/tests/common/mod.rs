#![allow(dead_code)]

use std::path::PathBuf;

use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::Value;
use tempfile::TempDir;

use career_hub::AppState;
use career_hub::config::{
    AccountConfig, AccountFeatures, ApprovalMode, Config, IntegrationsConfig, ServerConfig,
    default_blocked_files,
};

pub struct TestHarness {
    pub _tmp: TempDir,
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub static_dir: PathBuf,
    pub alice_repo: PathBuf,
    pub bob_repo: PathBuf,
    pub config: Config,
    pub state: AppState,
}

impl TestHarness {
    pub fn new() -> Self {
        Self::with_integrations(IntegrationsConfig::default(), None)
    }

    pub fn with_integrations(
        integrations: IntegrationsConfig,
        alice_telegram_chat_id: Option<String>,
    ) -> Self {
        Self::with_customizer(move |cfg| {
            cfg.integrations = integrations;
            cfg.accounts[0].fallback_telegram_chat_id = alice_telegram_chat_id;
        })
    }

    pub fn with_customizer<F>(customize: F) -> Self
    where
        F: FnOnce(&mut Config),
    {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        let data_dir = root.join("data");
        let static_dir = root.join("web/dist");
        let alice_repo = root.join("career-ops");
        let bob_repo = alice_repo.join("partner");
        std::fs::create_dir_all(&bob_repo).unwrap();

        let mut alice_blocked = default_blocked_files();
        alice_blocked.push("partner/**".to_string());

        let mut config = Config {
            server: ServerConfig {
                bind: "127.0.0.1:0".to_string(),
                data_dir: data_dir.clone(),
                static_dir: Some(static_dir.clone()),
                public_url: Some("https://hub.example.ts.net:8443".to_string()),
                cookie_secure: true,
                session_ttl_days: 30,
                rate_limit_max_attempts: 5,
                rate_limit_window_secs: 60,
            },
            integrations: IntegrationsConfig::default(),
            accounts: vec![
                AccountConfig {
                    id: "alice".to_string(),
                    display_name: Some("Alice".to_string()),
                    agent_profile: "career-agent".to_string(),
                    template: Some("software-engineering".to_string()),
                    approval_mode: ApprovalMode::TwoStage,
                    repo_root: Some(alice_repo.clone()),
                    blocked_files: alice_blocked,
                    calendar_agent: Some("calendar-agent".to_string()),
                    fallback_telegram_chat_id: None,
                    agent_token_hash: None,
                    agenttalk_token_file: None,
                    agenttalk_token: None,
                    radio_dir: None,
                    voice_languages: vec!["pt".to_string(), "en-us".to_string()],
                    features: AccountFeatures { radio: true },
                },
                AccountConfig {
                    id: "bob".to_string(),
                    display_name: Some("Bob".to_string()),
                    agent_profile: "career-agent-partner".to_string(),
                    template: Some("marketing".to_string()),
                    approval_mode: ApprovalMode::CurationOnly,
                    repo_root: Some(bob_repo.clone()),
                    blocked_files: default_blocked_files(),
                    calendar_agent: Some("calendar-agent".to_string()),
                    fallback_telegram_chat_id: None,
                    agent_token_hash: None,
                    agenttalk_token_file: None,
                    agenttalk_token: None,
                    radio_dir: None,
                    voice_languages: vec!["pt".to_string(), "en-us".to_string()],
                    features: AccountFeatures { radio: false },
                },
            ],
        };

        customize(&mut config);
        let state = AppState::initialize(config.clone()).unwrap();
        Self {
            _tmp: tmp,
            root,
            data_dir,
            static_dir,
            alice_repo,
            bob_repo,
            config,
            state,
        }
    }
}

pub async fn body_json(resp: Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

pub fn extract_cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap().trim().to_string()
}

/// Creates a user in the hub DB and returns a logged-in session cookie pair
/// (`name=value`). Needed for human-only endpoints that reject agent bearer tokens.
pub async fn user_session_cookie(
    h: &TestHarness,
    app: &axum::Router,
    username: &str,
    account_id: &str,
) -> String {
    use axum::body::Body;
    use axum::http::{Method, Request, header};
    use tower::ServiceExt;

    let password = format!("pass-{username}");
    h.state
        .hub_db
        .create_user(
            username,
            &career_hub::auth::hash_password(&password).unwrap(),
            account_id,
            "member",
        )
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "username": username, "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    extract_cookie_pair(&set_cookie)
}
