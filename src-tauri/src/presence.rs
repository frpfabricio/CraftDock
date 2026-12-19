//! Optional Discord Rich Presence.
//!
//! Off by default (`discord_presence` in `config.json`). When enabled, CraftDock talks to the
//! Discord client that is already running on this PC (a local named pipe / Unix socket) and shows
//! a generic status such as "2 servers running - 5 players online". Server names, world names,
//! player names, IP addresses and file paths are never put in the status.
//!
//! All Discord I/O runs on a dedicated worker thread: the IPC handshake blocks until Discord
//! answers, and that must never stall the monitor thread (backups, scheduled restarts, crash
//! handling). The monitor only drops the latest status into a mailbox, so a hung Discord client
//! can neither delay it nor make memory grow.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use discord_rich_presence::activity::{Activity, Assets, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};

use crate::core::Core;
use crate::proc::Proc;
use crate::util::now_unix_f64;

/// Discord application (client) ID used for the status.
///
/// Create an application at <https://discord.com/developers/applications>, upload a Rich Presence
/// art asset named `craftdock` and paste the Application ID here. While this is empty (and the
/// `CRAFTDOCK_DISCORD_APP_ID` environment variable is not set) the feature reports itself as
/// unavailable and the settings toggle is disabled.
pub const DISCORD_APP_ID: &str = "1583921248440684656";

/// Name of the art asset (uploaded in the Discord developer portal) shown as the large image.
const LARGE_IMAGE_KEY: &str = "craftdock";

/// Discord drops activity updates sent faster than roughly one every few seconds; stay well clear.
pub const MIN_UPDATE_GAP: Duration = Duration::from_secs(15);
/// How long to wait before trying to reach Discord again after it was not reachable.
pub const RECONNECT_GAP: Duration = Duration::from_secs(30);

/// Discord application IDs are numeric snowflakes.
pub fn is_valid_app_id(id: &str) -> bool {
    (15..=22).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

/// The configured Discord application ID, or `None` when this build has none.
pub fn app_id() -> Option<String> {
    let from_env = std::env::var("CRAFTDOCK_DISCORD_APP_ID").unwrap_or_default();
    let from_env = from_env.trim();
    if is_valid_app_id(from_env) {
        return Some(from_env.to_string());
    }
    let built_in = DISCORD_APP_ID.trim();
    is_valid_app_id(built_in).then(|| built_in.to_string())
}

/// What is shown on Discord. Only generic counts, never anything that identifies a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceInfo {
    pub details: String,
    pub state: String,
    /// Start of the "elapsed" timer, Unix time in milliseconds.
    pub started_ms: i64,
}

/// A running server process, reduced to the numbers the status needs.
#[derive(Clone, Copy, Debug)]
pub struct ServerSnapshot {
    pub ready: bool,
    pub players: usize,
    /// Unix time in seconds when the process was launched.
    pub started: f64,
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Builds the status text from the servers that are currently running.
pub fn summarize(servers: &[ServerSnapshot], app_started_ms: i64) -> PresenceInfo {
    if servers.is_empty() {
        return PresenceInfo {
            details: "Managing Minecraft servers".to_string(),
            state: "No servers running".to_string(),
            started_ms: app_started_ms,
        };
    }
    let ready = servers.iter().filter(|s| s.ready).count();
    let players: usize = servers.iter().map(|s| s.players).sum();
    let details = if ready == 0 {
        format!("Starting {}", plural(servers.len(), "server"))
    } else {
        format!("{} running", plural(ready, "server"))
    };
    let state = if players == 0 {
        "No players online".to_string()
    } else {
        format!("{} online", plural(players, "player"))
    };
    let earliest = servers
        .iter()
        .map(|s| s.started)
        .fold(f64::INFINITY, f64::min);
    let started_ms = if earliest.is_finite() && earliest > 0.0 {
        (earliest * 1000.0) as i64
    } else {
        app_started_ms
    };
    PresenceInfo {
        details,
        state,
        started_ms,
    }
}

/// The part of a Discord connection the driver needs; faked in tests.
pub trait Rpc: Send {
    fn connect(&mut self) -> Result<(), String>;
    fn set(&mut self, info: &PresenceInfo) -> Result<(), String>;
    fn clear(&mut self);
    fn close(&mut self);
}

struct DiscordRpc {
    client: DiscordIpcClient,
}

impl DiscordRpc {
    fn new(app_id: &str) -> Self {
        Self {
            client: DiscordIpcClient::new(app_id),
        }
    }
}

impl Rpc for DiscordRpc {
    fn connect(&mut self) -> Result<(), String> {
        self.client.connect().map_err(|e| e.to_string())
    }

