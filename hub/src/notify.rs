use std::time::Duration;

use anyhow::{Result, anyhow};
use chrono::{DateTime, NaiveTime, Utc};
use serde_json::json;

use crate::config::{AccountConfig, ApprovalMode, Config, IntegrationsConfig};
use crate::db::AccountDb;
use crate::models::{Approval, ApprovalGate, Job, OutboxEvent, PushSubscription};
use crate::push::{PushSendOutcome, VapidKeyPair, send_web_push};

#[derive(Debug, Clone)]
pub struct NotificationMessage {
    pub title: String,
    pub body: String,
    pub deep_link_path: String,
    pub event_type: String,
    pub entity_id: String,
    pub outbox_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryChannel {
    WebPush,
    TelegramFallback,
    Skipped,
    Failed,
}

#[derive(Debug, Clone)]
pub struct NotificationDeliverySummary {
    pub channel: DeliveryChannel,
    pub push_attempted: usize,
    pub push_succeeded: usize,
    pub push_expired: usize,
    pub fallback_sent: bool,
    pub error: Option<String>,
}

/// Events worth interrupting the user for. Routine, user-initiated changes (stage moves,
/// decisions the user just made) must stay silent or the channel turns into noise.
pub fn is_priority_event(event_type: &str) -> bool {
    matches!(
        event_type,
        "approval.created" | "chat.agent_message" | "schedule.reminder" | "alert.critical"
    )
}

/// Title and body of an approval notification. On a locked phone this is all the user gets to
/// decide whether to open the app, so it names the job instead of carrying ids.
pub fn approval_prompt(
    approval: &Approval,
    job: Option<&Job>,
    approval_mode: ApprovalMode,
) -> (String, String) {
    let is_cv_ready = approval
        .payload_json
        .get("kind")
        .and_then(|v| v.as_str())
        == Some("cv_ready");
    let title = match (approval_mode, approval.gate, is_cv_ready) {
        (ApprovalMode::CurationOnly, ApprovalGate::Prepare, true) => "Currículo ATS pronto",
        (ApprovalMode::CurationOnly, ApprovalGate::Prepare, false) => "Nova vaga para avaliar",
        (_, ApprovalGate::Prepare, _) => "Preparar o pacote?",
        (_, ApprovalGate::Submit, _) => "Enviar a candidatura?",
        (_, ApprovalGate::Message, _) => "Aprovar a mensagem?",
    };
    let mut body = match job {
        Some(job) => format!("{} · {}", job.company, job.title),
        None => format!("Vaga {}", approval.job_id),
    };
    if approval.revision_number > 1 {
        body.push_str(&format!(" (Rev. {})", approval.revision_number));
    }
    (title.to_string(), body)
}

/// Critical events bypass quiet hours.
pub fn is_critical_event(event_type: &str) -> bool {
    matches!(event_type, "schedule.reminder" | "alert.critical")
}

/// True when `now` falls inside the subscription's local quiet window (wraps midnight).
pub fn in_quiet_hours(sub: &PushSubscription, now: DateTime<Utc>) -> bool {
    let (Some(start), Some(end)) = (
        sub.quiet_hours_start.as_deref(),
        sub.quiet_hours_end.as_deref(),
    ) else {
        return false;
    };
    let (Ok(start), Ok(end)) = (
        NaiveTime::parse_from_str(start, "%H:%M"),
        NaiveTime::parse_from_str(end, "%H:%M"),
    ) else {
        return false;
    };
    let local =
        (now + chrono::Duration::minutes(i64::from(sub.quiet_hours_utc_offset_minutes))).time();
    if start == end {
        false
    } else if start < end {
        local >= start && local < end
    } else {
        local >= start || local < end
    }
}

/// Spawns asynchronous Web Push delivery with automatic fallback to Telegram
/// (Spec 5.2 Scenario 1: if Web Push succeeds with 2xx, Telegram is suppressed;
/// if there are 0 active subscriptions or all push attempts fail, Telegram runs).
pub fn dispatch_notification(
    config: &Config,
    account: &AccountConfig,
    account_db: AccountDb,
    notification: NotificationMessage,
) {
    let integrations = config.integrations.clone();
    let public_url = config.server.public_url.clone();
    let account = account.clone();
    tokio::spawn(async move {
        let _ = dispatch_notification_now(
            &integrations,
            public_url.as_deref(),
            &account,
            account_db,
            notification,
        )
        .await;
    });
}

/// Executes Web Push delivery with 1 retry on transient failures and falls back
/// to Telegram when no subscription succeeds.
pub async fn dispatch_notification_now(
    integrations: &IntegrationsConfig,
    public_url: Option<&str>,
    account: &AccountConfig,
    account_db: AccountDb,
    notification: NotificationMessage,
) -> NotificationDeliverySummary {
    dispatch_notification_at(
        integrations,
        public_url,
        account,
        account_db,
        notification,
        Utc::now(),
    )
    .await
}

/// Same as [`dispatch_notification_now`] with an explicit clock, used to evaluate quiet hours.
pub async fn dispatch_notification_at(
    integrations: &IntegrationsConfig,
    public_url: Option<&str>,
    account: &AccountConfig,
    account_db: AccountDb,
    notification: NotificationMessage,
    now: DateTime<Utc>,
) -> NotificationDeliverySummary {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            let msg = err.to_string();
            if let Some(ref oid) = notification.outbox_id {
                let _ = account_db.record_outbox_delivery_attempt(oid, Some(&msg));
            }
            return NotificationDeliverySummary {
                channel: DeliveryChannel::Failed,
                push_attempted: 0,
                push_succeeded: 0,
                push_expired: 0,
                fallback_sent: false,
                error: Some(msg),
            };
        }
    };

    let mut push_attempted = 0usize;
    let mut push_succeeded = 0usize;
    let mut push_expired = 0usize;
    let mut last_push_err: Option<String> = None;

    let vapid_key = integrations
        .vapid_private_key_file
        .as_deref()
        .and_then(|path| match VapidKeyPair::load_from_file(path) {
            Ok(kp) => Some(kp),
            Err(err) => {
                tracing::warn!(account = %account.id, error = %err, "failed to load VAPID key; falling back");
                None
            }
        });

    let all_active_subs = account_db.list_push_subscriptions(true).unwrap_or_default();
    // Non-critical notifications skip devices that are inside their quiet window.
    let critical = is_critical_event(&notification.event_type);
    let active_subs: Vec<PushSubscription> = all_active_subs
        .iter()
        .filter(|sub| critical || !in_quiet_hours(sub, now))
        .cloned()
        .collect();
    if !all_active_subs.is_empty() && active_subs.is_empty() {
        // Every device is asleep: stay silent on Telegram too instead of waking the user there.
        return NotificationDeliverySummary {
            channel: DeliveryChannel::Skipped,
            push_attempted: 0,
            push_succeeded: 0,
            push_expired: 0,
            fallback_sent: false,
            error: None,
        };
    }

    if let Some(ref vapid) = vapid_key
        && !active_subs.is_empty()
    {
        let subject = integrations
            .vapid_subject
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(public_url)
            .unwrap_or("mailto:ops@example.com");
        let retry_delay = Duration::from_millis(integrations.push_retry_delay_ms.unwrap_or(5_000));
        let full_url = build_deep_link(public_url, &notification.deep_link_path);

        for sub in &active_subs {
            push_attempted += 1;
            let body_text = if sub.preview_mode == "discreet" {
                "Há novidades no Career Hub".to_string()
            } else {
                notification.body.clone()
            };
            let payload_bytes = serde_json::to_vec(&json!({
                "title": notification.title,
                "body": body_text,
                "url": full_url,
                "deep_link_path": notification.deep_link_path,
                "event_type": notification.event_type,
                "entity_id": notification.entity_id,
            }))
            .unwrap_or_default();

            let mut outcome = send_web_push(
                &client,
                vapid,
                subject,
                &sub.endpoint,
                &sub.p256dh,
                &sub.auth,
                &payload_bytes,
            )
            .await;

            // Spec 5.2: single retry on transient failure before falling back to Telegram.
            if matches!(outcome, PushSendOutcome::RetryableFailure(_)) {
                if !retry_delay.is_zero() {
                    tokio::time::sleep(retry_delay).await;
                }
                outcome = send_web_push(
                    &client,
                    vapid,
                    subject,
                    &sub.endpoint,
                    &sub.p256dh,
                    &sub.auth,
                    &payload_bytes,
                )
                .await;
            }

            match outcome {
                PushSendOutcome::Delivered(_) => {
                    push_succeeded += 1;
                }
                PushSendOutcome::Expired(code) => {
                    push_expired += 1;
                    let reason = format!("push subscription expired (HTTP {code})");
                    let _ = account_db.mark_push_subscription_expired(&sub.id, &reason);
                    last_push_err = Some(reason);
                }
                PushSendOutcome::RetryableFailure(err) | PushSendOutcome::PermanentFailure(err) => {
                    let _ = account_db.record_push_subscription_error(&sub.id, &err);
                    last_push_err = Some(err);
                }
            }
        }

        if push_succeeded > 0 {
            if let Some(ref oid) = notification.outbox_id {
                let _ = account_db.record_outbox_delivery_attempt(oid, None);
            }
            return NotificationDeliverySummary {
                channel: DeliveryChannel::WebPush,
                push_attempted,
                push_succeeded,
                push_expired,
                fallback_sent: false,
                error: None,
            };
        }
    }

    // Fallback to Telegram Bot API when Web Push has 0 subscriptions or every attempt failed.
    let tg_result = send_telegram_fallback(
        &client,
        integrations,
        public_url,
        account,
        &account_db,
        &notification,
        last_push_err.as_deref(),
    )
    .await;

    match tg_result {
        TelegramFallbackOutcome::Sent => NotificationDeliverySummary {
            channel: DeliveryChannel::TelegramFallback,
            push_attempted,
            push_succeeded,
            push_expired,
            fallback_sent: true,
            error: last_push_err,
        },
        TelegramFallbackOutcome::Skipped => NotificationDeliverySummary {
            channel: DeliveryChannel::Skipped,
            push_attempted,
            push_succeeded,
            push_expired,
            fallback_sent: false,
            error: last_push_err,
        },
        TelegramFallbackOutcome::Failed(err) => NotificationDeliverySummary {
            channel: DeliveryChannel::Failed,
            push_attempted,
            push_succeeded,
            push_expired,
            fallback_sent: false,
            error: Some(err),
        },
    }
}

