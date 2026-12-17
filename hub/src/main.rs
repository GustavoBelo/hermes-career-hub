use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use career_hub::AppState;
use career_hub::api::build_router;
use career_hub::auth::{generate_secret_token, hash_password, sha256_hex};
use career_hub::config::Config;
use career_hub::db::HubDb;
use career_hub::doctor::run_doctor;
use career_hub::importer::run_import_legacy;
use career_hub::notify::spawn_deadman_heartbeat;
use career_hub::push::VapidKeyPair;

#[derive(Debug, Parser)]
#[command(
    name = "career-hub",
    version,
    about = "Self-hosted career operations hub"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Start the HTTP/API server.
    Serve {
        #[arg(long)]
        config: PathBuf,
    },
    /// Manage user accounts in hub.db.
    User {
        #[command(subcommand)]
        action: UserCommands,
    },
    /// Manage scoped agent bearer tokens in hub.db.
    AgentToken {
        #[command(subcommand)]
        action: AgentTokenCommands,
    },
    /// Manage VAPID Web Push keys (kept separate from read-only `doctor`).
    Vapid {
        #[command(subcommand)]
        action: VapidCommands,
    },
    /// Run 100% read-only diagnostics on configuration, databases, and services.
    Doctor {
        #[arg(long)]
        config: PathBuf,
    },
    /// Import curated legacy markdown dossiers under vagas/**/*.md without firing notifications.
    ImportLegacy {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        account: String,
        #[arg(long)]
        from_dir: PathBuf,
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
    },
}

#[derive(Debug, Subcommand)]
enum UserCommands {
    /// Create a new user account with Argon2id password hashing.
    Add {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        username: String,
        #[arg(long)]
        account: String,
        #[arg(long, default_value = "member")]
        role: String,
        #[arg(long)]
        password_stdin: bool,
    },
}

#[derive(Debug, Subcommand)]
enum AgentTokenCommands {
    /// Create a bearer token scoped to a single account (printed once).
    Create {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        account: String,
        #[arg(long)]
        label: String,
    },
}

#[derive(Debug, Subcommand)]
enum VapidCommands {
    /// Generate a P-256 VAPID keypair for Web Push (RFC 8292).
    Generate {
        /// Optional directory to write `vapid.key` (chmod 0600) and `vapid.pub`.
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Serve { config } => {
            let cfg = Config::load(&config)?;
            let bind_addr: SocketAddr = cfg
                .server
                .bind
                .parse()
                .with_context(|| format!("invalid bind address '{}'", cfg.server.bind))?;
            let deadman_handle = cfg
                .integrations
                .deadman_ping_url
                .clone()
                .map(|url| spawn_deadman_heartbeat(url, 600));
            let state = AppState::initialize(cfg)?;
            let app = build_router(state);
            let listener = tokio::net::TcpListener::bind(bind_addr)
                .await
                .with_context(|| format!("failed to bind to {bind_addr}"))?;
            tracing::info!(addr = %bind_addr, "career-hub listening");
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(shutdown_signal())
            .await?;
            if let Some(handle) = deadman_handle {
                handle.abort();
            }
        }
        Commands::User {
            action:
                UserCommands::Add {
                    config,
                    username,
                    account,
                    role,
                    password_stdin,
                },
        } => {
            if !password_stdin {
                bail!("pass --password-stdin and supply the password via stdin");
            }
            let cfg = Config::load(&config)?;
            if cfg.account(&account).is_none() {
                bail!("account '{account}' is not defined in {}", config.display());
            }
            let mut password = String::new();
            std::io::stdin()
                .read_to_string(&mut password)
                .context("failed to read password from stdin")?;
            let password = password.trim_end_matches(['\r', '\n']);
            if password.is_empty() {
                bail!("password read from stdin was empty");
            }
            let password_hash = hash_password(password)?;
            let hub_db = HubDb::new(cfg.hub_db_path())?;
            let user = hub_db.create_user(username.trim(), &password_hash, &account, &role)?;
            println!(
                "Created user '{}' (id={}, account={}, role={})",
                user.username, user.id, user.account_id, user.role
            );
        }
        Commands::AgentToken {
            action:
                AgentTokenCommands::Create {
                    config,
                    account,
                    label,
                },
        } => {
            let cfg = Config::load(&config)?;
            if cfg.account(&account).is_none() {
                bail!("account '{account}' is not defined in {}", config.display());
            }
            let hub_db = HubDb::new(cfg.hub_db_path())?;
            let raw_token = generate_secret_token("cht_");
            let token_hash = sha256_hex(&raw_token);
            let id = hub_db.create_agent_token(&token_hash, &account, label.trim())?;
            println!("Token ID: {id}");
            println!("Account:  {account}");
            println!("Label:    {}", label.trim());
            println!("Token:    {raw_token}");
            println!("Store this token now; it will not be shown again.");
        }
        Commands::Vapid {
            action: VapidCommands::Generate { out_dir },
        } => {
            let keypair = VapidKeyPair::generate()?;
            if let Some(dir) = out_dir {
                let (priv_path, pub_path) = keypair.write_to_dir(&dir)?;
                println!("VAPID private key (0600): {}", priv_path.display());
                println!("VAPID public key:         {}", pub_path.display());
                println!("Public key (base64url):   {}", keypair.public_key_b64());
            } else {
                let exported = keypair.export();
                println!("VAPID_PUBLIC_KEY={}", exported.public_key_b64);
                println!("VAPID_PRIVATE_KEY={}", exported.private_key_b64);
            }
        }
        Commands::Doctor { config } => {
            let report = run_doctor(&config).await;
            print!("{}", report.format_table());
            if report.has_failures() {
                std::process::exit(1);
            }
        }
        Commands::ImportLegacy {
            config,
            account,
            from_dir,
            dry_run: _,
            apply,
        } => {
            let cfg = Config::load(&config)?;
            let summary = run_import_legacy(&cfg, &account, &from_dir, apply)?;
            for line in &summary.entries {
                println!("{line}");
            }
            if summary.dry_run {
                println!(
                    "Dry-run complete: {} job(s) discovered (no changes written).",
                    summary.discovered
                );
            } else {
                println!(
                    "Import complete: discovered={}, created={}, updated={}, unchanged={}, skipped={}",
                    summary.discovered,
                    summary.created,
                    summary.updated,
                    summary.unchanged,
                    summary.skipped
                );
            }
        }
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
