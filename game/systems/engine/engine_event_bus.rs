//! Engine event bus (`game/systems/engine/engine_event_bus.rs`).
//!
//! Rust port of the Python central command bus (`game/core/bus.py`).
//! Systems "shout into the void" via [`EventBus::emit`] / [`EventBus::post`];
//! other systems listen via [`EventBus::subscribe`]. Nobody imports anybody —
//! the bus is the only shared dependency:
//!
//! ```rust,ignore
//! // ignore: doctests linking `mtt_game` can't build here — Bevy ships
//! // staticlibs that rustdoc can't link (pre-existing workspace quirk).
//! // Covered by the unit tests below instead.
//! use mtt_game::engine::engine_event_bus::EventBus;
//! use serde_json::json;
//!
//! let bus = EventBus::new();
//! bus.subscribe("player.move", |e| println!("{}", e.topic), 0, false).unwrap();
//! bus.emit("player.move", json!({"player_id": 1}), "system", false).unwrap();
//! ```
//!
//! ## Feature parity with `game/core/bus.py`
//!
//! - Exact + wildcard topics: `*` = one segment, `**` = any remainder.
//!   `player.*` matches `player.move`, not `player.move.fast`;
//!   `player.**` matches everything under `player`; `**` matches all.
//! - Priorities: higher runs first; ties break by subscribe order.
//! - One panicking listener never crashes [`EventBus::emit`] / [`EventBus::drain`]
//!   (warn + continue, mirroring Python's warn-and-continue on exceptions).
//! - Deferred delivery: [`EventBus::post`] enqueues, [`EventBus::drain`] delivers
//!   FIFO (for fixed ticks). Posts made during a drain wait for the next drain.
//! - Sticky events: latest event per exact topic replays to late subscribers
//!   that opt in with `receive_sticky = true`.
//! - History ring buffer (256) with query + [`EventBus::replay`] for debugging.
//! - XML event definitions in `data/bus_events.xml` (warn-only validation:
//!   mismatches warn but delivery always proceeds).
//!
//! ## Extensibility (the rats-nest contract)
//!
//! New gameplay systems connect through the bus without importing each other:
//! emitters get an [`EventBus::event_sink`] closure, listeners `subscribe`.
//! To keep old systems working as topics evolve:
//!
//! - Topics are `domain.entity.verb` (e.g. `bank.loan_created`). Never rename
//!   or delete a topic — deprecate it (`deprecated="true"`,
//!   `replaced-by="new.topic"`) and leave the old one emitting.
//! - New payload fields MUST be optional (`required="false"`). Bump the
//!   topic's `version="N"` on every change.
//! - Listeners MUST ignore unknown fields; emitters MUST fill every required
//!   field and SHOULD fill optional ones they know.
//! - [`check_compatibility`] machine-checks two registry snapshots for these
//!   rules — run it in tests/CI before shipping a `bus_events.xml` change.
//! - Hot per-frame topics (e.g. a future `game.tick`) should set an opt-in
//!   spam guard via [`EventBus::set_rate_limit`], and bridges should stay
//!   narrow (`player.**`, never `**`) so one chatty system can't drown the rest.
//! - [`EventBus::history_latest`] returns the *newest* N matches (dashboards,
//!   late joiners); [`EventBus::history`] keeps the legacy oldest-N order.
//! - [`EventBus::once`] subscribes for exactly one delivery (requests,
//!   handshakes) without manual unsubscribe bookkeeping.
//!
//! ## Deliberate improvements over the Python version
//!
//! - **Explicit instance, no hidden global.** Python keeps module-global state
//!   (`_reset_for_tests` needed for isolation). Here [`EventBus`] owns its
//!   state; tests just build a fresh one. A process-wide [`global`] singleton
//!   with free-function shims exists only for easy porting of old call sites.
//! - **ID-based unsubscribe.** Python removes by callback identity, which is
//!   fragile with closures/lambdas. Here [`EventBus::subscribe`] returns a
//!   [`SubscriptionId`]; [`EventBus::unsubscribe`] removes exactly that row.
//!   [`SubscriptionGuard`] additionally unsubscribes automatically on drop.
//! - **Injectable warn handler.** Python imports the orchestrator for warnings
//!   with a print fallback. Here the handler is a constructor argument
//!   (defaults to `eprintln!`), defaulting to never crashing the caller.
//! - **No monkey-patching for ECS.** Python's `attach_world` wraps World methods
//!   on the instance. Rust ECS systems will call the `emit_ecs_*` helpers
//!   directly instead — see [`EventBus::emit_ecs_entity_created`] etc.
//! - **Generic output bridge.** Python forwards into `game.core.output`.
//!   Here [`EventBus::bridge`] forwards matching events into any caller-supplied
//!   sink, since `mtt_game` has no output system yet.
//! - **Payload is `serde_json::Value`.** This matches the Python "JSON-like"
//!   contract and gives cheap deep clones for history / replay snapshots.
//!
//! ## Not ported (nothing to hook into yet)
//!
//! - `bus.*` dashboard commands (no command registry in `mtt_game` yet).
//! - `WorldBusSystem` (no Rust ECS in `mtt_game` yet — use `emit_ecs_tick`
//!   from your world's update loop when it exists).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, OnceLock};

use chrono::SecondsFormat;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// JSON-like event payload (mirrors Python's "dict/str/num/bool/list" contract).
pub type Payload = serde_json::Value;

/// Handle returned by [`EventBus::subscribe`]; pass to [`EventBus::unsubscribe`].
pub type SubscriptionId = u64;

/// Listener callback: receives the event by reference.
///
/// Must be `Send + Sync` so the bus stays thread-safe. Listeners may
/// re-enter the bus (emit/post/subscribe) — delivery snapshots subscribers
/// first and never holds the lock while calling out.
pub type Listener = Arc<dyn Fn(&Event) + Send + Sync + 'static>;

/// Warning sink for listener panics and warn-only validation failures.
/// Defaults to `eprintln!`; inject a collector in tests.
pub type WarnHandler = Arc<dyn Fn(String) + Send + Sync + 'static>;

/// Gameplay-system event sink: receives `(topic, payload)`.
///
/// Every gameplay sim (`game_time`, `bank_wallet`, `radio`, `vehicle`, …)
/// takes this exact shape for its event output and defaults it to a no-op.
/// Build one with [`EventBus::event_sink`] (or
/// [`bus_sink_for`](crate::bus::bus_sink_for) from Bevy code) and hand it
/// to each sim at startup — no imports between systems.
pub type BusSink = Arc<dyn Fn(&str, Payload) + Send + Sync + 'static>;

/// One bus delivery. `payload` should be JSON-like.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    /// Monotonic id, allocated in emit/post order (replays get fresh ids).
    pub event_id: u64,
    /// Lowercased topic, e.g. `player.move`.
    pub topic: String,
    /// JSON-like payload.
    pub payload: Payload,
    /// Who shouted, e.g. `system`, `bus.ecs`, `dashboard`.
    pub source: String,
    /// UTC RFC3339 timestamp of emit/post (replays stamp their redelivery).
    pub timestamp: String,
    /// True when stored as the latest sticky value for `topic`.
    pub sticky: bool,
    /// True when this delivery is a redelivery from [`EventBus::replay`].
    pub replay: bool,
    /// True when this event went through the deferred queue.
    pub queued: bool,
}

/// One expected payload field from `bus_events.xml`.
///
/// ## Extensibility contract (additive-only evolution)
///
/// - New fields MUST be `required = false` (old emitters keep working).
/// - Never rename, remove, or re-type an existing field — deprecate instead.
/// - Listeners MUST ignore unknown fields (so new emitters don't break them).
/// - See [`check_compatibility`] for the machine-checked version of these rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDef {
    /// Field name, e.g. `player_id`.
    pub name: String,
    /// One of `int | float | bool | str | list`.
    #[serde(default = "default_field_type")]
    pub field_type: String,
    /// True when the field must be present in dict payloads.
    #[serde(default)]
    pub required: bool,
    /// MTT version that introduced this field (docs only, e.g. `"1.2"`).
    #[serde(default)]
    pub since: String,
    /// True when new emitters should stop sending this field (old ones may
    /// continue; validation still applies while it is present).
    #[serde(default)]
    pub deprecated: bool,
}

/// Default field type when the XML omits `type=` (lenient authoring).
fn default_field_type() -> String {
    "str".to_string()
}

/// Known topic definition from `bus_events.xml` (docs + warn-only checks).
///
/// ## Extensibility contract (additive-only evolution)
///
/// - Never rename or remove a topic — mark it `deprecated` with `replaced_by`.
/// - New payload fields MUST be optional; bump `version` on every change.
/// - [`check_compatibility`] enforces this between two registry snapshots.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventDef {
    /// Lowercased topic, e.g. `player.move`.
    pub topic: String,
    /// Human description from `<description>`.
    #[serde(default)]
    pub description: String,
    /// Expected fields.
    #[serde(default)]
    pub fields: Vec<FieldDef>,
    /// Schema version, bumped on every change to this topic (default 1).
    #[serde(default = "default_def_version")]
    pub version: u32,
    /// MTT version that introduced this topic (docs only).
    #[serde(default)]
    pub since: String,
    /// True when new code should use [`EventDef::replaced_by`] instead.
    /// Old emitters/listeners keep working — removal is never allowed.
    #[serde(default)]
    pub deprecated: bool,
    /// Human reason for the deprecation (docs only).
    #[serde(default)]
    pub deprecated_reason: String,
    /// Replacement topic when [`EventDef::deprecated`] (docs only).
    #[serde(default)]
    pub replaced_by: String,
}

/// Default schema version for defs that predate versioning.
fn default_def_version() -> u32 {
    1
}

/// Diagnostics row for one subscription (mirrors Python's `list_subscriptions`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionInfo {
    /// Id returned by subscribe (also the unsubscribe key).
    pub id: SubscriptionId,
    /// Lowercased pattern, e.g. `player.**`.
    pub pattern: String,
    /// Higher runs first.
    pub priority: i64,
    /// Subscribe order (ties break by this, ascending).
    pub seq: u64,
    /// Best-effort listener name (`subscribe_named` sets it, else `<closure>`).
    pub name: String,
}

/// Errors for invalid topics / patterns. Validation mismatches are NOT errors
/// (warn-only, mirroring Python) — only empty/non-string topics and patterns fail.
/// [`BusError::RateLimited`] is only returned by [`EventBus::emit`] /
/// [`EventBus::post`] for topics with an explicit rate limit (see
/// [`EventBus::set_rate_limit`]) — it is never raised for unconfigured topics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusError {
    /// Topic was empty after trimming.
    InvalidTopic(String),
    /// Pattern was empty after trimming.
    InvalidPattern(String),
    /// Per-topic spam guard tripped (opt-in via `set_rate_limit`).
    RateLimited(String),
}