    fn set(&mut self, info: &PresenceInfo) -> Result<(), String> {
        let activity = Activity::new()
            .details(info.details.as_str())
            .state(info.state.as_str())
            .timestamps(Timestamps::new().start(info.started_ms))
            .assets(
                Assets::new()
                    .large_image(LARGE_IMAGE_KEY)
                    .large_text("CraftDock"),
            );
        self.client
            .set_activity(activity)
            .map_err(|e| e.to_string())
    }

    fn clear(&mut self) {
        let _ = self.client.clear_activity();
    }

    fn close(&mut self) {
        let _ = self.client.close();
    }
}

/// Decides when to connect, update, throttle and clear. Time is passed in so it can be tested
/// without sleeping.
pub struct Driver {
    make: Box<dyn Fn() -> Box<dyn Rpc> + Send>,
    log: Box<dyn Fn(&str) + Send>,
    client: Option<Box<dyn Rpc>>,
    last_sent: Option<PresenceInfo>,
    last_send_at: Option<Instant>,
    next_connect_at: Option<Instant>,
    announced_failure: bool,
}

impl Driver {
    pub fn new(make: Box<dyn Fn() -> Box<dyn Rpc> + Send>, log: Box<dyn Fn(&str) + Send>) -> Self {
        Driver {
            make,
            log,
            client: None,
            last_sent: None,
            last_send_at: None,
            next_connect_at: None,
            announced_failure: false,
        }
    }

    /// `desired` is the status to show, or `None` when the feature is off.
    pub fn step(&mut self, desired: Option<&PresenceInfo>, now: Instant) {
        let Some(info) = desired else {
            self.disconnect();
            return;
        };
        if self.client.is_none() {
            if self.next_connect_at.is_some_and(|t| now < t) {
                return;
            }
            let mut client = (self.make)();
            match client.connect() {
                Ok(()) => {
                    self.client = Some(client);
                    self.last_sent = None;
                    self.last_send_at = None;
                    self.next_connect_at = None;
                    self.announced_failure = false;
                    (self.log)("Discord Rich Presence connected.");
                }
                Err(e) => {
                    self.next_connect_at = Some(now + RECONNECT_GAP);
                    if !self.announced_failure {
                        self.announced_failure = true;
                        (self.log)(&format!(
                            "Discord Rich Presence: Discord is not reachable ({e}). Will keep retrying quietly."
                        ));
                    }
                    return;
                }
            }
        }
        if self.last_sent.as_ref() == Some(info) {
            return;
        }
        if self
            .last_send_at
            .is_some_and(|t| now.saturating_duration_since(t) < MIN_UPDATE_GAP)
        {
            return;
        }
        let Some(client) = self.client.as_mut() else {
            return;
        };
        match client.set(info) {
            Ok(()) => {
                self.last_sent = Some(info.clone());
                self.last_send_at = Some(now);
            }
            Err(e) => {
                (self.log)(&format!(
                    "Discord Rich Presence: lost the connection to Discord ({e})."
                ));
                self.client = None;
                self.last_sent = None;
                self.last_send_at = None;
                self.next_connect_at = Some(now + RECONNECT_GAP);
            }
        }
    }

