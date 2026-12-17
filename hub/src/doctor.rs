use std::fmt;
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::config::Config;
use crate::dossier::{is_candidato_blocked_in_config, is_path_blocked};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

impl fmt::Display for CheckStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ok => f.write_str("OK"),
            Self::Warn => f.write_str("WARN"),
            Self::Fail => f.write_str("FAIL"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub status: CheckStatus,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct DoctorReport {
    pub checks: Vec<CheckResult>,
}

impl DoctorReport {
    pub fn has_failures(&self) -> bool {
        self.checks.iter().any(|c| c.status == CheckStatus::Fail)
    }

    pub fn format_table(&self) -> String {
        let name_width = self
            .checks
            .iter()
            .map(|c| c.name.len())
            .max()
            .unwrap_or(10)
            .max(5);
        let mut out = String::new();
        out.push_str(&format!(
            "{:<6} | {:<width$} | {}\n",
            "STATUS",
            "CHECK",
            "DETAIL",
            width = name_width
        ));
        out.push_str(&format!(
            "{:-<6}-+-{:-<width$}-+-{:-<40}\n",
            "",
            "",
            "",
            width = name_width
        ));
        for c in &self.checks {
            out.push_str(&format!(
                "{:<6} | {:<width$} | {}\n",
                c.status.to_string(),
                c.name,
                c.detail,
                width = name_width
            ));
        }
        out
    }
}

/// Runs all diagnostic checks strictly read-only: never creates or modifies
/// any file, database, or directory on disk.
pub async fn run_doctor(config_path: &Path) -> DoctorReport {
    let mut checks = Vec::new();

    // 1. Config syntax & validation
    let config = match Config::load(config_path) {
        Ok(cfg) => {
            checks.push(CheckResult {
                status: CheckStatus::Ok,
                name: "config.syntax".to_string(),
                detail: format!(
                    "valid TOML ({} account(s)) at {}",
                    cfg.accounts.len(),
                    config_path.display()
                ),
            });
            cfg
        }
        Err(err) => {
            checks.push(CheckResult {
                status: CheckStatus::Fail,
                name: "config.syntax".to_string(),
                detail: err.to_string(),
            });
            return DoctorReport { checks };
        }
    };

    // 2. External CLI tools (read-only PATH lookup)
    checks.push(check_binary("bin.pdftotext", "pdftotext", "-v"));
    checks.push(check_binary("bin.ffmpeg", "ffmpeg", "-version"));

    // 3. Secret file 0600 permissions
    if let Some(ref token_file) = config.integrations.telegram_bot_token_file {
        checks.push(check_secret_permissions(
            "secret.telegram_bot_token",
            token_file,
        ));
    } else {
        checks.push(CheckResult {
            status: CheckStatus::Ok,
            name: "secret.telegram_bot_token".to_string(),
            detail: "not configured (optional)".to_string(),
        });
    }

    if let Some(ref vapid_file) = config.integrations.vapid_private_key_file {
        checks.push(check_secret_permissions(
            "secret.vapid_private_key",
            vapid_file,
        ));
    } else {
        checks.push(CheckResult {
            status: CheckStatus::Ok,
            name: "secret.vapid_private_key".to_string(),
            detail: "not configured (optional)".to_string(),
        });
    }

    // 4. hub.db SQLite WAL + integrity (strictly read-only)
    checks.push(check_sqlite_readonly("db.hub", &config.hub_db_path()));

    // 5. Per-account DBs, repo_root readability, and candidato.yaml block verification
    for acc in &config.accounts {
        let db_path = config.account_db_path(&acc.id);
        checks.push(check_sqlite_readonly(
            &format!("db.account.{}", acc.id),
            &db_path,
        ));

        let block_in_cfg = is_candidato_blocked_in_config(&acc.blocked_files);
        let block_enforced = is_path_blocked(Path::new("candidato.yaml"), &acc.blocked_files);
        if block_in_cfg && block_enforced {
            checks.push(CheckResult {
                status: CheckStatus::Ok,
                name: format!("policy.{}.candidato_block", acc.id),
                detail: "candidato.yaml explicitly blocked in account policy".to_string(),
            });
        } else if block_enforced {
            checks.push(CheckResult {
                status: CheckStatus::Warn,
                name: format!("policy.{}.candidato_block", acc.id),
                detail: "blocked by baseline fallback, but missing from account blocked_files"
                    .to_string(),
            });
        } else {
            checks.push(CheckResult {
                status: CheckStatus::Fail,
                name: format!("policy.{}.candidato_block", acc.id),
                detail: "candidato.yaml is NOT blocked".to_string(),
            });
        }

        if let Some(ref root) = acc.repo_root {
            checks.push(check_repo_root(&acc.id, root));
        } else {
            checks.push(CheckResult {
                status: CheckStatus::Ok,
                name: format!("repo_root.{}", acc.id),
                detail: "not configured (optional)".to_string(),
            });
        }
    }

    // 6. Optional agenttalk-gateway /v1/voice/status reachability
    if let Some(ref url) = config.integrations.agenttalk_gateway_url {
        let target = format!("{}/v1/voice/status", url.trim_end_matches('/'));
        let bearer = config
            .accounts
            .iter()
            .find_map(crate::voice::load_account_agenttalk_token);
        checks.push(
            check_http_optional("service.agenttalk_gateway", &target, bearer.as_deref()).await,
        );
    } else {
        checks.push(CheckResult {
            status: CheckStatus::Ok,
            name: "service.agenttalk_gateway".to_string(),
            detail: "not configured (optional)".to_string(),
        });
    }

    // 7. Optional LiveKit reachability
    if let Some(ref url) = config.integrations.livekit_url {
        checks.push(check_http_optional("service.livekit", url, None).await);
    } else {
        checks.push(CheckResult {
            status: CheckStatus::Ok,
            name: "service.livekit".to_string(),
            detail: "not configured (optional)".to_string(),
        });
    }

    // 8. Optional Tailscale serve check (strictly read-only)
    if let Some(port) = config.integrations.tailscale_port {
        checks.push(check_tailscale_serve(port));
    } else {
        checks.push(CheckResult {
            status: CheckStatus::Ok,
            name: "service.tailscale_serve".to_string(),
            detail: "not configured (optional)".to_string(),
        });
    }

    DoctorReport { checks }
}

fn check_binary(name: &str, bin: &str, arg: &str) -> CheckResult {
    match Command::new(bin).arg(arg).output() {
        Ok(out) => {
            let text = if !out.stdout.is_empty() {
                String::from_utf8_lossy(&out.stdout).into_owned()
            } else {
                String::from_utf8_lossy(&out.stderr).into_owned()
            };
            let first_line = text.lines().next().unwrap_or("found").trim().to_string();
            CheckResult {
                status: CheckStatus::Ok,
                name: name.to_string(),
                detail: first_line,
            }
        }
        Err(_) => CheckResult {
            status: CheckStatus::Warn,
            name: name.to_string(),
            detail: format!("{bin} not found on PATH"),
        },
    }
}

fn check_secret_permissions(name: &str, path: &Path) -> CheckResult {
    let Ok(meta) = std::fs::metadata(path) else {
        return CheckResult {
            status: CheckStatus::Warn,
            name: name.to_string(),
            detail: format!("file not found: {}", path.display()),
        };
    };
    if !meta.is_file() {
        return CheckResult {
            status: CheckStatus::Fail,
            name: name.to_string(),
            detail: format!("not a regular file: {}", path.display()),
        };
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode == 0o600 {
            CheckResult {
                status: CheckStatus::Ok,
                name: name.to_string(),
                detail: format!("0600 permissions verified ({})", path.display()),
            }
        } else {
            CheckResult {
                status: CheckStatus::Fail,
                name: name.to_string(),
                detail: format!(
                    "expected mode 0600, found {:04o} on {}",
                    mode,
                    path.display()
                ),
            }
        }
    }
    #[cfg(not(unix))]
    {
        CheckResult {
            status: CheckStatus::Ok,
            name: name.to_string(),
            detail: format!("readable ({})", path.display()),
        }
    }
}

fn check_repo_root(account_id: &str, root: &Path) -> CheckResult {
    let name = format!("repo_root.{account_id}");
    if !root.exists() {
        return CheckResult {
            status: CheckStatus::Warn,
            name,
            detail: format!("directory does not exist: {}", root.display()),
        };
    }
    match std::fs::read_dir(root) {
        Ok(_) => CheckResult {
            status: CheckStatus::Ok,
            name,
            detail: format!("readable directory: {}", root.display()),
        },
        Err(err) => CheckResult {
            status: CheckStatus::Fail,
            name,
            detail: format!("cannot read {}: {err}", root.display()),
        },
    }
}

fn check_sqlite_readonly(name: &str, path: &Path) -> CheckResult {
    if !path.exists() {
        return CheckResult {
            status: CheckStatus::Warn,
            name: name.to_string(),
            detail: format!("not initialized yet ({})", path.display()),
        };
    }

    // Inspect SQLite header bytes 18 and 19 (format write/read versions: 2 == WAL)
    // without touching or locking any sidecar files.
    let wal_header = read_sqlite_wal_header(path);

    let wal_sidecar = Path::new(&format!("{}-wal", path.display())).exists();
    let uri = if wal_sidecar {
        format!("file:{}?mode=ro", encode_sqlite_uri_path(path))
    } else {
        // `immutable=1` guarantees SQLite never creates `-shm` or modifies directory mtime.
        format!("file:{}?mode=ro&immutable=1", encode_sqlite_uri_path(path))
    };

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = match Connection::open_with_flags(&uri, flags) {
        Ok(c) => c,
        Err(err) => {
            return CheckResult {
                status: CheckStatus::Fail,
                name: name.to_string(),
                detail: format!("cannot open read-only: {err}"),
            };
        }
    };

    let quick_check: Result<String, _> =
        conn.query_row("PRAGMA quick_check;", [], |row| row.get(0));
    match quick_check {
        Ok(res) if res.eq_ignore_ascii_case("ok") => {
            let journal_mode: String = conn
                .query_row("PRAGMA journal_mode;", [], |row| row.get(0))
                .unwrap_or_default();
            let is_wal = wal_header.unwrap_or(false) || journal_mode.eq_ignore_ascii_case("wal");
            if is_wal {
                CheckResult {
                    status: CheckStatus::Ok,
                    name: name.to_string(),
                    detail: format!("WAL active, quick_check=ok ({})", path.display()),
                }
            } else {
                CheckResult {
                    status: CheckStatus::Warn,
                    name: name.to_string(),
                    detail: format!(
                        "quick_check=ok but journal_mode='{}' (expected wal)",
                        journal_mode
                    ),
                }
            }
        }
        Ok(other) => CheckResult {
            status: CheckStatus::Fail,
            name: name.to_string(),
            detail: format!("integrity check failed: {other}"),
        },
        Err(err) => CheckResult {
            status: CheckStatus::Fail,
            name: name.to_string(),
            detail: format!("integrity check error: {err}"),
        },
    }
}

fn read_sqlite_wal_header(path: &Path) -> Option<bool> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 20];
    file.read_exact(&mut header).ok()?;
    if &header[0..16] != b"SQLite format 3\0" {
        return None;
    }
    Some(header[18] == 2 && header[19] == 2)
}

