use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const VERSION: &str = "3.0.0";
pub const FPS_CAP_MIN: u32 = 5;
pub const FPS_CAP_MAX: u32 = 240;

pub const KNOWN_EXEC_DIRS: &[&str] = &[
    "/storage/emulated/0/Delta/Autoexecute",
    "/storage/emulated/0/Arceus X/Autoexec",
    "/storage/emulated/0/Fluxus/Autoexec",
    "/storage/emulated/0/Codex/Autoexec",
    "/storage/emulated/0/Cryptic/Autoexec",
    "/storage/emulated/0/Punk/Autoexec",
    "/storage/emulated/0/Trigon/Autoexec",
    "/storage/emulated/0/FrostWare/Autoexec",
    "/storage/emulated/0/Evon/Autoexec",
    "/storage/emulated/0/RonixExploit/Autoexec",
];

#[derive(Debug, Clone)]
pub struct Paths {
    pub base: PathBuf,
    pub cfg_path: PathBuf,
    pub cookie_path: PathBuf,
    pub log_dir: PathBuf,
    pub shot_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub storage_ok: bool,
}

static PATHS: OnceLock<Paths> = OnceLock::new();
static SECRETS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static USERS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static STREAMER: OnceLock<Mutex<bool>> = OnceLock::new();
static LANG_EN: OnceLock<Mutex<bool>> = OnceLock::new();
static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn paths() -> &'static Paths {
    PATHS.get_or_init(|| {
        let mut storage_ok = false;
        let preferred = PathBuf::from("/sdcard/Download/RejoinTool");
        let base = if try_writable_dir(&preferred) {
            storage_ok = true;
            preferred
        } else {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            let fb = PathBuf::from(home).join("RejoinTool");
            let _ = fs::create_dir_all(&fb);
            fb
        };
        let log_dir = base.join("logs");
        let shot_dir = base.join("screenshots");
        let backup_dir = base.join("backup");
        let _ = fs::create_dir_all(&log_dir);
        let _ = fs::create_dir_all(&shot_dir);
        let _ = fs::create_dir_all(&backup_dir);
        Paths {
            cfg_path: base.join("config.json"),
            cookie_path: base.join("cookie.txt"),
            log_dir,
            shot_dir,
            backup_dir,
            base,
            storage_ok,
        }
    })
}

fn try_writable_dir(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".garnt_probe");
    if fs::write(&probe, b"1").is_ok() {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

pub fn add_secret(s: &str) {
    if s.len() >= 8 {
        if let Ok(mut g) = SECRETS.get_or_init(|| Mutex::new(HashSet::new())).lock() {
            g.insert(s.to_string());
        }
    }
}

pub fn add_user(u: &str) {
    if !u.is_empty() {
        if let Ok(mut g) = USERS.get_or_init(|| Mutex::new(HashSet::new())).lock() {
            g.insert(u.to_string());
        }
    }
}

pub fn set_streamer(on: bool) {
    if let Ok(mut g) = STREAMER.get_or_init(|| Mutex::new(true)).lock() {
        *g = on;
    }
}

pub fn is_streamer() -> bool {
    *STREAMER.get_or_init(|| Mutex::new(true)).lock().unwrap()
}

pub fn set_lang_en(en: bool) {
    if let Ok(mut g) = LANG_EN.get_or_init(|| Mutex::new(false)).lock() {
        *g = en;
    }
}

pub fn is_lang_en() -> bool {
    *LANG_EN.get_or_init(|| Mutex::new(false)).lock().unwrap()
}

/// Bilingual helper: Thai by default, English when `ui.lang == "en"`.
pub fn tr<'a>(th: &'a str, en: &'a str) -> &'a str {
    if is_lang_en() { en } else { th }
}

pub fn scrub(s: &str) -> String {
    let mut out = s.to_string();
    if let Ok(g) = SECRETS.get_or_init(|| Mutex::new(HashSet::new())).lock() {
        for sec in g.iter() {
            if !sec.is_empty() && out.contains(sec.as_str()) {
                out = out.replace(sec.as_str(), "***");
            }
        }
    }
    if let Some(pos) = out.find("_|WARNING:-DO-NOT-SHARE-THIS.") {
        let end = out[pos..]
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ';')
            .map(|e| pos + e)
            .unwrap_or(out.len());
        out.replace_range(pos..end, "***COOKIE***");
    }
    out
}

pub fn hide_name(name: &str) -> String {
    if name.is_empty() || !is_streamer() {
        return name.to_string();
    }
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= 4 {
        return name.to_string();
    }
    let prefix: String = chars[..4].iter().collect();
    let hashes: String = std::iter::repeat('#').take((chars.len() - 4).min(6)).collect();
    format!("{}{}", prefix, hashes)
}