    /// Removes the status and closes the connection (feature turned off or app exiting).
    pub fn disconnect(&mut self) {
        if let Some(mut client) = self.client.take() {
            client.clear();
            client.close();
        }
        self.last_sent = None;
        self.last_send_at = None;
        self.next_connect_at = None;
    }
}

enum Msg {
    /// `Some` = show this status, `None` = feature off.
    Update(Option<PresenceInfo>),
    Shutdown,
}

/// Latest-wins mailbox between the monitor thread and the worker.
struct Mailbox {
    slot: Mutex<Option<Msg>>,
    cv: Condvar,
}

impl Mailbox {
    fn new() -> Self {
        Mailbox {
            slot: Mutex::new(None),
            cv: Condvar::new(),
        }
    }

    fn post(&self, msg: Msg) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*slot, Some(Msg::Shutdown)) {
            return;
        }
        *slot = Some(msg);
        self.cv.notify_one();
    }

    fn take(&self) -> Msg {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(msg) = slot.take() {
                return msg;
            }
            slot = self.cv.wait(slot).unwrap_or_else(|e| e.into_inner());
        }
    }
}

fn run_worker(mailbox: Arc<Mailbox>, mut driver: Driver) {
    loop {
        match mailbox.take() {
            Msg::Shutdown => {
                driver.disconnect();
                return;
            }
            Msg::Update(desired) => driver.step(desired.as_ref(), Instant::now()),
        }
    }
}

/// Owned by [`Core`]; creates the worker thread the first time the feature is switched on.
pub struct PresenceManager {
    mailbox: Option<Arc<Mailbox>>,
    app_started_ms: i64,
    warned_unavailable: bool,
}

impl PresenceManager {
    pub fn new() -> Self {
        PresenceManager {
            mailbox: None,
            app_started_ms: (now_unix_f64() * 1000.0) as i64,
            warned_unavailable: false,
        }
    }
}

impl Default for PresenceManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Core {
    /// Pushes the current status to Discord (or removes it when the setting is off). Cheap and
    /// non-blocking: called from the monitor tick and right after the setting changes.
    pub fn presence_tick(&self) {
        let enabled = crate::config::read_config(&self.paths).discord_presence;
        let mut mgr = self.presence.lock().unwrap_or_else(|e| e.into_inner());
        if !enabled {
            if let Some(mailbox) = &mgr.mailbox {
                mailbox.post(Msg::Update(None));
            }
            return;
        }
        let Some(id) = app_id() else {
            if !mgr.warned_unavailable {
                mgr.warned_unavailable = true;
                self.diag(
                    "Discord Rich Presence is turned on, but this build has no Discord application ID, so nothing is shown.",
                );
            }
            return;
        };

        let procs: Vec<Arc<Proc>> = self.running.lock().unwrap().values().cloned().collect();
        let snapshots: Vec<ServerSnapshot> = procs
            .iter()
            .filter(|p| p.running())
            .map(|p| ServerSnapshot {
                ready: p.ready.load(Ordering::SeqCst),
                players: p.online_players().len(),
                started: p.started,
            })
            .collect();
        let info = summarize(&snapshots, mgr.app_started_ms);

        if mgr.mailbox.is_none() {
            let mailbox = Arc::new(Mailbox::new());
            let weak = self.self_weak();
            let driver = Driver::new(
                Box::new(move || Box::new(DiscordRpc::new(&id))),
                Box::new(move |msg| {
                    if let Some(core) = weak.upgrade() {
                        core.diag(msg);
                    }
                }),
            );
            let worker_box = mailbox.clone();
            let spawned = thread::Builder::new()
                .name("discord-presence".to_string())
                .spawn(move || run_worker(worker_box, driver));
            match spawned {
                Ok(_) => mgr.mailbox = Some(mailbox),
                Err(e) => {
                    self.diag(&format!("Could not start the Discord presence worker: {e}"));
                    return;
                }
            }
        }
        if let Some(mailbox) = &mgr.mailbox {
            mailbox.post(Msg::Update(Some(info)));
        }
    }

    /// Removes the status and stops the worker (called when the app exits).
    pub fn presence_shutdown(&self) {
        let mut mgr = self.presence.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mailbox) = mgr.mailbox.take() {
            mailbox.post(Msg::Shutdown);
        }
    }
}