/// Routes a persisted outbox event to Web Push / Telegram, but only when it is a priority
/// event; routine events (stage moves, decisions) are recorded without notifying anyone.
pub fn maybe_dispatch_telegram_fallback(
    config: &Config,
    account: &AccountConfig,
    account_db: AccountDb,
    event: OutboxEvent,
) {
    if !is_priority_event(&event.event_type) {
        return;
    }
    let integrations = config.integrations.clone();
    let public_url = config.server.public_url.clone();
    let account = account.clone();
    let notification = NotificationMessage {
        title: format!("Career Hub ({})", event.event_type),
        body: format!("{} (entity: {})", event.event_type, event.entity_id),
        deep_link_path: "/aprovacoes".to_string(),
        event_type: event.event_type,
        entity_id: event.entity_id,
        outbox_id: Some(event.id),
    };
    tokio::spawn(async move {
        let _ = dispatch_notification_now(
            &integrations,
            public_url.as_deref(),
            &account,
            account_db,
            notification,
        )
        .await;
    });
}

/// Sends a single dead-man's switch heartbeat ping to an external monitor (Spec 5.2 Scenario 3).
pub async fn send_deadman_ping(client: &reqwest::Client, ping_url: &str) -> Result<u16> {
    let resp = client
        .get(ping_url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| anyhow!("dead-man ping failed: {}", e.without_url()))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Err(anyhow!("dead-man monitor returned HTTP {status}"));
    }
    Ok(status)
}