fn encode_sqlite_uri_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23")
}

async fn check_http_optional(name: &str, url: &str, bearer_token: Option<&str>) -> CheckResult {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return CheckResult {
                status: CheckStatus::Warn,
                name: name.to_string(),
                detail: format!("http client error: {err}"),
            };
        }
    };

    let mut req = client.get(url);
    if let Some(tok) = bearer_token {
        req = req.bearer_auth(tok);
    }

    match req.send().await {
        Ok(resp) if resp.status().is_success() => CheckResult {
            status: CheckStatus::Ok,
            name: name.to_string(),
            detail: format!("reachable ({}, HTTP {})", url, resp.status().as_u16()),
        },
        Ok(resp) => CheckResult {
            status: CheckStatus::Warn,
            name: name.to_string(),
            detail: format!("responded HTTP {} at {}", resp.status().as_u16(), url),
        },
        Err(err) => CheckResult {
            status: CheckStatus::Warn,
            name: name.to_string(),
            detail: format!("unreachable ({url}): {err}"),
        },
    }
}

fn check_tailscale_serve(port: u16) -> CheckResult {
    let name = "service.tailscale_serve".to_string();
    match Command::new("tailscale").args(["serve", "status"]).output() {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let needle = format!(":{port}");
            if stdout.contains(&needle) {
                CheckResult {
                    status: CheckStatus::Ok,
                    name,
                    detail: format!("tailscale serve active on port {port}"),
                }
            } else {
                CheckResult {
                    status: CheckStatus::Warn,
                    name,
                    detail: format!("tailscale serve running, port {port} not listed"),
                }
            }
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            CheckResult {
                status: CheckStatus::Warn,
                name,
                detail: format!("tailscale serve status exited non-zero: {}", stderr.trim()),
            }
        }
        Err(_) => CheckResult {
            status: CheckStatus::Warn,
            name,
            detail: "tailscale CLI not found on PATH".to_string(),
        },
    }
}