impl fmt::Display for BusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BusError::InvalidTopic(msg) => write!(f, "bus topic error: {msg}"),
            BusError::InvalidPattern(msg) => write!(f, "bus pattern error: {msg}"),
            BusError::RateLimited(msg) => write!(f, "bus rate limit: {msg}"),
        }
    }
}

impl std::error::Error for BusError {}

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

/// Maximum history entries (mirrors Python's `maxlen=256`).
pub const HISTORY_CAP: usize = 256;
/// Maximum entries returned by a single [`EventBus::history`] call.
pub const HISTORY_QUERY_MAX: usize = 500;
/// Default XML registry path, relative to the project root.
pub const DEFAULT_DEFS_PATH: &str = "data/bus_events.xml";

#[derive(Clone)]
struct Subscription {
    seq: u64,
    pattern: String,
    listener: Listener,
    priority: i64,
    name: String,
}

struct Inner {
    subscriptions: Vec<Subscription>,
    queue: VecDeque<Event>,
    history: VecDeque<Event>,
    sticky: HashMap<String, Event>,
    next_event_id: u64,
    next_seq: u64,
    defs: HashMap<String, EventDef>,
    defs_path: Option<String>,
    /// Opt-in per-topic spam guards: exact topic -> max emits per second.
    rate_limits: HashMap<String, u32>,
    /// Live windows for the guards above (exact topic -> current 1s window).
    rate_windows: HashMap<String, RateWindow>,
}

impl Inner {
    fn new() -> Self {
        Self {
            subscriptions: Vec::new(),
            queue: VecDeque::new(),
            history: VecDeque::with_capacity(HISTORY_CAP),
            sticky: HashMap::new(),
            next_event_id: 1,
            next_seq: 1,
            defs: HashMap::new(),
            defs_path: None,
            rate_limits: HashMap::new(),
            rate_windows: HashMap::new(),
        }
    }
}

/// One open 1-second counting window for a rate-limited topic.
#[derive(Debug, Clone, Copy)]
struct RateWindow {
    /// When the current window started.
    started: std::time::Instant,
    /// Events admitted in the current window.
    count: u32,
}

/// Central command bus. Owns all state; share via [`Arc`] when needed.
///
/// All methods take `&self` (interior mutability) and never hold the lock
/// while invoking listeners, so callbacks may re-enter the bus freely.
pub struct EventBus {
    inner: Mutex<Inner>,
    warn: WarnHandler,
}