/// Spawns a periodic dead-man's switch ping task when `deadman_ping_url` is configured.
pub fn spawn_deadman_heartbeat(
    ping_url: String,
    interval_secs: u64,
) -> tokio::task::JoinHandle<()> {
    let interval = Duration::from_secs(interval_secs.max(30));
    tokio::spawn(async move {
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
        else {
            return;
        };
        let mut ticker = tokio::time::interval(interval);
        loop {
            ticker.tick().await;
            if let Err(err) = send_deadman_ping(&client, &ping_url).await {
                tracing::warn!(error = %err, "dead-man heartbeat ping failed");
            }
        }
    })
}

enum TelegramFallbackOutcome {
    Sent,
    Skipped,
    Failed(String),
}

async fn send_telegram_fallback(
    client: &reqwest::Client,
    integrations: &IntegrationsConfig,
    public_url: Option<&str>,
    account: &AccountConfig,
    account_db: &AccountDb,
    notification: &NotificationMessage,
    push_error: Option<&str>,
) -> TelegramFallbackOutcome {
    let Some(chat_id) = account
        .fallback_telegram_chat_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
    else {
        return TelegramFallbackOutcome::Skipped;
    };

    let Some(token_path) = integrations.telegram_bot_token_file.clone() else {
        return TelegramFallbackOutcome::Skipped;
    };

    let api_base = integrations
        .telegram_api_base
        .clone()
        .unwrap_or_else(|| "https://api.telegram.org".to_string());

    let token = match tokio::fs::read_to_string(&token_path).await {
        Ok(raw) => raw.trim().to_string(),
        Err(err) => {
            let msg = format!("failed to read telegram token file: {err}");
            tracing::warn!(account = %account.id, error = %msg, "telegram fallback skipped");
            if let Some(ref oid) = notification.outbox_id {
                let _ = account_db.record_outbox_delivery_attempt(oid, Some(&msg));
            }
            return TelegramFallbackOutcome::Failed(msg);
        }
    };
    if token.is_empty() {
        return TelegramFallbackOutcome::Skipped;
    }

    let url = format!(
        "{}/bot{}/sendMessage",
        api_base.trim_end_matches('/'),
        token
    );
    let deep_link = build_deep_link(public_url, &notification.deep_link_path);
    let mut text = notification.title.clone();
    if !notification.body.is_empty() && !notification.body.contains(&notification.entity_id) {
        let preview: String = notification.body.chars().take(180).collect();
        text.push_str(&format!("\n{preview}"));
    }
    if !deep_link.is_empty() {
        text.push_str(&format!("\n{deep_link}"));
    }
    text.push_str(&format!(
        "\n[career-hub:{}] {}",
        account.id, notification.event_type
    ));
    if push_error.is_some() {
        text.push_str("\n(Web Push failed; check subscription in Hub settings)");
    }

    let result = client
        .post(&url)
        .json(&json!({
            "chat_id": chat_id,
            "text": text,
            "disable_web_page_preview": true
        }))
        .send()
        .await;

    match result {
        Ok(resp) if resp.status().is_success() => {
            if let Some(ref oid) = notification.outbox_id {
                let _ = account_db.record_outbox_delivery_attempt(oid, None);
            }
            TelegramFallbackOutcome::Sent
        }
        Ok(resp) => {
            let err = format!("telegram webhook returned HTTP {}", resp.status());
            tracing::warn!(account = %account.id, error = %err, "telegram fallback failed");
            if let Some(ref oid) = notification.outbox_id {
                let _ = account_db.record_outbox_delivery_attempt(oid, Some(&err));
            }
            TelegramFallbackOutcome::Failed(err)
        }
        Err(err) => {
            // The request URL embeds the bot token; `without_url` keeps it out of
            // logs, `outbox.last_error` and API responses.
            let msg = err.without_url().to_string();
            tracing::warn!(account = %account.id, error = %msg, "telegram fallback failed");
            if let Some(ref oid) = notification.outbox_id {
                let _ = account_db.record_outbox_delivery_attempt(oid, Some(&msg));
            }
            TelegramFallbackOutcome::Failed(msg)
        }
    }
}

