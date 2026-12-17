pub mod api;
pub mod ats;
pub mod auth;
pub mod config;
pub mod db;
pub mod doctor;
pub mod dossier;
pub mod error;
pub mod importer;
pub mod models;
pub mod notify;
pub mod push;
pub mod radio;
pub mod voice;
pub mod voice_notes;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

use crate::config::Config;
use crate::db::{AccountDb, HubDb};
use crate::error::{AppError, AppResult};
use crate::voice::{LiveKitBridgeTransport, StubWebRtcTransport};

#[derive(Debug, Clone, Serialize)]
pub struct RealtimeEvent {
    pub event: String,
    pub thread_id: Option<String>,
    pub payload: Value,
}

#[derive(Debug)]
struct AccountRealtime {
    tx: broadcast::Sender<RealtimeEvent>,
    active_user_streams: Arc<AtomicUsize>,
}

/// Drops decrements the account's active SSE stream count so push suppression
/// stays accurate even if a client disconnects abruptly.
pub struct StreamPresenceGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for StreamPresenceGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub hub_db: HubDb,
    account_dbs: Arc<HashMap<String, AccountDb>>,
    realtime: Arc<HashMap<String, AccountRealtime>>,
    pub voice_bridge: Arc<dyn LiveKitBridgeTransport>,
}

impl AppState {
    pub fn initialize(config: Config) -> Result<Self> {
        Self::initialize_with_bridge(config, Arc::new(StubWebRtcTransport::new()))
    }

    pub fn initialize_with_bridge(
        config: Config,
        voice_bridge: Arc<dyn LiveKitBridgeTransport>,
    ) -> Result<Self> {
        config.validate()?;
        let hub_db = HubDb::new(config.hub_db_path())?;
        let mut account_dbs = HashMap::new();
        let mut realtime = HashMap::new();
        for acc in &config.accounts {
            let db = AccountDb::new(config.account_db_path(&acc.id), acc.id.clone())?;
            account_dbs.insert(acc.id.clone(), db);
            let (tx, _) = broadcast::channel(256);
            realtime.insert(
                acc.id.clone(),
                AccountRealtime {
                    tx,
                    active_user_streams: Arc::new(AtomicUsize::new(0)),
                },
            );
        }
        Ok(Self {
            config: Arc::new(config),
            hub_db,
            account_dbs: Arc::new(account_dbs),
            realtime: Arc::new(realtime),
            voice_bridge,
        })
    }

    pub fn account_db(&self, account_id: &str) -> AppResult<AccountDb> {
        self.account_dbs
            .get(account_id)
            .cloned()
            .ok_or_else(|| AppError::Forbidden(format!("unknown account '{account_id}'")))
    }

    pub fn publish_event(
        &self,
        account_id: &str,
        event: &str,
        thread_id: Option<String>,
        payload: Value,
    ) {
        if let Some(rt) = self.realtime.get(account_id) {
            let _ = rt.tx.send(RealtimeEvent {
                event: event.to_string(),
                thread_id,
                payload,
            });
        }
    }

    pub fn subscribe_events(
        &self,
        account_id: &str,
        track_presence: bool,
    ) -> AppResult<(
        broadcast::Receiver<RealtimeEvent>,
        Option<StreamPresenceGuard>,
    )> {
        let rt = self
            .realtime
            .get(account_id)
            .ok_or_else(|| AppError::Forbidden(format!("unknown account '{account_id}'")))?;
        let guard = if track_presence {
            rt.active_user_streams.fetch_add(1, Ordering::SeqCst);
            Some(StreamPresenceGuard {
                counter: Arc::clone(&rt.active_user_streams),
            })
        } else {
            None
        };
        Ok((rt.tx.subscribe(), guard))
    }

    pub fn active_user_stream_count(&self, account_id: &str) -> usize {
        self.realtime
            .get(account_id)
            .map(|rt| rt.active_user_streams.load(Ordering::SeqCst))
            .unwrap_or(0)
    }
}