impl fmt::Debug for EventBus {
    /// Best-effort summary (counts only — listeners and payloads excluded).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.inner.lock() {
            Ok(inner) => f
                .debug_struct("EventBus")
                .field("subscriptions", &inner.subscriptions.len())
                .field("queued", &inner.queue.len())
                .field("history", &inner.history.len())
                .field("sticky", &inner.sticky.len())
                .field("rate_limits", &inner.rate_limits.len())
                .field("next_event_id", &inner.next_event_id)
                .finish_non_exhaustive(),
            Err(_) => f.debug_struct("EventBus").finish_non_exhaustive(),
        }
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    /// Create a bus that warns via `eprintln!` (mirrors Python's print fallback).
    pub fn new() -> Self {
        Self::with_warn_handler(Arc::new(|msg: String| eprintln!("WARNING: {msg}")))
    }

    /// Create a bus with a custom warning sink (handy for tests / dashboards).
    pub fn with_warn_handler(warn: WarnHandler) -> Self {
        Self {
            inner: Mutex::new(Inner::new()),
            warn,
        }
    }

    /// Process-wide singleton for easy porting of Python call sites that used
    /// module-level `emit()` / `subscribe()`. Prefer explicit instances in new code.
    pub fn global() -> &'static EventBus {
        static GLOBAL: OnceLock<EventBus> = OnceLock::new();
        GLOBAL.get_or_init(EventBus::new)
    }

    fn warn(&self, message: String) {
        // Warning must never crash the caller (mirrors Python's try/print guard).
        let _ = catch_unwind(AssertUnwindSafe(|| (self.warn)(message)));
    }

    fn next_event_id_locked(inner: &mut Inner) -> u64 {
        let id = inner.next_event_id;
        inner.next_event_id = inner.next_event_id.saturating_add(1).max(1);
        id
    }

    fn push_history_locked(inner: &mut Inner, event: &Event) {
        if inner.history.len() >= HISTORY_CAP {
            inner.history.pop_front();
        }
        inner.history.push_back(event.clone());
    }

    fn matching_locked(inner: &Inner, topic: &str) -> Vec<Subscription> {
        let mut hits: Vec<Subscription> = inner
            .subscriptions
            .iter()
            .filter(|s| topic_matches(&s.pattern, topic))
            .cloned()
            .collect();
        hits.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.seq.cmp(&b.seq)));
        hits
    }

    fn deliver(&self, event: &Event, subs: &[Subscription]) {
        for sub in subs {
            let pattern = sub.pattern.clone();
            let topic = event.topic.clone();
            let listener = Arc::clone(&sub.listener);
            let event_clone = event.clone();
            // One bad listener warns and continues — never crashes emit/drain.
            if catch_unwind(AssertUnwindSafe(|| listener(&event_clone))).is_err() {
                self.warn(format!(
                    "Bus listener for '{pattern}' panicked on '{topic}' (continuing)"
                ));
            }
        }
    }

    // -- core pub/sub: immediate delivery -----------------------------------

    /// Listen for topics matching `pattern` (`*` / `**` wildcards allowed).
    ///
    /// `priority`: higher runs first; ties keep subscribe order.
    /// `receive_sticky`: immediately deliver matching stored sticky events
    /// (late-joiner catch-up, mirroring Python).
    /// Returns the [`SubscriptionId`] to pass to [`EventBus::unsubscribe`].
    pub fn subscribe(
        &self,
        pattern: &str,
        callback: impl Fn(&Event) + Send + Sync + 'static,
        priority: i64,
        receive_sticky: bool,
    ) -> Result<SubscriptionId, BusError> {
        self.subscribe_named("<closure>", pattern, callback, priority, receive_sticky)
    }

    /// [`EventBus::subscribe`] with a diagnostics name (mirrors Python's
    /// module/qualname introspection in `list_subscriptions`).
    pub fn subscribe_named(
        &self,
        name: &str,
        pattern: &str,
        callback: impl Fn(&Event) + Send + Sync + 'static,
        priority: i64,
        receive_sticky: bool,
    ) -> Result<SubscriptionId, BusError> {
        let pattern = normalize_pattern(pattern)?;
        let listener: Listener = Arc::new(callback);
        let (seq, pending) = {
            let mut inner = self.inner.lock().expect("bus lock poisoned");
            let seq = inner.next_seq;
            inner.next_seq = inner.next_seq.saturating_add(1).max(1);
            inner.subscriptions.push(Subscription {
                seq,
                pattern: pattern.clone(),
                listener,
                priority,
                name: name.to_string(),
            });
            // Snapshot matching sticky events for catch-up outside the lock.
            let mut pending: Vec<Event> = if receive_sticky {
                let mut keys: Vec<&String> = inner.sticky.keys().collect();
                keys.sort();
                keys.into_iter()
                    .filter(|t| topic_matches(&pattern, t))
                    .filter_map(|t| inner.sticky.get(t).cloned())
                    .collect()
            } else {
                Vec::new()
            };
            // Sort catch-up by (topic) for deterministic late-join order,
            // mirroring Python's sorted(_sticky.items()).
            pending.sort_by(|a, b| a.topic.cmp(&b.topic));
            (seq, pending)
        };
        for event in &pending {
            let sub_pattern = pattern.clone();
            if catch_unwind(AssertUnwindSafe(|| {
                let inner = self.inner.lock().expect("bus lock poisoned");
                inner
                    .subscriptions
                    .iter()
                    .find(|s| s.seq == seq)
                    .map(|s| Arc::clone(&s.listener))
            }))
            .map(|opt| {
                opt.map(|l| {
                    let _ = catch_unwind(AssertUnwindSafe(|| l(event)));
                })
            })
            .is_err()
            {
                self.warn(format!("Bus sticky catch-up for '{sub_pattern}' panicked"));
            }
        }
        Ok(seq)
    }

    /// Subscribe and get an RAII guard that unsubscribes on drop.
    /// Improvement over Python (which returns a plain closure).
    pub fn subscribe_guard(
        self: &Arc<Self>,
        pattern: &str,
        callback: impl Fn(&Event) + Send + Sync + 'static,
        priority: i64,
        receive_sticky: bool,
    ) -> Result<SubscriptionGuard, BusError> {
        let id = self.subscribe(pattern, callback, priority, receive_sticky)?;
        Ok(SubscriptionGuard {
            bus: Arc::clone(self),
            id: Some(id),
        })
    }

    /// Remove the subscription with this id. Returns true when one was removed.
    /// Improvement over Python: id-based (no fragile callback identity).
    pub fn unsubscribe(&self, id: SubscriptionId) -> bool {
        match self.inner.lock() {
            Ok(mut inner) => {
                let before = inner.subscriptions.len();
                inner.subscriptions.retain(|s| s.seq != id);
                inner.subscriptions.len() < before
            }
            Err(_) => false,
        }
    }

    /// Shout into the void: deliver to matching subscribers immediately.
    ///
    /// Unknown topics and payload mismatches against `data/bus_events.xml`
    /// only warn (graceful) — delivery always proceeds. Returns the event.
    ///
    /// When the topic has an opt-in spam guard (see
    /// [`EventBus::set_rate_limit`]) and the 1-second budget is spent, the
    /// event is dropped with a warning and [`BusError::RateLimited`] is
    /// returned instead (nothing is appended to history). Emitters on
    /// hot topics should handle this with `.ok()` rather than `unwrap()`.
    pub fn emit(
        &self,
        topic: &str,
        payload: Payload,
        source: &str,
        sticky: bool,
    ) -> Result<Event, BusError> {
        let topic = normalize_topic(topic)?;
        let src = normalize_source(source);
        // Spam guard first: dropped events never touch history/queue/sticky.
        if !self.admit_rate_locked(&topic) {
            self.warn(format!(
                "Bus emit '{topic}' dropped by rate limit (continuing)"
            ));
            return Err(BusError::RateLimited(format!(
                "topic '{topic}' exceeded its per-second budget"
            )));
        }
        let event = {
            let mut inner = self.inner.lock().expect("bus lock poisoned");
            let event = Event {
                event_id: Self::next_event_id_locked(&mut inner),
                topic: topic.clone(),
                payload,
                source: src,
                timestamp: now_iso(),
                sticky,
                replay: false,
                queued: false,
            };
            Self::push_history_locked(&mut inner, &event);
            if sticky {
                inner.sticky.insert(topic.clone(), event.clone());
            }
            event
        };
        // Warn-only validation (never blocks gameplay or dashboards).
        let (_, errors) = self.validate(&topic, &event.payload);
        if !errors.is_empty() {
            self.warn(format!(
                "Bus emit '{topic}' payload issue: {}",
                errors.join("; ")
            ));
        }
        let subs = {
            let inner = self.inner.lock().expect("bus lock poisoned");
            Self::matching_locked(&inner, &topic)
        };
        self.deliver(&event, &subs);
        Ok(event)
    }

    // -- deferred delivery: post now, drain on tick --------------------------

    /// Enqueue an event for later [`EventBus::drain`] (e.g. fixed-timestep ticks).
    /// Like [`EventBus::emit`] but delivery is deferred. Returns the queued event.
    ///
    /// Honors the same opt-in spam guard as [`EventBus::emit`]: when the
    /// budget is spent the post is dropped with [`BusError::RateLimited`].
    pub fn post(
        &self,
        topic: &str,
        payload: Payload,
        source: &str,
        sticky: bool,
    ) -> Result<Event, BusError> {
        let topic = normalize_topic(topic)?;
        let src = normalize_source(source);
        // Spam guard first: dropped events never touch history/queue/sticky.
        if !self.admit_rate_locked(&topic) {
            self.warn(format!(
                "Bus post '{topic}' dropped by rate limit (continuing)"
            ));
            return Err(BusError::RateLimited(format!(
                "topic '{topic}' exceeded its per-second budget"
            )));
        }
        let event = {
            let mut inner = self.inner.lock().expect("bus lock poisoned");
            let event = Event {
                event_id: Self::next_event_id_locked(&mut inner),
                topic: topic.clone(),
                payload,
                source: src,
                timestamp: now_iso(),
                sticky,
                replay: false,
                queued: true,
            };
            inner.queue.push_back(event.clone());
            Self::push_history_locked(&mut inner, &event);
            if sticky {
                inner.sticky.insert(topic.clone(), event.clone());
            }
            event
        };
        let (_, errors) = self.validate(&topic, &event.payload);
        if !errors.is_empty() {
            self.warn(format!(
                "Bus post '{topic}' payload issue: {}",
                errors.join("; ")
            ));
        }
        Ok(event)
    }

    /// Deliver queued events FIFO. Posts made during drain wait for next drain.
    /// Returns the number of events delivered.
    pub fn drain(&self, limit: Option<usize>) -> usize {
        let batch: Vec<Event> = {
            let mut inner = match self.inner.lock() {
                Ok(inner) => inner,
                Err(_) => return 0,
            };
            let mut n = inner.queue.len();
            if let Some(want) = limit {
                n = n.min(want);
            }
            (0..n).filter_map(|_| inner.queue.pop_front()).collect()
        };
        let count = batch.len();
        for event in &batch {
            let subs = {
                let inner = match self.inner.lock() {
                    Ok(inner) => inner,
                    Err(_) => continue,
                };
                Self::matching_locked(&inner, &event.topic)
            };
            self.deliver(event, &subs);
        }
        count
    }

    /// Number of events waiting in the queue.
    pub fn queue_size(&self) -> usize {
        self.inner
            .lock()
            .map(|inner| inner.queue.len())
            .unwrap_or(0)
    }

    /// Drop all queued events. Returns how many were dropped.
    pub fn clear_queue(&self) -> usize {
        self.inner
            .lock()
            .map(|mut inner| {
                let n = inner.queue.len();
                inner.queue.clear();
                n
            })
            .unwrap_or(0)
    }

    // -- one-shot subscriptions --------------------------------------------------

    /// Listen once: the callback fires on the next matching event, then the
    /// subscription removes itself. Returns the [`SubscriptionId`] (usable
    /// with [`EventBus::unsubscribe`] to cancel before it fires).
    ///
    /// Takes `&Arc<Self>` (like [`EventBus::subscribe_guard`]) because the
    /// wrapper must unsubscribe itself from inside the delivery. The shared
    /// bus in Bevy (`BusResource`) and the gameplay `event_sink` helpers
    /// already hold the bus behind an [`Arc`], so this is the natural call
    /// shape for new code.
    ///
    /// No sticky catch-up: a `once` listener only sees future events.
    pub fn once(
        self: &Arc<Self>,
        pattern: &str,
        callback: impl Fn(&Event) + Send + Sync + 'static,
        priority: i64,
    ) -> Result<SubscriptionId, BusError> {
        self.once_named("<once>", pattern, callback, priority)
    }

    /// [`EventBus::once`] with a diagnostics name (see
    /// [`EventBus::subscribe_named`]).
    pub fn once_named(
        self: &Arc<Self>,
        name: &str,
        pattern: &str,
        callback: impl Fn(&Event) + Send + Sync + 'static,
        priority: i64,
    ) -> Result<SubscriptionId, BusError> {
        use std::sync::atomic::{AtomicBool, Ordering};

        let pattern = normalize_pattern(pattern)?;
        let fired = Arc::new(AtomicBool::new(false));
        let slot: Arc<Mutex<Option<SubscriptionId>>> = Arc::new(Mutex::new(None));
        let bus_c = Arc::clone(self);

        // Wrapper: first delivery runs the callback and unsubscribes; any
        // stray concurrent delivery only retries the cleanup and returns.
        let fired_c = Arc::clone(&fired);
        let slot_c = Arc::clone(&slot);
        let bus_c2 = Arc::clone(&bus_c);
        let listener: Listener = Arc::new(move |event: &Event| {
            if fired_c.swap(true, Ordering::SeqCst) {
                if let Ok(mut guard) = slot_c.lock() {
                    if let Some(id) = guard.take() {
                        bus_c2.unsubscribe(id);
                    }
                }
                return;
            }
            callback(event);
            if let Ok(mut guard) = slot_c.lock() {
                if let Some(id) = guard.take() {
                    bus_c2.unsubscribe(id);
                }
            }
        });

        let seq = {
            let mut inner = self.inner.lock().expect("bus lock poisoned");
            let seq = inner.next_seq;
            inner.next_seq = inner.next_seq.saturating_add(1).max(1);
            inner.subscriptions.push(Subscription {
                seq,
                pattern,
                listener,
                priority,
                name: name.to_string(),
            });
            seq
        };
        // Publish the id to the wrapper. If an event slipped in between the
        // push above and this store (re-entrant emit), the wrapper already
        // ran with an empty slot — clean up here instead.
        *slot.lock().expect("bus lock poisoned") = Some(seq);
        if fired.load(Ordering::SeqCst) {
            self.unsubscribe(seq);
        }
        Ok(seq)
    }

    // -- per-topic spam guards ---------------------------------------------------

    /// Admit one event for `topic` under its rate limit (exact-topic match).
    /// True when there is no limit or the 1-second budget still has room.
    fn admit_rate_locked(&self, topic: &str) -> bool {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return true,
        };
        let max = match inner.rate_limits.get(topic) {
            Some(m) => *m,
            None => return true,
        };
        if max == 0 {
            return false;
        }
        let now = std::time::Instant::now();
        let window = inner
            .rate_windows
            .entry(topic.to_string())
            .or_insert(RateWindow {
                started: now,
                count: 0,
            });
        if now.duration_since(window.started) >= std::time::Duration::from_secs(1) {
            window.started = now;
            window.count = 0;
        }
        if window.count < max {
            window.count += 1;
            true
        } else {
            false
        }
    }

    /// Cap one exact topic to `max_per_sec` emits+posts per second.
    ///
    /// Opt-in flood protection for hot topics (e.g. `game.tick` at 60fps
    /// would otherwise wrap the 256-entry history in ~4s and drown `**`
    /// bridges). Over-budget events are dropped with a warning and
    /// [`BusError::RateLimited`]. Returns an error for empty topics or a
    /// zero budget (a zero budget admits nothing — almost certainly a bug).
    pub fn set_rate_limit(&self, topic: &str, max_per_sec: u32) -> Result<(), BusError> {
        let key = normalize_topic(topic)?;
        if max_per_sec == 0 {
            return Err(BusError::InvalidTopic(
                "rate limit budget must be >= 1".to_string(),
            ));
        }
        if let Ok(mut inner) = self.inner.lock() {
            inner.rate_limits.insert(key, max_per_sec);
        }
        Ok(())
    }

    /// Remove one topic's spam guard. Returns true when one was removed.
    pub fn clear_rate_limit(&self, topic: &str) -> Result<bool, BusError> {
        let key = normalize_topic(topic)?;
        Ok(self
            .inner
            .lock()
            .map(|mut inner| {
                inner.rate_windows.remove(&key);
                inner.rate_limits.remove(&key).is_some()
            })
            .unwrap_or(false))
    }

    /// Remove all spam guards. Returns how many were removed.
    pub fn clear_all_rate_limits(&self) -> usize {
        self.inner
            .lock()
            .map(|mut inner| {
                let n = inner.rate_limits.len();
                inner.rate_limits.clear();
                inner.rate_windows.clear();
                n
            })
            .unwrap_or(0)
    }

    /// Sorted `(topic, max_per_sec)` rows for diagnostics / dashboards.
    pub fn list_rate_limits(&self) -> Vec<(String, u32)> {
        let mut rows: Vec<(String, u32)> = self
            .inner
            .lock()
            .map(|inner| {
                inner
                    .rate_limits
                    .iter()
                    .map(|(k, v)| (k.clone(), *v))
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    }

    // -- sticky events ---------------------------------------------------------

    /// Latest sticky event for an exact topic (cloned), or `None`.
    pub fn get_sticky(&self, topic: &str) -> Result<Option<Event>, BusError> {
        let topic = normalize_topic(topic)?;
        Ok(self
            .inner
            .lock()
            .map(|inner| inner.sticky.get(&topic).cloned())
            .unwrap_or(None))
    }

    /// Clear sticky events (one exact topic, or all when `None`).
    /// Returns the number cleared.
    pub fn clear_sticky(&self, topic: Option<&str>) -> Result<usize, BusError> {
        let mut inner = self.inner.lock().expect("bus lock poisoned");
        if let Some(t) = topic {
            let key = normalize_topic(t)?;
            Ok(inner.sticky.remove(&key).map(|_| 1).unwrap_or(0))
        } else {
            let n = inner.sticky.len();
            inner.sticky.clear();
            Ok(n)
        }
    }

    // -- history + replay ------------------------------------------------------

    /// Query recent events (oldest first, mirroring Python's buffer order).
    ///
    /// `pattern` filters by topic (wildcards allowed), `limit` is clamped to
    /// 1..=500, and only events with `event_id > since_id` are returned.
    ///
    /// NOTE: this returns the *oldest* `limit` matches (buffer order) for
    /// backwards compatibility. When you want the *newest* N — the common
    /// case for dashboards and late joiners — use
    /// [`EventBus::history_latest`] instead.
    pub fn history(
        &self,
        pattern: &str,
        limit: usize,
        since_id: u64,
    ) -> Result<Vec<Event>, BusError> {
        let pattern = normalize_pattern(pattern)?;
        let limit = limit.clamp(1, HISTORY_QUERY_MAX);
        let inner = self.inner.lock().expect("bus lock poisoned");
        Ok(inner
            .history
            .iter()
            .filter(|e| e.event_id > since_id && topic_matches(&pattern, &e.topic))
            .take(limit)
            .cloned()
            .collect())
    }

    /// Query the *newest* matching events (tail of the buffer).
    ///
    /// Same filters as [`EventBus::history`], but keeps the newest `limit`
    /// matches instead of the oldest — e.g. `history_latest("game.**", 20, 0)`
    /// gives the last 20 game events for a dashboard. Results stay in
    /// oldest-first (chronological) order so callers can iterate directly.
    pub fn history_latest(
        &self,
        pattern: &str,
        limit: usize,
        since_id: u64,
    ) -> Result<Vec<Event>, BusError> {
        let pattern = normalize_pattern(pattern)?;
        let limit = limit.clamp(1, HISTORY_QUERY_MAX);
        let inner = self.inner.lock().expect("bus lock poisoned");
        let hits: Vec<Event> = inner
            .history
            .iter()
            .filter(|e| e.event_id > since_id && topic_matches(&pattern, &e.topic))
            .cloned()
            .collect();
        let skip = hits.len().saturating_sub(limit);
        Ok(hits.into_iter().skip(skip).collect())
    }

    /// Re-deliver matching history events to current subscribers.
    ///
    /// Replayed deliveries get fresh ids with `replay = true` and are NOT
    /// re-appended to history (repeated replays can't grow the buffer) nor
    /// stored as sticky. Returns the number delivered.
    pub fn replay(&self, pattern: &str, limit: Option<usize>) -> Result<usize, BusError> {
        let pattern = normalize_pattern(pattern)?;
        let copies: Vec<Event> = {
            let mut inner = self.inner.lock().expect("bus lock poisoned");
            let mut buf: Vec<Event> = inner
                .history
                .iter()
                .filter(|e| topic_matches(&pattern, &e.topic))
                .cloned()
                .collect();
            if let Some(want) = limit {
                if want == 0 {
                    buf.clear();
                } else {
                    let skip = buf.len().saturating_sub(want);
                    buf = buf.into_iter().skip(skip).collect();
                }
            }
            buf.into_iter()
                .map(|e| {
                    let id = Self::next_event_id_locked(&mut inner);
                    Event {
                        event_id: id,
                        topic: e.topic,
                        payload: e.payload,
                        source: e.source,
                        timestamp: now_iso(),
                        sticky: false,
                        replay: true,
                        queued: false,
                    }
                })
                .collect()
        };
        let count = copies.len();
        for event in &copies {
            let subs = {
                let inner = self.inner.lock().expect("bus lock poisoned");
                Self::matching_locked(&inner, &event.topic)
            };
            self.deliver(event, &subs);
        }
        Ok(count)
    }

    /// Drop buffered history. Returns how many entries were dropped.
    pub fn clear_history(&self) -> usize {
        self.inner
            .lock()
            .map(|mut inner| {
                let n = inner.history.len();
                inner.history.clear();
                n
            })
            .unwrap_or(0)
    }

    // -- introspection ---------------------------------------------------------

    /// Count subscriptions (matching an exact topic, or all when `None`).
    pub fn listener_count(&self, topic: Option<&str>) -> Result<usize, BusError> {
        let inner = self.inner.lock().expect("bus lock poisoned");
        match topic {
            None => Ok(inner.subscriptions.len()),
            Some(t) => {
                let key = normalize_topic(t)?;
                Ok(inner
                    .subscriptions
                    .iter()
                    .filter(|s| topic_matches(&s.pattern, &key))
                    .count())
            }
        }
    }

    /// Subscription rows sorted by (-priority, seq), mirroring Python.
    pub fn list_subscriptions(&self) -> Vec<SubscriptionInfo> {
        let mut rows: Vec<SubscriptionInfo> = self
            .inner
            .lock()
            .map(|inner| {
                inner
                    .subscriptions
                    .iter()
                    .map(|s| SubscriptionInfo {
                        id: s.seq,
                        pattern: s.pattern.clone(),
                        priority: s.priority,
                        seq: s.seq,
                        name: s.name.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.seq.cmp(&b.seq)));
        rows
    }

    /// Subscriptions that would fire for `topic` (diagnostics / dashboards).
    pub fn listeners_for(&self, topic: &str) -> Result<Vec<SubscriptionInfo>, BusError> {
        let key = normalize_topic(topic)?;
        Ok(self
            .list_subscriptions()
            .into_iter()
            .filter(|row| topic_matches(&row.pattern, &key))
            .collect())
    }

    // -- XML event definitions (warn-only validation) ---------------------------

    /// Load known topic definitions from XML (empty map on failure, with warning).
    /// Mirrors Python's `load_event_defs` including the definition cache.
    pub fn load_event_defs(&self, path: &str) -> HashMap<String, EventDef> {
        let resolved = resolve_defs_path(path);
        // Cache hit: same resolved path with non-empty defs (mirrors Python).
        {
            let inner = self.inner.lock().expect("bus lock poisoned");
            if inner.defs_path.as_deref() == Some(resolved.as_str()) && !inner.defs.is_empty() {
                return inner.defs.clone();
            }
        }
        let xml = match std::fs::read_to_string(&resolved) {
            Ok(text) => text,
            Err(_) => {
                self.warn(format!(
                    "Could not load bus event definitions from {resolved}, using empty registry"
                ));
                let mut inner = self.inner.lock().expect("bus lock poisoned");
                inner.defs = HashMap::new();
                inner.defs_path = Some(resolved);
                return HashMap::new();
            }
        };
        let defs = parse_event_defs(&xml, &|msg| self.warn(msg));
        let out = defs.clone();
        let mut inner = self.inner.lock().expect("bus lock poisoned");
        inner.defs = defs;
        inner.defs_path = Some(resolved);
        out
    }

    /// One topic's definition (plain clone), or `None` when unknown.
    /// Lazy-loads the default registry on first use, mirroring Python.
    pub fn get_event_def(&self, topic: &str) -> Option<EventDef> {
        let key = topic.trim().to_lowercase();
        let has = self
            .inner
            .lock()
            .map(|inner| inner.defs.contains_key(&key))
            .unwrap_or(false);
        if !has {
            let already_loaded = self
                .inner
                .lock()
                .map(|inner| inner.defs_path.is_some())
                .unwrap_or(false);
            if !already_loaded {
                self.load_event_defs(DEFAULT_DEFS_PATH);
            }
        }
        self.inner
            .lock()
            .map(|inner| inner.defs.get(&key).cloned())
            .unwrap_or(None)
    }

    /// Sorted known topic names from the XML registry.
    pub fn list_event_topics(&self) -> Vec<String> {
        {
            let loaded = self
                .inner
                .lock()
                .map(|inner| inner.defs_path.is_some())
                .unwrap_or(false);
            if !loaded {
                self.load_event_defs(DEFAULT_DEFS_PATH);
            }
        }
        let mut topics: Vec<String> = self
            .inner
            .lock()
            .map(|inner| inner.defs.keys().cloned().collect())
            .unwrap_or_default();
        topics.sort();
        topics
    }

    /// Clear cached XML definitions (useful for tests).
    pub fn clear_def_cache(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.defs.clear();
            inner.defs_path = None;
        }
    }

    /// Check a payload against the XML def (unknown topic or non-object
    /// payload = no constraint). Returns `(ok, errors)`; callers warn but
    /// still deliver — validation never blocks.
    pub fn validate(&self, topic: &str, payload: &Payload) -> (bool, Vec<String>) {
        let key = topic.trim().to_lowercase();
        let defn = self
            .inner
            .lock()
            .map(|inner| inner.defs.get(&key).cloned())
            .unwrap_or(None);
        let defn = match defn {
            Some(d) => d,
            None => {
                // Lazy-load once, then re-check (mirrors Python'svalidate()).
                let loaded = self
                    .inner
                    .lock()
                    .map(|inner| inner.defs_path.is_some())
                    .unwrap_or(false);
                if loaded {
                    return (true, Vec::new());
                }
                self.load_event_defs(DEFAULT_DEFS_PATH);
                match self
                    .inner
                    .lock()
                    .map(|inner| inner.defs.get(&key).cloned())
                    .unwrap_or(None)
                {
                    Some(d) => d,
                    None => return (true, Vec::new()),
                }
            }
        };
        let obj = match payload.as_object() {
            Some(map) => map,
            None => return (true, Vec::new()),
        };
        let mut errors = Vec::new();
        for field in &defn.fields {
            match obj.get(&field.name) {
                None => {
                    if field.required {
                        errors.push(format!("missing required field '{}'", field.name));
                    }
                }
                Some(value) => {
                    if !check_field_type(value, &field.field_type) {
                        errors.push(format!(
                            "field '{}' should be {}, got {}",
                            field.name,
                            field.field_type,
                            json_type_name(value)
                        ));
                    }
                }
            }
        }
        let ok = errors.is_empty();
        (ok, errors)
    }

    // -- ECS helpers (no monkey-patching; call these from Rust systems) ---------

    /// Emit `{prefix}.entity_created {entity_id}` (mirrors `attach_world` create).
    pub fn emit_ecs_entity_created(&self, prefix: &str, entity_id: u64) -> Result<Event, BusError> {
        let pref = normalize_prefix(prefix);
        self.emit(
            &format!("{pref}.entity_created"),
            serde_json::json!({ "entity_id": entity_id }),
            "bus.ecs",
            false,
        )
    }

    /// Emit `{prefix}.entity_destroyed {entity_id}`.
    pub fn emit_ecs_entity_destroyed(
        &self,
        prefix: &str,
        entity_id: u64,
    ) -> Result<Event, BusError> {
        let pref = normalize_prefix(prefix);
        self.emit(
            &format!("{pref}.entity_destroyed"),
            serde_json::json!({ "entity_id": entity_id }),
            "bus.ecs",
            false,
        )
    }

    /// Emit `{prefix}.component_added {entity_id, type}` (opt-in in Python).
    pub fn emit_ecs_component_added(
        &self,
        prefix: &str,
        entity_id: u64,
        component_type: &str,
    ) -> Result<Event, BusError> {
        let pref = normalize_prefix(prefix);
        self.emit(
            &format!("{pref}.component_added"),
            serde_json::json!({ "entity_id": entity_id, "type": component_type }),
            "bus.ecs",
            false,
        )
    }

    /// Emit `{prefix}.component_removed {entity_id, type}` (opt-in in Python).
    pub fn emit_ecs_component_removed(
        &self,
        prefix: &str,
        entity_id: u64,
        component_type: &str,
    ) -> Result<Event, BusError> {
        let pref = normalize_prefix(prefix);
        self.emit(
            &format!("{pref}.component_removed"),
            serde_json::json!({ "entity_id": entity_id, "type": component_type }),
            "bus.ecs",
            false,
        )
    }

    /// Emit `{prefix}.tick {dt}` once per world update
    /// (mirrors Python's `WorldBusSystem`).
    pub fn emit_ecs_tick(&self, prefix: &str, dt: f64) -> Result<Event, BusError> {
        let pref = normalize_prefix(prefix);
        self.emit(
            &format!("{pref}.tick"),
            serde_json::json!({ "dt": dt }),
            "bus.ecs",
            false,
        )
    }

    // -- output bridge (generic sink; mtt_game has no output system yet) --------

    /// Forward matching bus events into any caller-supplied `sink`
    /// (equivalent of Python's `enable_output_bridge`, minus the hardcoded
    /// `game.core.output` import). Returns the subscription id; call
    /// [`EventBus::unsubscribe`] to disable.
    ///
    /// TIP: keep bridges narrow (e.g. `"player.**"`, never `"**"` on a hot
    /// loop) — a global bridge plus an unthrottled `game.tick` will flood
    /// whatever is downstream. Pair hot topics with
    /// [`EventBus::set_rate_limit`].
    pub fn bridge(
        &self,
        pattern: &str,
        sink: impl Fn(&Event) + Send + Sync + 'static,
    ) -> Result<SubscriptionId, BusError> {
        self.subscribe_named("output-bridge", pattern, sink, 0, false)
    }

    // -- gameplay-system sink (the gameplay-loop glue) ---------------------------

    /// Build an `EventSink` closure that emits into this bus under `source`.
    ///
    /// Every gameplay system (`game_time`, `bank_wallet`, `radio`,
    /// `vehicle_system`, …) takes an `EventSink = Arc<dyn Fn(&str, Value)>`
    /// and defaults it to a no-op. Hand each system one of these at startup
    /// and their events flow into the shared bus with zero imports between
    /// systems — that is the whole rats-nest wiring:
    ///
    /// ```rust,ignore
    /// // ignore: same Bevy-staticlib rustdoc quirk as the module example;
    /// // covered by `event_sink_feeds_bus_without_imports` below.
    /// use std::sync::Arc;
    /// use mtt_game::engine::engine_event_bus::EventBus;
    ///
    /// let bus = Arc::new(EventBus::new());
    /// // let mut time = GameTimeSystem::new();
    /// // time.set_event_sink(bus.event_sink("game_time"));
    /// // let mut bank = BankWalletSystem::new(...);
    /// // bank.set_event_sink(bus.event_sink("bank_wallet"));
    /// ```
    ///
    /// Delivery failures (bad topic, tripped rate limit) are swallowed with
    /// a warning: a listener must never be able to break game logic.
    pub fn event_sink(self: &Arc<Self>, source: &str) -> BusSink {
        let bus = Arc::clone(self);
        let src = normalize_source(source);
        Arc::new(move |topic: &str, payload: Payload| {
            if bus.emit(topic, payload, &src, false).is_err() {
                // Warned inside emit(); never propagate into game logic.
            }
        })
    }

    // -- test isolation ----------------------------------------------------------

    /// Clear subscriptions, queue, history, sticky, rate limits, and id counters
    /// (keeps XML defs, mirroring Python's `_reset_for_tests`).
    pub fn reset_for_tests(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.subscriptions.clear();
            inner.queue.clear();
            inner.history.clear();
            inner.sticky.clear();
            inner.rate_limits.clear();
            inner.rate_windows.clear();
            inner.next_event_id = 1;
            inner.next_seq = 1;
        }
    }
}

/// RAII subscription: unsubscribes when dropped.
/// Improvement over Python (which returns a plain closure the caller may forget).
pub struct SubscriptionGuard {
    bus: Arc<EventBus>,
    id: Option<SubscriptionId>,
}

impl SubscriptionGuard {
    /// The subscription id (also usable with manual [`EventBus::unsubscribe`]).
    pub fn id(&self) -> SubscriptionId {
        self.id.expect("guard already disarmed")
    }

    /// Detach without unsubscribing (the subscription stays live).
    pub fn disarm(mut self) -> SubscriptionId {
        self.id.take().expect("guard already disarmed")
    }
}

impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.bus.unsubscribe(id);
        }
    }
}