pub fn hide_id(uid: &str) -> String {
    if uid.is_empty() || !is_streamer() {
        return uid.to_string();
    }
    if uid.len() <= 4 {
        return uid.to_string();
    }
    format!("{}###", &uid[..4])
}

pub fn hide_users(text: &str) -> String {
    if !is_streamer() {
        return text.to_string();
    }
    let mut out = text.to_string();
    if let Ok(g) = USERS.get_or_init(|| Mutex::new(HashSet::new())).lock() {
        let mut names: Vec<&String> = g.iter().collect();
        names.sort_by(|a, b| b.len().cmp(&a.len()));
        for u in names {
            if u.len() > 4 && out.contains(u.as_str()) {
                out = out.replace(u.as_str(), &hide_name(u));
            }
        }
    }
    out
}

pub fn log_line(level: &str, msg: &str) {
    let clean = scrub(msg);
    let _g = LOG_LOCK.get_or_init(|| Mutex::new(())).lock();
    let p = paths();
    let date = Local::now().format("%Y-%m-%d");
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let fp = p.log_dir.join(format!("rejoin-{}.log", date));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&fp) {
        let _ = writeln!(f, "{} [{}] {}", ts, level, clean);
    }
    // Also mirror latest into rejoin.log for compatibility with tools reading rejoin.log
    let main_log = p.log_dir.join("rejoin.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&main_log) {
        let _ = writeln!(f, "{} [{}] {}", ts, level, clean);
    }
}

pub fn log_info(msg: &str) {
    log_line("INFO", msg);
}

pub fn log_warn(msg: &str) {
    log_line("WARN", msg);
}

pub fn prune_old_logs(keep_days: usize) {
    let p = paths();
    let Ok(rd) = fs::read_dir(&p.log_dir) else { return };
    let mut dated: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|fp| {
            fp.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("rejoin-") && n.ends_with(".log"))
                .unwrap_or(false)
        })
        .collect();
    dated.sort();
    if dated.len() > keep_days {
        for old in &dated[..dated.len() - keep_days] {
            let _ = fs::remove_file(old);
        }
    }
}

// ----------------------------------------------------------------- Config structs (100% compatible with rejoin.py config.json)