fn build_deep_link(public_url: Option<&str>, path: &str) -> String {
    let Some(base) = public_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let clean_base = base.trim_end_matches('/');
    let clean_path = path.trim_start_matches('/');
    format!("{clean_base}/{clean_path}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ApprovalStatus;

    #[test]
    fn approval_prompt_distinguishes_curation_and_cv_ready() {
        let mut ap = Approval {
            id: "a1".into(),
            job_id: "j1".into(),
            gate: ApprovalGate::Prepare,
            revision_id: "r1".into(),
            revision_number: 1,
            payload_json: json!({ "summary": "Nova vaga" }),
            status: ApprovalStatus::Pending,
            decided_at: None,
            decided_by: None,
            decision_note: None,
            created_at: "2026-12-24T10:00:00Z".into(),
            updated_at: "2026-12-24T10:00:00Z".into(),
        };
        let (title, _) = approval_prompt(&ap, None, ApprovalMode::CurationOnly);
        assert_eq!(title, "Nova vaga para avaliar");

        ap.payload_json = json!({ "kind": "cv_ready", "summary": "CV pronto" });
        let (title_cv, _) = approval_prompt(&ap, None, ApprovalMode::CurationOnly);
        assert_eq!(title_cv, "Currículo ATS pronto");
    }
}