// ---------------------------------------------------------------------------
// Free helpers (pattern matching etc.)
// ---------------------------------------------------------------------------

/// Lowercase + trim a topic; error when empty (mirrors Python's `_normalize_topic`).
pub fn normalize_topic(topic: &str) -> Result<String, BusError> {
    let t = topic.trim().to_lowercase();
    if t.is_empty() {
        return Err(BusError::InvalidTopic(
            "bus topic must be a non-empty string".to_string(),
        ));
    }
    Ok(t)
}

/// Lowercase + trim a subscription pattern; error when empty.
pub fn normalize_pattern(pattern: &str) -> Result<String, BusError> {
    let p = pattern.trim().to_lowercase();
    if p.is_empty() {
        return Err(BusError::InvalidPattern(
            "bus pattern must be a non-empty string".to_string(),
        ));
    }
    Ok(p)
}

/// True when a `subscribe()` pattern would receive `topic`.
/// Returns an error for empty pattern/topic (mirrors Python's ValueError).
pub fn pattern_matches(pattern: &str, topic: &str) -> Result<bool, BusError> {
    Ok(topic_matches(
        &normalize_pattern(pattern)?,
        &normalize_topic(topic)?,
    ))
}

/// Wildcard match: `*` = exactly one segment, `**` = zero or more segments.
/// Assumes already-normalized inputs.
pub fn topic_matches(pattern: &str, topic: &str) -> bool {
    let p: Vec<&str> = pattern.split('.').collect();
    let t: Vec<&str> = topic.split('.').collect();
    match_segments(&p, 0, &t, 0)
}