fn default_true() -> bool { true }
fn default_check_interval() -> u64 { 30 }
fn default_launch_delay() -> u64 { 15 }
fn default_open_all_delay() -> u64 { 10 }
fn default_prefix() -> String { "com.roblox.".to_string() }
fn default_extra_prefixes() -> Vec<String> { vec!["aya.".to_string()] }
fn default_backoff_base() -> u64 { 10 }
fn default_backoff_max() -> u64 { 300 }
fn default_stable_reset() -> u64 { 300 }
fn default_join_grace() -> u64 { 90 }
fn default_teleport_grace() -> u64 { 120 }
fn default_err_confirm() -> u64 { 20 }
fn default_proc_wait() -> u64 { 20 }
fn default_ban_check_min() -> u64 { 10 }
fn default_hb_port() -> u16 { 8765 }
fn default_hb_interval() -> u64 { 15 }
fn default_hb_timeout() -> u64 { 90 }
fn default_hb_graphics() -> u8 { 1 }
fn default_hb_seq_wait() -> u64 { 180 }
fn default_autoexec_file() -> String { "heartbeat.lua".to_string() }
fn default_autoexec_dirs() -> Vec<String> {
    KNOWN_EXEC_DIRS.iter().map(|s| s.to_string()).collect()
}
fn default_ui_refresh() -> u64 { 4 }
fn default_storm_count() -> u32 { 5 }
fn default_storm_window() -> u64 { 60 }
fn default_cooldown() -> u64 { 30 }
fn default_lang() -> String { "th".to_string() }
fn default_flush_sec() -> u64 { 10 }
fn default_ram_interval() -> u64 { 30 }
fn default_min_free_mb() -> u64 { 300 }
fn default_drop_level() -> u8 { 1 }
fn default_protect() -> Vec<String> {
    vec![
        "termux".into(),
        "magisk".into(),
        "delta".into(),
        "controlthescreenorientation".into(),
    ]
}
fn default_periodic_min() -> u64 { 10 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoCfg {
    #[serde(default)]
    pub start_on_launch: bool,
    #[serde(default = "default_true")]
    pub wake_lock: bool,
    #[serde(default = "default_true")]
    pub force_stop: bool,
    #[serde(default)]
    pub foreground_check: bool,
    #[serde(default = "default_true")]
    pub screenshot_on_crash: bool,
    #[serde(default)]
    pub cookie_login_on_start: bool,
    #[serde(default)]
    pub cookie_pull_on_start: bool,
    #[serde(default = "default_true")]
    pub presence_check: bool,
    #[serde(default)]
    pub timed_rejoin_min: u64,
    #[serde(default)]
    pub kill_all_on_drop: bool,
    #[serde(default = "default_true")]
    pub ban_check: bool,
    #[serde(default = "default_ban_check_min")]
    pub ban_check_min: u64,
    #[serde(default = "default_true")]
    pub captcha_pause: bool,
    #[serde(default)]
    pub account_switch: bool,
    #[serde(default)]
    pub rotate_min: u64,
    #[serde(default = "default_true")]
    pub attach_running: bool,
}

impl Default for AutoCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FpsCapCfg {
    #[serde(default)]
    pub default: u32,
    #[serde(default)]
    pub accounts: BTreeMap<String, Value>,
}

impl FpsCapCfg {
    pub fn parsed_accounts(&self) -> BTreeMap<u64, u32> {
        let mut out = BTreeMap::new();
        for (k, v) in &self.accounts {
            if let Ok(uid) = k.parse::<u64>() {
                let cap = if let Some(n) = v.as_u64() {
                    n as u32
                } else if let Some(n) = v.get("cap").and_then(|c| c.as_u64()) {
                    n as u32
                } else {
                    0
                };
                if (FPS_CAP_MIN..=FPS_CAP_MAX).contains(&cap) {
                    out.insert(uid, cap);
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatCfg {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_hb_port")]
    pub port: u16,
    #[serde(default = "default_hb_interval")]
    pub interval: u64,
    #[serde(default = "default_hb_timeout")]
    pub timeout: u64,
    #[serde(default = "default_true")]
    pub show_fps: bool,
    #[serde(default = "default_hb_graphics")]
    pub graphics: u8,
    #[serde(default)]
    pub volume: i32,
    #[serde(default = "default_true")]
    pub reduce_motion: bool,
    #[serde(default = "default_hb_seq_wait")]
    pub seq_wait: u64,
    #[serde(default = "default_true")]
    pub trust_api: bool,
    #[serde(default)]
    pub fps_cap: FpsCapCfg,
}

impl Default for HeartbeatCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoexecCfg {
    #[serde(default = "default_true")]
    pub auto_create: bool,
    #[serde(default)]
    pub enabled_once: bool,
    #[serde(default = "default_autoexec_file")]
    pub filename: String,
    #[serde(default = "default_autoexec_dirs")]
    pub dirs: Vec<String>,
}

impl Default for AutoexecCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerfCfg {
    #[serde(default = "default_true")]
    pub low_cpu: bool,
    #[serde(default = "default_ui_refresh")]
    pub ui_refresh_sec: u64,
    #[serde(default)]
    pub lite_ui: bool,
}

impl Default for PerfCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertCfg {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_storm_count")]
    pub storm_count: u32,
    #[serde(default = "default_storm_window")]
    pub storm_window_min: u64,
    #[serde(default = "default_cooldown")]
    pub cooldown_min: u64,
    #[serde(default)]
    pub low_ram_mb: u64,
}

impl Default for AlertCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiCfg {
    #[serde(default = "default_true")]
    pub streamer_mode: bool,
    #[serde(default = "default_lang")]
    pub lang: String,
}

impl Default for UiCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsoleWebhookCfg {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_flush_sec")]
    pub flush_sec: u64,
}

impl Default for ConsoleWebhookCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RamCfg {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_ram_interval")]
    pub interval_min: u64,
    #[serde(default = "default_min_free_mb")]
    pub min_free_mb: u64,
    #[serde(default = "default_drop_level")]
    pub drop_level: u8,
    #[serde(default)]
    pub kill_cached: bool,
    #[serde(default)]
    pub kill_others: bool,
    #[serde(default = "default_protect")]
    pub protect: Vec<String>,
}

impl Default for RamCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookEventsCfg {
    #[serde(default = "default_true")]
    pub start: bool,
    #[serde(default = "default_true")]
    pub crash: bool,
    #[serde(default = "default_true")]
    pub rejoin: bool,
    #[serde(default = "default_true")]
    pub stop: bool,
    #[serde(default = "default_true")]
    pub status: bool,
    #[serde(default = "default_true")]
    pub alert: bool,
    #[serde(default = "default_true")]
    pub ban: bool,
    #[serde(default = "default_true")]
    pub captcha: bool,
}

impl Default for WebhookEventsCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookCfg {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub send_screenshot: bool,
    #[serde(default = "default_periodic_min")]
    pub periodic_min: u64,
    #[serde(default)]
    pub events: WebhookEventsCfg,
    #[serde(default)]
    pub ping: String,
    #[serde(default)]
    pub device_name: String,
}

impl Default for WebhookCfg {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RemoteCfg {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub bot_token: String,
    #[serde(default)]
    pub chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigData {
    #[serde(default)]
    pub game_link: String,
    #[serde(default)]
    pub game_links: BTreeMap<String, String>,
    #[serde(default = "default_check_interval")]
    pub check_interval: u64,
    #[serde(default = "default_launch_delay")]
    pub launch_delay: u64,
    #[serde(default = "default_open_all_delay")]
    pub open_all_delay: u64,
    #[serde(default = "default_prefix")]
    pub package_prefix: String,
    #[serde(default = "default_extra_prefixes")]
    pub extra_prefixes: Vec<String>,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub detected: Vec<String>,
    #[serde(default = "default_backoff_base")]
    pub backoff_base: u64,
    #[serde(default = "default_backoff_max")]
    pub backoff_max: u64,
    #[serde(default = "default_stable_reset")]
    pub stable_reset: u64,
    #[serde(default = "default_join_grace")]
    pub join_grace: u64,
    #[serde(default = "default_teleport_grace")]
    pub teleport_grace: u64,
    #[serde(default = "default_err_confirm")]
    pub err_confirm: u64,
    #[serde(default = "default_proc_wait")]
    pub proc_wait: u64,
    #[serde(default)]
    pub auto: AutoCfg,
    #[serde(default)]
    pub heartbeat: HeartbeatCfg,
    #[serde(default)]
    pub autoexec: AutoexecCfg,
    #[serde(default)]
    pub performance: PerfCfg,
    #[serde(default)]
    pub alert: AlertCfg,
    #[serde(default)]
    pub ui: UiCfg,
    #[serde(default)]
    pub console_webhook: ConsoleWebhookCfg,
    #[serde(default)]
    pub ram: RamCfg,
    #[serde(default)]
    pub webhook: WebhookCfg,
    #[serde(default)]
    pub remote: RemoteCfg,
}

impl Default for ConfigData {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

impl ConfigData {
    pub fn prefixes(&self) -> Vec<String> {
        let mut out = Vec::new();
        let main = self.package_prefix.trim();
        if !main.is_empty() {
            out.push(main.to_string());
        }
        for p in &self.extra_prefixes {
            let s = p.trim();
            if !s.is_empty() && !out.iter().any(|x| x == s) {
                out.push(s.to_string());
            }
        }
        out
    }

    pub fn selected_packages(&self) -> Vec<String> {
        if self.packages.is_empty() {
            self.detected.clone()
        } else {
            self.packages
                .iter()
                .filter(|p| self.detected.contains(p))
                .cloned()
                .collect()
        }
    }

    pub fn load() -> Self {
        let p = &paths().cfg_path;
        let mut cfg: ConfigData = match fs::read_to_string(p) {
            Ok(txt) => serde_json::from_str(&txt).unwrap_or_else(|_| {
                let _ = fs::copy(p, p.with_extension("json.bak"));
                ConfigData::default()
            }),
            Err(_) => ConfigData::default(),
        };
        for dir in KNOWN_EXEC_DIRS {
            if !cfg.autoexec.dirs.iter().any(|d| d == dir) {
                cfg.autoexec.dirs.push((*dir).to_string());
            }
        }
        if !cfg.webhook.url.is_empty() {
            add_secret(&cfg.webhook.url);
        }
        if !cfg.console_webhook.url.is_empty() {
            add_secret(&cfg.console_webhook.url);
        }
        if !cfg.remote.bot_token.is_empty() {
            add_secret(&cfg.remote.bot_token);
        }
        set_streamer(cfg.ui.streamer_mode);
        set_lang_en(cfg.ui.lang == "en");
        cfg
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = &paths().cfg_path;
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = p.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, p)?;
        Ok(())
    }

    pub fn export_backup(&self, tag: &str) -> std::io::Result<PathBuf> {
        let dir = &paths().backup_dir;
        fs::create_dir_all(dir)?;
        let name = format!("{}-{}.json", tag, Local::now().format("%Y%m%d-%H%M%S"));
        let fp = dir.join(name);
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        fs::write(&fp, json)?;
        // Keep newest 10 manual exports
        let mut list = list_backups();
        list.retain(|n| n.starts_with("config-"));
        if list.len() > 10 {
            for old in &list[10..] {
                let _ = fs::remove_file(dir.join(old));
            }
        }
        Ok(fp)
    }

    pub fn import_backup(&mut self, filename: &str) -> Result<(), String> {
        let safe = Path::new(filename)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid filename")?;
        let fp = paths().backup_dir.join(safe);
        let txt = fs::read_to_string(&fp).map_err(|e| e.to_string())?;
        let parsed: ConfigData = serde_json::from_str(&txt).map_err(|e| e.to_string())?;
        let _ = self.export_backup("before-import");
        *self = parsed;
        self.save().map_err(|e| e.to_string())?;
        set_streamer(self.ui.streamer_mode);
        set_lang_en(self.ui.lang == "en");
        Ok(())
    }
}

pub fn list_backups() -> Vec<String> {
    let Ok(rd) = fs::read_dir(&paths().backup_dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort_by(|a, b| b.cmp(a));
    names
}
