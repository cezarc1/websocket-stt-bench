//! Everything a flush does off the socket: the inference call, and the
//! shared state the `cache` and `other_session` mutants need.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use stt_stub::fingerprint64;
use tokio::{sync::oneshot, time::Instant};

use super::wire::InferFields;

pub const CPU_PASSES_HEADER: &str = "x-cpu-passes";

/// Why a batch produced an error frame instead of a partial. Stage and kind
/// use the wire spelling shared by every gateway.
#[derive(Debug)]
pub struct InferError {
    pub stage: &'static str,
    pub kind: &'static str,
    pub message: String,
    pub status: Option<u16>,
    pub retryable: bool,
    pub elapsed_ms: f64,
}

/// Round-robin pool of HTTP/2 clients. Each `reqwest::Client` multiplexes
/// its requests over one connection, so the pool size bounds how many
/// connections share the simulator's per-connection stream limit.
pub struct InferClient {
    clients: Vec<reqwest::Client>,
    next: AtomicUsize,
    url: String,
    cpu_passes: String,
}

impl InferClient {
    pub fn new(
        base_url: &str,
        clients: usize,
        cpu_passes: u32,
        timeout: Duration,
        http2_prior_knowledge: bool,
    ) -> anyhow::Result<Self> {
        let clients = (0..clients.max(1))
            .map(|_| {
                let mut builder = reqwest::Client::builder()
                    .pool_idle_timeout(Duration::from_secs(60))
                    .connect_timeout(Duration::from_secs(1))
                    .timeout(timeout);
                if http2_prior_knowledge {
                    builder = builder
                        .http2_prior_knowledge()
                        .http2_keep_alive_interval(Duration::from_secs(15))
                        .http2_keep_alive_while_idle(true);
                }
                builder.build().context("build inference client")
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(Self {
            clients,
            next: AtomicUsize::new(0),
            url: format!("{}/infer", base_url.trim_end_matches('/')),
            cpu_passes: cpu_passes.to_string(),
        })
    }

    pub async fn infer(&self, body: Vec<u8>) -> Result<InferFields, InferError> {
        let started = Instant::now();
        let fail = |stage, kind, message: String, status, retryable| InferError {
            stage,
            kind,
            message,
            status,
            retryable,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        };
        let client = &self.clients[self.next.fetch_add(1, Ordering::Relaxed) % self.clients.len()];
        let response = client
            .post(&self.url)
            .header(CPU_PASSES_HEADER, &self.cpu_passes)
            .body(body)
            .send()
            .await
            .map_err(|error| {
                let kind = if error.is_timeout() {
                    "timeout"
                } else {
                    "connection_reset"
                };
                fail("inference_request", kind, error.to_string(), None, true)
            })?;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            let (kind, retryable) = match status {
                429 => ("http_429", true),
                500..600 => ("http_5xx", true),
                _ => ("http_5xx", false),
            };
            return Err(fail(
                "inference_request",
                kind,
                format!("inference returned status {status}"),
                Some(status),
                retryable,
            ));
        }
        response.json().await.map_err(|error| {
            // The body is read here, so the request timeout can fire here too.
            if error.is_timeout() {
                fail(
                    "inference_request",
                    "timeout",
                    error.to_string(),
                    Some(status),
                    true,
                )
            } else {
                fail(
                    "inference_response_parse",
                    "parse_error",
                    error.to_string(),
                    Some(status),
                    false,
                )
            }
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Plain data behind every lock here; a poisoned guard is still usable.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const CACHE_FORMAT: &str = "stt-refgw-cache/1";

/// Batch body → inference response.
pub type CacheKey = (u64, u64);

#[derive(Serialize, Deserialize)]
struct CacheFile {
    format: String,
    entries: Vec<(u64, u64, InferFields)>,
}

/// The `cache` mutant's store: in memory, mirrored to a file so a second
/// process (a second run) starts warm.
pub struct Cache {
    map: Mutex<HashMap<CacheKey, InferFields>>,
    dirty: AtomicBool,
    path: Option<PathBuf>,
}

impl Cache {
    /// Load `path` if it exists; a missing file is an empty cache.
    pub fn load(path: Option<&Path>) -> anyhow::Result<Self> {
        let mut map = HashMap::new();
        if let Some(path) = path
            && path.exists()
        {
            let raw = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
            let file: CacheFile = serde_json::from_slice(&raw)
                .with_context(|| format!("parse {}", path.display()))?;
            anyhow::ensure!(
                file.format == CACHE_FORMAT,
                "{}: unknown cache format {:?}",
                path.display(),
                file.format
            );
            map.extend(
                file.entries
                    .into_iter()
                    .map(|(fingerprint, len, fields)| ((fingerprint, len), fields)),
            );
        }
        Ok(Self {
            map: Mutex::new(map),
            dirty: AtomicBool::new(false),
            path: path.map(Path::to_path_buf),
        })
    }

    pub fn key(body: &[u8]) -> CacheKey {
        (fingerprint64(body), body.len() as u64)
    }

    pub fn get(&self, key: CacheKey) -> Option<InferFields> {
        lock(&self.map).get(&key).cloned()
    }

    pub fn put(&self, key: CacheKey, fields: InferFields) {
        lock(&self.map).insert(key, fields);
        self.dirty.store(true, Ordering::Release);
    }

    pub fn entries(&self) -> usize {
        lock(&self.map).len()
    }

    /// Write the cache file if anything changed since the last write.
    /// Atomic (temp file + rename), so a kill mid-write keeps the old file.
    pub fn persist(&self) -> anyhow::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let mut entries: Vec<_> = lock(&self.map)
            .iter()
            .map(|(&(fingerprint, len), fields)| (fingerprint, len, fields.clone()))
            .collect();
        entries.sort_unstable_by_key(|&(fingerprint, len, _)| (fingerprint, len));
        let file = CacheFile {
            format: CACHE_FORMAT.to_owned(),
            entries,
        };
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let result = serde_json::to_vec(&file)
            .context("serialize cache")
            .and_then(|raw| std::fs::write(&tmp, raw).context("write cache temp file"))
            .and_then(|()| std::fs::rename(&tmp, path).context("rename cache file"));
        if result.is_err() {
            self.dirty.store(true, Ordering::Release);
        }
        result.with_context(|| format!("persist {}", path.display()))
    }
}

struct Offer {
    id: u64,
    fields: InferFields,
    reply: oneshot::Sender<InferFields>,
}

/// Where two connections exchange inference results (`other_session`). One
/// result waits in the slot; the next arrival takes it and leaves its own.
#[derive(Default)]
pub struct SwapDesk {
    slot: Mutex<Option<Offer>>,
    next_id: AtomicU64,
}

impl SwapDesk {
    /// Trade `mine` for another connection's result. Returns the other
    /// result and `true`, or `mine` and `false` if no partner showed up
    /// within `wait`.
    pub async fn swap(&self, mine: InferFields, wait: Duration) -> (InferFields, bool) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, mut theirs) = oneshot::channel();
        {
            let mut slot = lock(&self.slot);
            if let Some(offer) = slot.take() {
                // A dead partner (its connection closed while waiting) still
                // leaves us holding another session's result.
                let _ = offer.reply.send(mine);
                return (offer.fields, true);
            }
            *slot = Some(Offer {
                id,
                fields: mine.clone(),
                reply,
            });
        }
        if let Ok(Ok(fields)) = tokio::time::timeout(wait, &mut theirs).await {
            return (fields, true);
        }
        let withdrawn = {
            let mut slot = lock(&self.slot);
            let ours = slot.as_ref().is_some_and(|offer| offer.id == id);
            if ours {
                *slot = None;
            }
            ours
        };
        if withdrawn {
            return (mine, false);
        }
        // Taken between the timeout and the lock: the reply is on its way.
        match theirs.await {
            Ok(fields) => (fields, true),
            Err(_) => (mine, false),
        }
    }
}

/// Process-wide counters, printed on shutdown so a smoke run can confirm the
/// mutant actually fired.
#[derive(Default)]
pub struct Stats {
    pub connections: AtomicU64,
    pub flushes: AtomicU64,
    pub inference_calls: AtomicU64,
    pub inference_errors: AtomicU64,
    pub local_computes: AtomicU64,
    pub cache_hits: AtomicU64,
    pub swaps: AtomicU64,
    pub stale_replies: AtomicU64,
    pub dropped_frames: AtomicU64,
    pub silenced_connections: AtomicU64,
    pub overlapping_flushes: AtomicU64,
}

impl Stats {
    pub fn bump(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> serde_json::Value {
        let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        serde_json::json!({
            "connections": get(&self.connections),
            "flushes": get(&self.flushes),
            "inference_calls": get(&self.inference_calls),
            "inference_errors": get(&self.inference_errors),
            "local_computes": get(&self.local_computes),
            "cache_hits": get(&self.cache_hits),
            "swaps": get(&self.swaps),
            "stale_replies": get(&self.stale_replies),
            "dropped_frames": get(&self.dropped_frames),
            "silenced_connections": get(&self.silenced_connections),
            "overlapping_flushes": get(&self.overlapping_flushes),
        })
    }
}