fn match_segments(p: &[&str], pi: usize, t: &[&str], ti: usize) -> bool {
    let mut pi = pi;
    let mut ti = ti;
    while pi < p.len() {
        if p[pi] == "**" {
            // `**` swallows zero or more segments (try fewest first).
            for skip in 0..=(t.len().saturating_sub(ti)) {
                if match_segments(p, pi + 1, t, ti + skip) {
                    return true;
                }
            }
            return false;
        }
        if ti >= t.len() {
            return false;
        }
        if p[pi] != "*" && p[pi] != t[ti] {
            return false;
        }
        pi += 1;
        ti += 1;
    }
    ti == t.len()
}

fn normalize_source(source: &str) -> String {
    let s = source.trim();
    if s.is_empty() {
        "system".to_string()
    } else {
        s.to_string()
    }
}

fn normalize_prefix(prefix: &str) -> String {
    let p = prefix.trim().to_lowercase();
    if p.is_empty() {
        "ecs".to_string()
    } else {
        p
    }
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn json_type_name(v: &Payload) -> &'static str {
    if v.is_null() {
        "null"
    } else if v.as_bool().is_some() {
        "bool"
    } else if v.as_i64().is_some() || v.as_u64().is_some() {
        "int"
    } else if v.as_f64().is_some() {
        "float"
    } else if v.is_string() {
        "str"
    } else if v.is_array() {
        "list"
    } else {
        "object"
    }
}

/// Loose type check mirroring Python's `_check_type`
/// (int/float accept numeric strings; bool is strict; list = JSON array).
fn check_field_type(value: &Payload, ftype: &str) -> bool {
    match ftype {
        "str" => value.is_string(),
        "bool" => value.as_bool().is_some(),
        "list" => value.is_array(),
        "int" => {
            if value.as_bool().is_some() {
                return false;
            }
            if value.as_i64().is_some() || value.as_u64().is_some() {
                return true;
            }
            if let Some(s) = value.as_str() {
                return s.trim().parse::<i64>().is_ok();
            }
            false
        }
        "float" => {
            if value.as_bool().is_some() {
                return false;
            }
            if value.as_i64().is_some() || value.as_u64().is_some() || value.as_f64().is_some() {
                return true;
            }
            if let Some(s) = value.as_str() {
                return s.trim().parse::<f64>().is_ok();
            }
            false
        }
        _ => true,
    }
}

// ---------------------------------------------------------------------------
// XML registry
// ---------------------------------------------------------------------------

const VALID_FIELD_TYPES: &[&str] = &["int", "float", "bool", "str", "list"];

/// Resolve a defs path relative to cwd or the project root
/// (walks up looking for `data/bus_events.xml`, mirroring Python's root join).
fn resolve_defs_path(path: &str) -> String {
    let p = std::path::Path::new(path);
    if p.is_absolute() && p.is_file() {
        return path.to_string();
    }
    if p.is_file() {
        return path.to_string();
    }
    // Walk up from cwd looking for <root>/data/bus_events.xml or the literal path.
    if let Ok(cwd) = std::env::current_dir() {
        let mut dir: Option<std::path::PathBuf> = Some(cwd);
        for _ in 0..6 {
            let Some(d) = dir else { break };
            let candidate = d.join(path);
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
            let data_candidate = d.join("data").join("bus_events.xml");
            if data_candidate.is_file() && path == DEFAULT_DEFS_PATH {
                return data_candidate.to_string_lossy().into_owned();
            }
            dir = d.parent().map(|p| p.to_path_buf());
        }
    }
    path.to_string()
}

fn parse_event_defs(xml: &str, warn: &dyn Fn(String)) -> HashMap<String, EventDef> {
    let mut defs: HashMap<String, EventDef> = HashMap::new();
    let doc = match roxmltree::Document::parse(xml) {
        Ok(d) => d,
        Err(e) => {
            warn(format!("Could not parse bus event definitions: {e}"));
            return defs;
        }
    };
    let root = doc.root_element();
    for event_el in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "event")
    {
        let raw_topic = event_el.attribute("topic").unwrap_or("").trim();
        if raw_topic.is_empty() {
            warn("Bus defs: <event> missing topic=, skipping".to_string());
            continue;
        }
        let topic = raw_topic.to_lowercase();
        // Schema-evolution metadata (all optional; old files without them
        // parse exactly as before).
        let version = event_el
            .attribute("version")
            .unwrap_or("1")
            .trim()
            .parse::<u32>()
            .unwrap_or(1)
            .max(1);
        let since = event_el.attribute("since").unwrap_or("").trim().to_string();
        let deprecated = is_truthy(event_el.attribute("deprecated").unwrap_or("false"));
        let deprecated_reason = event_el
            .attribute("deprecated-reason")
            .or_else(|| event_el.attribute("deprecated_reason"))
            .unwrap_or("")
            .trim()
            .to_string();
        let replaced_by = event_el
            .attribute("replaced-by")
            .or_else(|| event_el.attribute("replaced_by"))
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let mut description = String::new();
        for child in event_el
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "description")
        {
            if let Some(text) = child.text() {
                description = text.trim().to_string();
            }
        }
        let mut fields = Vec::new();
        for field_el in event_el
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "field")
        {
            let name = field_el.attribute("name").unwrap_or("").trim();
            if name.is_empty() {
                warn(format!(
                    "Bus defs: event '{topic}' has <field> missing name=, skipping"
                ));
                continue;
            }
            let mut ftype = field_el
                .attribute("type")
                .unwrap_or("str")
                .trim()
                .to_lowercase();
            if !VALID_FIELD_TYPES.contains(&ftype.as_str()) {
                warn(format!(
                    "Bus defs: event '{topic}' field '{name}' has unknown type '{ftype}', using str"
                ));
                ftype = "str".to_string();
            }
            let required = is_truthy(field_el.attribute("required").unwrap_or("false"));
            let since = field_el.attribute("since").unwrap_or("").trim().to_string();
            let deprecated = is_truthy(field_el.attribute("deprecated").unwrap_or("false"));
            fields.push(FieldDef {
                name: name.to_string(),
                field_type: ftype,
                required,
                since,
                deprecated,
            });
        }
        if defs.contains_key(&topic) {
            warn(format!(
                "Duplicate bus event definition '{topic}', overwriting previous entry"
            ));
        }
        defs.insert(
            topic.clone(),
            EventDef {
                topic,
                description,
                fields,
                version,
                since,
                deprecated,
                deprecated_reason,
                replaced_by,
            },
        );
    }
    defs
}

/// Lenient truthy for XML bool attrs (`true | 1 | yes`, case-insensitive).
fn is_truthy(raw: &str) -> bool {
    matches!(raw.trim().to_lowercase().as_str(), "true" | "1" | "yes")
}

/// Parse an XML registry string into defs, collecting warnings instead of
/// needing a bus instance. Handy for tooling and for
/// [`check_compatibility`] snapshots in tests.
pub fn parse_defs_str(xml: &str) -> (HashMap<String, EventDef>, Vec<String>) {
    let warnings = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let warnings_c = Arc::clone(&warnings);
    let defs = parse_event_defs(xml, &move |msg| {
        if let Ok(mut guard) = warnings_c.lock() {
            guard.push(msg);
        }
    });
    let warnings = warnings.lock().map(|g| g.clone()).unwrap_or_default();
    (defs, warnings)
}

/// Check that a new registry snapshot is backwards compatible with an old one.
///
/// This is the machine-checked form of the extensibility contract: new
/// features may ADD topics and ADD optional fields, but must never break
/// what old emitters send or old listeners expect. Returns one human
/// string per break (empty = safe to ship):
///
/// - removed topic -> break (deprecate with `replaced-by=` instead)
/// - schema `version` decreased -> break
/// - new *required* field on an existing topic -> break (make it optional)
/// - field removed from an existing topic -> break
/// - field flipped optional -> required -> break
/// - field type changed -> break
///
/// Additive changes (new topics, new optional fields, required -> optional
/// relaxation, deprecation flags) are all fine and produce no errors.
pub fn check_compatibility(
    old: &HashMap<String, EventDef>,
    new: &HashMap<String, EventDef>,
) -> Vec<String> {
    let mut breaks = Vec::new();
    let mut topics: Vec<&String> = old.keys().collect();
    topics.sort();
    for topic in topics {
        let Some(new_def) = new.get(topic) else {
            breaks.push(format!(
                "removed topic '{topic}' (deprecate it instead of deleting)"
            ));
            continue;
        };
        let old_def = &old[topic];
        if new_def.version < old_def.version {
            breaks.push(format!(
                "topic '{topic}' version decreased {} -> {}",
                old_def.version, new_def.version
            ));
        }
        let mut old_fields: HashMap<&str, &FieldDef> = HashMap::new();
        for f in &old_def.fields {
            old_fields.insert(f.name.as_str(), f);
        }
        let mut new_fields: HashMap<&str, &FieldDef> = HashMap::new();
        for f in &new_def.fields {
            new_fields.insert(f.name.as_str(), f);
        }
        let mut names: Vec<&&str> = old_fields.keys().collect();
        names.sort();
        for name in names {
            let Some(nf) = new_fields.get(name) else {
                breaks.push(format!(
                    "topic '{topic}' removed field '{name}' (deprecate it instead)"
                ));
                continue;
            };
            let of = old_fields[name];
            if of.field_type != nf.field_type {
                breaks.push(format!(
                    "topic '{topic}' field '{name}' changed type {} -> {}",
                    of.field_type, nf.field_type
                ));
            }
            if !of.required && nf.required {
                breaks.push(format!(
                    "topic '{topic}' field '{name}' flipped optional -> required (old emitters would fail validation)"
                ));
            }
        }
        let mut added: Vec<&&str> = new_fields
            .keys()
            .filter(|n| !old_fields.contains_key(**n))
            .collect();
        added.sort();
        for name in added {
            if new_fields[name].required {
                breaks.push(format!(
                    "topic '{topic}' added new required field '{name}' (make it optional so old emitters keep working)"
                ));
            }
        }
    }
    breaks
}

// ---------------------------------------------------------------------------
// Global singleton shims (Python call-site parity)
// ---------------------------------------------------------------------------

/// Process-wide bus shims mirroring Python's module-level functions.
/// Prefer explicit [`EventBus`] instances in new code.
pub mod global {
    use super::*;

    /// Global [`EventBus::subscribe`].
    pub fn subscribe(
        pattern: &str,
        callback: impl Fn(&Event) + Send + Sync + 'static,
        priority: i64,
        receive_sticky: bool,
    ) -> Result<SubscriptionId, BusError> {
        EventBus::global().subscribe(pattern, callback, priority, receive_sticky)
    }

    /// Global [`EventBus::unsubscribe`].
    pub fn unsubscribe(id: SubscriptionId) -> bool {
        EventBus::global().unsubscribe(id)
    }

    /// Global [`EventBus::emit`].
    pub fn emit(
        topic: &str,
        payload: Payload,
        source: &str,
        sticky: bool,
    ) -> Result<Event, BusError> {
        EventBus::global().emit(topic, payload, source, sticky)
    }

    /// Global [`EventBus::post`].
    pub fn post(
        topic: &str,
        payload: Payload,
        source: &str,
        sticky: bool,
    ) -> Result<Event, BusError> {
        EventBus::global().post(topic, payload, source, sticky)
    }

    /// Global [`EventBus::drain`].
    pub fn drain(limit: Option<usize>) -> usize {
        EventBus::global().drain(limit)
    }
}

// ---------------------------------------------------------------------------
// Tests (port of game/core/tests/test_bus.py behaviour)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn quiet_bus() -> EventBus {
        EventBus::with_warn_handler(Arc::new(|_: String| {}))
    }

    fn null() -> Payload {
        serde_json::json!({})
    }

    #[test]
    fn emit_delivers_to_exact_subscriber() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "player.move",
            move |e| seen_c.lock().unwrap().push(e.clone()),
            0,
            false,
        )
        .unwrap();
        let event = bus
            .emit(
                "player.move",
                serde_json::json!({"player_id": 1}),
                "system",
                false,
            )
            .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].topic, "player.move");
        assert_eq!(seen[0].payload["player_id"], 1);
        assert_eq!(event.event_id, seen[0].event_id);
    }

    #[test]
    fn no_listeners_still_returns_event() {
        let bus = quiet_bus();
        let event = bus
            .emit(
                "nothing.listening",
                serde_json::json!({"x": 1}),
                "system",
                false,
            )
            .unwrap();
        assert_eq!(event.topic, "nothing.listening");
    }

    #[test]
    fn topics_are_case_insensitive() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "Player.Move",
            move |_| *seen_c.lock().unwrap() += 1,
            0,
            false,
        )
        .unwrap();
        bus.emit("player.MOVE", null(), "system", false).unwrap();
        assert_eq!(*seen.lock().unwrap(), 1);
    }

    #[test]
    fn bad_topic_and_pattern_are_errors() {
        let bus = quiet_bus();
        assert!(bus.emit("", null(), "system", false).is_err());
        assert!(bus.emit("   ", null(), "system", false).is_err());
        assert!(bus.post("", null(), "system", false).is_err());
        assert!(bus.subscribe("  ", |_| {}, 0, false).is_err());
    }

    #[test]
    fn unsubscribe_handle_stops_delivery() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        let id = bus
            .subscribe("a.b", move |_| *seen_c.lock().unwrap() += 1, 0, false)
            .unwrap();
        bus.emit("a.b", null(), "system", false).unwrap();
        assert!(bus.unsubscribe(id));
        assert!(!bus.unsubscribe(id));
        bus.emit("a.b", null(), "system", false).unwrap();
        assert_eq!(*seen.lock().unwrap(), 1);
    }

    #[test]
    fn panicking_listener_does_not_crash_emit() {
        let bus = quiet_bus();
        bus.subscribe("x.y", |_| panic!("boom"), 0, false).unwrap();
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        bus.subscribe("x.y", move |_| *seen_c.lock().unwrap() += 1, 0, false)
            .unwrap();
        let event = bus.emit("x.y", null(), "system", false).unwrap();
        assert_eq!(event.topic, "x.y");
        assert_eq!(*seen.lock().unwrap(), 1);
    }

    #[test]
    fn listener_count_counts_matching_patterns() {
        let bus = quiet_bus();
        bus.subscribe("a.b", |_| {}, 0, false).unwrap();
        bus.subscribe("a.*", |_| {}, 0, false).unwrap();
        assert_eq!(bus.listener_count(None).unwrap(), 2);
        assert_eq!(bus.listener_count(Some("a.b")).unwrap(), 2);
        assert_eq!(bus.listener_count(Some("zzz")).unwrap(), 0);
    }

    #[test]
    fn star_matches_exactly_one_segment() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "player.*",
            move |e| seen_c.lock().unwrap().push(e.topic.clone()),
            0,
            false,
        )
        .unwrap();
        bus.emit("player.move", null(), "system", false).unwrap();
        bus.emit("player.move.fast", null(), "system", false)
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), vec!["player.move".to_string()]);
    }

    #[test]
    fn double_star_matches_any_remainder() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "player.**",
            move |e| seen_c.lock().unwrap().push(e.topic.clone()),
            0,
            false,
        )
        .unwrap();
        bus.emit("player.move", null(), "system", false).unwrap();
        bus.emit("player.move.fast", null(), "system", false)
            .unwrap();
        bus.emit("other.thing", null(), "system", false).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["player.move".to_string(), "player.move.fast".to_string()]
        );
    }

    #[test]
    fn global_double_star_matches_all() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "**",
            move |e| seen_c.lock().unwrap().push(e.topic.clone()),
            0,
            false,
        )
        .unwrap();
        bus.emit("a", null(), "system", false).unwrap();
        bus.emit("a.b.c", null(), "system", false).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["a".to_string(), "a.b.c".to_string()]
        );
    }

    #[test]
    fn double_star_matches_zero_segments() {
        // `player.**` must also match bare `player` (zero-segment swallow).
        assert!(topic_matches("player.**", "player"));
        assert!(topic_matches("**", "a"));
    }

    #[test]
    fn exact_does_not_overmatch() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "player.move",
            move |_| *seen_c.lock().unwrap() += 1,
            0,
            false,
        )
        .unwrap();
        bus.emit("player.move.fast", null(), "system", false)
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), 0);
    }

    #[test]
    fn higher_priority_runs_first_and_ties_keep_order() {
        let bus = quiet_bus();
        let order = Arc::new(Mutex::new(Vec::new()));
        for (label, prio) in [("low", 0), ("high", 10), ("mid", 5)] {
            let order_c = Arc::clone(&order);
            bus.subscribe(
                "t.e",
                move |_| order_c.lock().unwrap().push(label.to_string()),
                prio,
                false,
            )
            .unwrap();
        }
        bus.emit("t.e", null(), "system", false).unwrap();
        assert_eq!(
            *order.lock().unwrap(),
            vec!["high".to_string(), "mid".to_string(), "low".to_string()]
        );

        let bus2 = quiet_bus();
        let order2 = Arc::new(Mutex::new(Vec::new()));
        for label in ["first", "second"] {
            let order_c = Arc::clone(&order2);
            bus2.subscribe(
                "t.e",
                move |_| order_c.lock().unwrap().push(label.to_string()),
                1,
                false,
            )
            .unwrap();
        }
        bus2.emit("t.e", null(), "system", false).unwrap();
        assert_eq!(
            *order2.lock().unwrap(),
            vec!["first".to_string(), "second".to_string()]
        );
    }

    #[test]
    fn post_defers_until_drain_fifo() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "q.e",
            move |e| {
                seen_c
                    .lock()
                    .unwrap()
                    .push(e.payload["n"].as_i64().unwrap())
            },
            0,
            false,
        )
        .unwrap();
        bus.post("q.e", serde_json::json!({"n": 1}), "system", false)
            .unwrap();
        bus.post("q.e", serde_json::json!({"n": 2}), "system", false)
            .unwrap();
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(bus.queue_size(), 2);
        assert_eq!(bus.drain(None), 2);
        assert_eq!(*seen.lock().unwrap(), vec![1, 2]);
        assert_eq!(bus.queue_size(), 0);
    }

    #[test]
    fn drain_limit_and_empty() {
        let bus = quiet_bus();
        bus.subscribe("q.e", |_| {}, 0, false).unwrap();
        bus.post("q.e", serde_json::json!({"n": 1}), "system", false)
            .unwrap();
        bus.post("q.e", serde_json::json!({"n": 2}), "system", false)
            .unwrap();
        assert_eq!(bus.drain(Some(1)), 1);
        assert_eq!(bus.queue_size(), 1);
        assert_eq!(bus.drain(None), 1);
        assert_eq!(bus.drain(None), 0);
    }

    #[test]
    fn posts_during_drain_wait_for_next_drain() {
        let bus = Arc::new(quiet_bus());
        let bus_c = Arc::clone(&bus);
        bus.subscribe(
            "q.e",
            move |e| {
                if e.payload.get("n").and_then(|v| v.as_i64()) == Some(1) {
                    let _ = bus_c.post("q.e", serde_json::json!({"n": 2}), "system", false);
                }
            },
            0,
            false,
        )
        .unwrap();
        bus.post("q.e", serde_json::json!({"n": 1}), "system", false)
            .unwrap();
        assert_eq!(bus.drain(None), 1);
        assert_eq!(bus.queue_size(), 1);
        assert_eq!(bus.drain(None), 1);
    }

    #[test]
    fn sticky_late_subscriber_catch_up() {
        let bus = quiet_bus();
        bus.emit("game.state", serde_json::json!({"tick": 7}), "system", true)
            .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "game.state",
            move |e| seen_c.lock().unwrap().push(e.clone()),
            0,
            true,
        )
        .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);

        // No catch-up by default.
        let bus2 = quiet_bus();
        bus2.emit("game.state", serde_json::json!({"tick": 7}), "system", true)
            .unwrap();
        let seen2 = Arc::new(Mutex::new(0u32));
        let seen2_c = Arc::clone(&seen2);
        bus2.subscribe(
            "game.state",
            move |_| *seen2_c.lock().unwrap() += 1,
            0,
            false,
        )
        .unwrap();
        assert_eq!(*seen2.lock().unwrap(), 0);
    }

    #[test]
    fn sticky_wildcard_catch_up_and_clear() {
        let bus = quiet_bus();
        bus.emit("game.a", serde_json::json!({"v": 1}), "system", true)
            .unwrap();
        bus.emit("game.b", serde_json::json!({"v": 2}), "system", true)
            .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "game.**",
            move |e| seen_c.lock().unwrap().push(e.topic.clone()),
            0,
            true,
        )
        .unwrap();
        let mut got = seen.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["game.a".to_string(), "game.b".to_string()]);

        let sticky = bus.get_sticky("game.a").unwrap().expect("sticky game.a");
        assert_eq!(sticky.payload["v"], 1);
        assert!(bus.get_sticky("s.missing").unwrap().is_none());
        assert_eq!(bus.clear_sticky(Some("game.a")).unwrap(), 1);
        assert!(bus.get_sticky("game.a").unwrap().is_none());
        assert_eq!(bus.clear_sticky(None).unwrap(), 1);
    }

    #[test]
    fn history_query_since_id_and_limit() {
        let bus = quiet_bus();
        bus.emit("h.a", serde_json::json!({"n": 1}), "system", false)
            .unwrap();
        bus.emit("h.b", serde_json::json!({"n": 2}), "system", false)
            .unwrap();
        bus.emit("h.a", serde_json::json!({"n": 3}), "system", false)
            .unwrap();
        let got = bus.history("h.a", 50, 0).unwrap();
        assert_eq!(got.len(), 2);

        let e1 = bus.emit("h.x", null(), "system", false).unwrap();
        bus.emit("h.x", null(), "system", false).unwrap();
        assert_eq!(bus.history("h.x", 50, e1.event_id).unwrap().len(), 1);
        assert_eq!(bus.history("h.x", 1, 0).unwrap().len(), 1);
    }

    #[test]
    fn replay_redelivers_without_growing_history() {
        let bus = quiet_bus();
        bus.emit("r.a", serde_json::json!({"n": 1}), "system", false)
            .unwrap();
        let before = bus.history("**", 500, 0).unwrap().len();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "r.a",
            move |e| seen_c.lock().unwrap().push(e.clone()),
            0,
            false,
        )
        .unwrap();
        assert_eq!(bus.replay("r.a", None).unwrap(), 1);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].replay);
        assert_eq!(bus.history("**", 500, 0).unwrap().len(), before);
    }

    #[test]
    fn clear_history_and_queue() {
        let bus = quiet_bus();
        bus.emit("c.a", null(), "system", false).unwrap();
        assert!(bus.clear_history() > 0);
        assert!(bus.history("**", 50, 0).unwrap().is_empty());
        bus.post("c.a", null(), "system", false).unwrap();
        assert_eq!(bus.clear_queue(), 1);
        assert_eq!(bus.queue_size(), 0);
    }

    #[test]
    fn xml_defs_parse_and_validate() {
        let bus = quiet_bus();
        let xml = r#"<?xml version="1.0"?>
<bus_events>
  <event topic="player.move">
    <description>A player's position changed.</description>
    <field name="player_id" type="int" required="true" />
    <field name="pos" type="list" required="true" />
  </event>
</bus_events>"#;
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let warnings_c = Arc::clone(&warnings);
        let defs = parse_event_defs(xml, &|msg| warnings_c.lock().unwrap().push(msg));
        assert!(warnings.lock().unwrap().is_empty());
        assert!(defs.contains_key("player.move"));

        // Inject defs directly for validate() coverage.
        {
            let mut inner = bus.inner.lock().unwrap();
            inner.defs = defs;
            inner.defs_path = Some("test-inline".to_string());
        }
        let (ok, errors) = bus.validate(
            "player.move",
            &serde_json::json!({"player_id": 1, "pos": [0,0,0]}),
        );
        assert!(ok && errors.is_empty());
        let (ok, errors) = bus.validate("player.move", &serde_json::json!({"player_id": 1}));
        assert!(!ok && errors.iter().any(|e| e.contains("pos")));
        let (ok, errors) = bus.validate(
            "player.move",
            &serde_json::json!({"player_id": "one", "pos": []}),
        );
        assert!(!ok && errors.iter().any(|e| e.contains("player_id")));
        let (ok, errors) = bus.validate("custom.whatever", &serde_json::json!({"anything": 1}));
        assert!(ok && errors.is_empty());
        // Non-object payloads are unconstrained (mirrors Python's non-dict pass).
        let (ok, _) = bus.validate("player.move", &serde_json::json!("just a string"));
        assert!(ok);
    }

    #[test]
    fn emit_still_delivers_on_validation_mismatch() {
        let bus = quiet_bus();
        {
            let mut inner = bus.inner.lock().unwrap();
            inner.defs.insert(
                "player.move".to_string(),
                EventDef {
                    topic: "player.move".to_string(),
                    description: String::new(),
                    fields: vec![FieldDef {
                        name: "player_id".to_string(),
                        field_type: "int".to_string(),
                        required: true,
                        since: String::new(),
                        deprecated: false,
                    }],
                    version: 1,
                    since: String::new(),
                    deprecated: false,
                    deprecated_reason: String::new(),
                    replaced_by: String::new(),
                },
            );
            inner.defs_path = Some("test-inline".to_string());
        }
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "player.move",
            move |_| *seen_c.lock().unwrap() += 1,
            0,
            false,
        )
        .unwrap();
        bus.emit(
            "player.move",
            serde_json::json!({"wrong": 1}),
            "system",
            false,
        )
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), 1);
    }

    #[test]
    fn loose_numeric_string_validation() {
        let bus = quiet_bus();
        {
            let mut inner = bus.inner.lock().unwrap();
            inner.defs.insert(
                "t.n".to_string(),
                EventDef {
                    topic: "t.n".to_string(),
                    description: String::new(),
                    fields: vec![
                        FieldDef {
                            name: "i".to_string(),
                            field_type: "int".to_string(),
                            required: true,
                            since: String::new(),
                            deprecated: false,
                        },
                        FieldDef {
                            name: "f".to_string(),
                            field_type: "float".to_string(),
                            required: true,
                            since: String::new(),
                            deprecated: false,
                        },
                    ],
                    version: 1,
                    since: String::new(),
                    deprecated: false,
                    deprecated_reason: String::new(),
                    replaced_by: String::new(),
                },
            );
            inner.defs_path = Some("test-inline".to_string());
        }
        // Numeric strings pass (mirrors Python); bools never count as numbers.
        let (ok, _) = bus.validate("t.n", &serde_json::json!({"i": "42", "f": "1.5"}));
        assert!(ok);
        let (ok, _) = bus.validate("t.n", &serde_json::json!({"i": true, "f": 1.0}));
        assert!(!ok);
    }

    #[test]
    fn bridge_forwards_to_sink() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        let id = bus
            .bridge("bridge.**", move |e| {
                seen_c.lock().unwrap().push(e.topic.clone())
            })
            .unwrap();
        bus.emit(
            "bridge.test",
            serde_json::json!({"hello": "world"}),
            "system",
            false,
        )
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), vec!["bridge.test".to_string()]);
        assert!(bus.unsubscribe(id));
    }

    #[test]
    fn ecs_helpers_emit_expected_topics() {
        let bus = quiet_bus();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "ecs.**",
            move |e| seen_c.lock().unwrap().push(e.topic.clone()),
            0,
            false,
        )
        .unwrap();
        bus.emit_ecs_entity_created("ecs", 7).unwrap();
        bus.emit_ecs_entity_destroyed("ecs", 7).unwrap();
        bus.emit_ecs_component_added("ecs", 7, "Position").unwrap();
        bus.emit_ecs_component_removed("ecs", 7, "Position")
            .unwrap();
        bus.emit_ecs_tick("ecs", 0.016).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                "ecs.entity_created".to_string(),
                "ecs.entity_destroyed".to_string(),
                "ecs.component_added".to_string(),
                "ecs.component_removed".to_string(),
                "ecs.tick".to_string(),
            ]
        );
    }

    #[test]
    fn listeners_can_reenter_the_bus() {
        // RLock parity: a listener that emits/posts/subscribes must not deadlock.
        let bus = Arc::new(quiet_bus());
        let bus_c = Arc::clone(&bus);
        let second_fired = Arc::new(Mutex::new(false));
        let second_fired_c = Arc::clone(&second_fired);
        bus.subscribe(
            "first.event",
            move |_| {
                let _ = bus_c.emit("second.event", null(), "system", false);
                let _ = bus_c.subscribe("never.used", |_| {}, 0, false);
            },
            0,
            false,
        )
        .unwrap();
        bus.subscribe(
            "second.event",
            move |_| *second_fired_c.lock().unwrap() = true,
            0,
            false,
        )
        .unwrap();
        bus.emit("first.event", null(), "system", false).unwrap();
        assert!(*second_fired.lock().unwrap());
    }

    #[test]
    fn guard_unsubscribes_on_drop() {
        let bus = Arc::new(quiet_bus());
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        {
            let _guard = bus
                .subscribe_guard("g.e", move |_| *seen_c.lock().unwrap() += 1, 0, false)
                .unwrap();
            bus.emit("g.e", null(), "system", false).unwrap();
            assert_eq!(*seen.lock().unwrap(), 1);
        }
        bus.emit("g.e", null(), "system", false).unwrap();
        assert_eq!(*seen.lock().unwrap(), 1);
    }

    #[test]
    fn history_ring_is_bounded() {
        let bus = quiet_bus();
        for i in 0..(HISTORY_CAP + 50) {
            bus.emit("cap.t", serde_json::json!({"i": i}), "system", false)
                .unwrap();
        }
        let got = bus.history("cap.t", 500, 0).unwrap();
        assert_eq!(got.len(), HISTORY_CAP);
    }

    #[test]
    fn subscriptions_introspection_sorted() {
        let bus = quiet_bus();
        bus.subscribe_named("low", "s.t", |_| {}, 0, false).unwrap();
        bus.subscribe_named("high", "s.t", |_| {}, 9, false)
            .unwrap();
        let rows = bus.list_subscriptions();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "high");
        assert_eq!(bus.listeners_for("s.t").unwrap().len(), 2);
        assert!(bus.listeners_for("other").unwrap().is_empty());
        assert!(pattern_matches("s.*", "s.t").unwrap());
    }

    #[test]
    fn once_fires_exactly_once_then_unsubscribes() {
        let bus = Arc::new(quiet_bus());
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        let id = bus
            .once("o.e", move |_| *seen_c.lock().unwrap() += 1, 0)
            .unwrap();
        bus.emit("o.e", null(), "system", false).unwrap();
        bus.emit("o.e", null(), "system", false).unwrap();
        assert_eq!(*seen.lock().unwrap(), 1);
        // Already auto-removed: explicit unsubscribe reports nothing left.
        assert!(!bus.unsubscribe(id));
        assert_eq!(bus.listener_count(Some("o.e")).unwrap(), 0);
    }

    #[test]
    fn once_can_be_cancelled_before_firing() {
        let bus = Arc::new(quiet_bus());
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        let id = bus
            .once("o.cancel", move |_| *seen_c.lock().unwrap() += 1, 0)
            .unwrap();
        assert!(bus.unsubscribe(id));
        bus.emit("o.cancel", null(), "system", false).unwrap();
        assert_eq!(*seen.lock().unwrap(), 0);
    }

    #[test]
    fn history_latest_returns_newest_not_oldest() {
        let bus = quiet_bus();
        for i in 1..=5 {
            bus.emit("n.e", serde_json::json!({"n": i}), "system", false)
                .unwrap();
        }
        // history() keeps buffer order: oldest N first (compat behaviour).
        let oldest = bus.history("n.e", 2, 0).unwrap();
        assert_eq!(oldest.len(), 2);
        assert_eq!(oldest[0].payload["n"], 1);
        // history_latest(): newest N, still chronological for easy iteration.
        let newest = bus.history_latest("n.e", 2, 0).unwrap();
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[0].payload["n"], 4);
        assert_eq!(newest[1].payload["n"], 5);
    }

    #[test]
    fn rate_limit_drops_over_budget_with_error() {
        let bus = quiet_bus();
        bus.set_rate_limit("hot.tick", 2).unwrap();
        assert!(bus.emit("hot.tick", null(), "system", false).is_ok());
        assert!(bus.emit("hot.tick", null(), "system", false).is_ok());
        let dropped = bus.emit("hot.tick", null(), "system", false);
        assert_eq!(
            dropped.unwrap_err(),
            BusError::RateLimited("topic 'hot.tick' exceeded its per-second budget".to_string())
        );
        // Dropped events never reach listeners or history.
        assert_eq!(bus.history("hot.tick", 50, 0).unwrap().len(), 2);
        // Other topics are unaffected; clearing restores the hot topic.
        assert!(bus.emit("other.topic", null(), "system", false).is_ok());
        assert_eq!(bus.list_rate_limits(), vec![("hot.tick".to_string(), 2)]);
        assert!(bus.clear_rate_limit("hot.tick").unwrap());
        assert!(bus.emit("hot.tick", null(), "system", false).is_ok());
    }

    #[test]
    fn rate_limit_rejects_zero_budget() {
        let bus = quiet_bus();
        assert!(bus.set_rate_limit("hot.tick", 0).is_err());
        assert!(bus.set_rate_limit("   ", 10).is_err());
    }

    #[test]
    fn event_sink_feeds_bus_without_imports() {
        let bus = Arc::new(quiet_bus());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "sink.**",
            move |e| seen_c.lock().unwrap().push(e.source.clone()),
            0,
            false,
        )
        .unwrap();
        // Gameplay systems take `Arc<dyn Fn(&str, Value)>` — hand them this.
        let sink = bus.event_sink("game_time");
        sink("sink.tick", serde_json::json!({"dt": 0.016}));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0], "game_time");
    }

    #[test]
    fn compat_accepts_additive_changes() {
        let old_xml = r#"<?xml version="1.0"?>
<bus_events>
  <event topic="demo.move">
    <field name="player_id" type="int" required="true" />
  </event>
</bus_events>"#;
        let new_xml = r#"<?xml version="1.0"?>
<bus_events>
  <event topic="demo.move" version="2">
    <field name="player_id" type="int" required="true" />
    <field name="speed" type="float" required="false" />
  </event>
  <event topic="demo.brand_new">
    <field name="anything" type="str" required="true" />
  </event>
</bus_events>"#;
        let (old, _) = parse_defs_str(old_xml);
        let (new, _) = parse_defs_str(new_xml);
        assert!(check_compatibility(&old, &new).is_empty());
    }

    #[test]
    fn compat_rejects_breaking_changes() {
        let old_xml = r#"<?xml version="1.0"?>
<bus_events>
  <event topic="demo.move" version="2">
    <field name="player_id" type="int" required="true" />
    <field name="nick" type="str" required="false" />
    <field name="level" type="int" required="false" />
  </event>
  <event topic="demo.gone">
    <field name="x" type="int" required="true" />
  </event>
</bus_events>"#;
        let new_xml = r#"<?xml version="1.0"?>
<bus_events>
  <event topic="demo.move" version="1">
    <field name="player_id" type="str" required="true" />
    <field name="hp" type="int" required="true" />
  </event>
</bus_events>"#;
        let (old, _) = parse_defs_str(old_xml);
        let (new, _) = parse_defs_str(new_xml);
        let breaks = check_compatibility(&old, &new);
        // version decrease + type change + 2 removed fields + new required
        // field + removed topic = 6 distinct breaks.
        assert_eq!(breaks.len(), 6, "breaks: {breaks:?}");
        assert!(breaks.iter().any(|b| b.contains("demo.gone")));
        assert!(breaks.iter().any(|b| b.contains("version decreased")));
        assert!(breaks.iter().any(|b| b.contains("changed type")));
        assert!(breaks
            .iter()
            .any(|b| b.contains("removed field 'nick'") || b.contains("removed field 'level'")));
        assert!(breaks.iter().any(|b| b.contains("new required field 'hp'")));
    }

    #[test]
    fn live_xml_registry_loads() {
        // The real data/bus_events.xml must parse with zero warnings and
        // expose the topics gameplay code relies on. Catches XML typos and
        // accidental contract breaks at test time (not in-game).
        let bus = quiet_bus();
        let defs = bus.load_event_defs(DEFAULT_DEFS_PATH);
        for topic in [
            "player.move",
            "economy.balance_changed",
            "game.time_tick",
            "bank.balance_changed",
            "save.game_saved",
            "vehicle.spawned",
            "cargo.loaded",
            "delivery.job_accepted",
            "delivery.job_completed",
        ] {
            assert!(
                defs.contains_key(topic),
                "live registry missing topic '{topic}'"
            );
        }
        // The live registry must be self-consistent under the evolution
        // contract (a registry is always compatible with itself).
        assert!(check_compatibility(&defs, &defs).is_empty());
    }

    #[test]
    fn defs_metadata_parses_leniently() {
        let xml = r#"<?xml version="1.0"?>
<bus_events>
  <event topic="demo.meta" version="3" since="1.2" deprecated="true" deprecated-reason="old" replaced-by="demo.new">
    <field name="a" type="int" required="true" since="1.0" />
    <field name="b" type="float" required="false" deprecated="yes" />
  </event>
  <event topic="demo.plain">
    <field name="x" />
  </event>
</bus_events>"#;
        let (defs, warnings) = parse_defs_str(xml);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        let meta = &defs["demo.meta"];
        assert_eq!(meta.version, 3);
        assert_eq!(meta.since, "1.2");
        assert!(meta.deprecated);
        assert_eq!(meta.replaced_by, "demo.new");
        assert_eq!(meta.fields[1].since, "");
        assert!(meta.fields[1].deprecated);
        // Missing attrs fall back gracefully (version 1, str, optional).
        let plain = &defs["demo.plain"];
        assert_eq!(plain.version, 1);
        assert_eq!(plain.fields[0].field_type, "str");
        assert!(!plain.fields[0].required);
    }
}
