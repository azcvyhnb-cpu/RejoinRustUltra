use crate::config::{log_info, log_warn, paths, scrub, ConfigData};
use chrono::Local;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

static ROOT_ENABLED: AtomicBool = AtomicBool::new(false);
static SU_PATH: OnceLock<Option<String>> = OnceLock::new();
static SNAP_FG: AtomicBool = AtomicBool::new(false);
static DROP_CACHES_OK: OnceLock<Mutex<Option<bool>>> = OnceLock::new();

#[derive(Clone)]
struct SnapCache {
    ts: Instant,
    fg_flag: bool,
    procs: HashSet<String>,
    fg: String,
    ps_ok: bool,
}

static SNAP_CACHE: OnceLock<Mutex<Option<SnapCache>>> = OnceLock::new();
static UID_MAP_CACHE: OnceLock<Mutex<Option<(Instant, HashMap<u32, String>)>>> = OnceLock::new();
static HOME_CACHE: OnceLock<Mutex<Option<(Instant, String)>>> = OnceLock::new();

const EXTRA_PROTECT: &[&str] = &[
    "kernelsu", "supersu", "cloud", "vmos", "agent", "remote", "adb", "scrcpy", "vnc", "anydesk",
    "teamviewer", "daemon", "service", "keyboard", "inputmethod", "launcher",
];
const KEEP_PKGS: &[&str] = &[
    "com.roblox.clienuU", "com.roblox.clienuV", "com.roblox.clienuW",
    "com.roblox.clienuX", "com.roblox.clienuY", "com.roblox.clienuZ",
    "com.termux", "com.termux.window", "com.android.systemui",
    "com.topjohnwu.magisk", "ahapps.controlthescreenorientation",
];

pub fn is_root() -> bool {
    ROOT_ENABLED.load(Ordering::Relaxed)
}

#[cfg(test)]
pub fn set_root_for_test(v: bool) {
    ROOT_ENABLED.store(v, Ordering::Relaxed);
}

pub fn set_snap_fg(v: bool) {
    SNAP_FG.store(v, Ordering::Relaxed);
}

fn find_su() -> Option<String> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            let p = Path::new(dir).join("su");
            if p.is_file() {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    for c in [
        "/system/xbin/su",
        "/system/bin/su",
        "/sbin/su",
        "/su/bin/su",
        "/debug_ramdisk/su",
    ] {
        if Path::new(c).exists() {
            return Some(c.to_string());
        }
    }
    None
}

pub fn detect_root() -> bool {
    let _ = SU_PATH.get_or_init(find_su);
    let euid = unsafe { libc::geteuid() };
    if euid == 0 {
        ROOT_ENABLED.store(true, Ordering::Relaxed);
        return true;
    }
    if SU_PATH.get().and_then(|o| o.as_ref()).is_none() {
        ROOT_ENABLED.store(false, Ordering::Relaxed);
        return false;
    }
    let (_, out) = sh("id", true, 15);
    let ok = out.contains("uid=0");
    ROOT_ENABLED.store(ok, Ordering::Relaxed);
    ok
}

pub fn sh_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"@%_+=:,./-".contains(&b))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub fn sh(cmd: &str, root: bool, timeout_sec: u64) -> (i32, String) {
    let euid = unsafe { libc::geteuid() };
    let mut command = if root && euid != 0 {
        let Some(su) = SU_PATH.get_or_init(find_su).as_ref() else {
            return (1, String::new());
        };
        let mut c = Command::new(su);
        c.arg("-c").arg(cmd);
        c
    } else {
        let sh_bin = if Path::new("/system/bin/sh").exists() {
            "/system/bin/sh"
        } else {
            "sh"
        };
        let mut c = Command::new(sh_bin);
        c.arg("-c").arg(cmd);
        c
    };

    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => return (1, scrub(&e.to_string())),
    };

    let deadline = Instant::now() + Duration::from_secs(timeout_sec.max(1));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => match child.wait_with_output() {
                Ok(out) => {
                    let rc = out.status.code().unwrap_or(1);
                    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                    text.push_str(&String::from_utf8_lossy(&out.stderr));
                    return (rc, text);
                }
                Err(e) => return (1, scrub(&e.to_string())),
            },
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return (124, String::new());
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                return (1, scrub(&e.to_string()));
            }
        }
    }
}

pub fn am_bin() -> &'static str {
    if is_root() && Path::new("/system/bin/am").exists() {
        "/system/bin/am"
    } else {
        "am"
    }
}

pub fn valid_pkg_name(pkg: &str) -> bool {
    !pkg.is_empty()
        && pkg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

pub fn stop_cmd(pkg: &str, why: &str) -> Option<String> {
    if !valid_pkg_name(pkg) || pkg.to_ascii_lowercase().contains("termux") {
        log_warn(&format!("force-stop REFUSED for {:?} ({})", pkg, why));
        return None;
    }
    log_info(&format!("force-stop {} ({})", pkg, why));
    Some(format!("{} force-stop {}", am_bin(), sh_quote(pkg)))
}

/// Zero-fork process scan directly from `/proc/<pid>/cmdline`.
/// ONLY safe when running with actual euid == 0 (otherwise Android hidepid=2 hides Roblox apps!).
pub fn scan_proc_direct() -> Option<HashSet<String>> {
    if unsafe { libc::geteuid() } != 0 {
        return None;
    }
    let rd = fs::read_dir("/proc").ok()?;
    let mut procs = HashSet::with_capacity(256);
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(ns) = name.to_str() else { continue };
        if !ns.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let cmdline = entry.path().join("cmdline");
        if let Ok(bytes) = fs::read(&cmdline) {
            if let Some(first) = bytes.split(|&b| b == 0).next() {
                if !first.is_empty() {
                    if let Ok(s) = std::str::from_utf8(first) {
                        let t = s.trim();
                        if !t.is_empty() {
                            procs.insert(t.to_string());
                        }
                    }
                }
            }
        }
    }
    // A real Android system has 80-300+ processes; < 25 means restricted /proc view -> fall back to `su -c ps`
    if procs.len() > 25 {
        Some(procs)
    } else {
        None
    }
}

pub fn snapshot() -> (HashSet<String>, String, bool) {
    let fg_flag = SNAP_FG.load(Ordering::Relaxed);
    let lock = SNAP_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(g) = lock.lock() {
        if let Some(ref c) = *g {
            if c.fg_flag == fg_flag && c.ts.elapsed() < Duration::from_secs(5) {
                return (c.procs.clone(), c.fg.clone(), c.ps_ok);
            }
        }
    }

    let (procs, fg, ps_ok) = if !fg_flag {
        if let Some(direct) = scan_proc_direct() {
            (direct, String::new(), true)
        } else {
            shell_snapshot(false)
        }
    } else {
        shell_snapshot(true)
    };

    if let Ok(mut g) = lock.lock() {
        *g = Some(SnapCache {
            ts: Instant::now(),
            fg_flag,
            procs: procs.clone(),
            fg: fg.clone(),
            ps_ok,
        });
    }
    (procs, fg, ps_ok)
}

fn shell_snapshot(with_fg: bool) -> (HashSet<String>, String, bool) {
    let mut cmd = "ps -A -o NAME 2>/dev/null".to_string();
    if with_fg {
        cmd.push_str("; echo '@@FG@@'; dumpsys window 2>/dev/null | grep -E 'mCurrentFocus|mFocusedApp'");
    }
    let (_, out) = sh(&cmd, is_root(), 30);
    let (names, fg) = match out.split_once("@@FG@@") {
        Some((a, b)) => (a, b.to_string()),
        None => (out.as_str(), String::new()),
    };
    let procs: HashSet<String> = names
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "NAME")
        .map(String::from)
        .collect();
    let ok = procs.len() > 25;
    (procs, fg, ok)
}

pub fn pkg_installed(pkg: &str) -> bool {
    let (rc, out) = sh(&format!("pm path {}", sh_quote(pkg)), is_root(), 12);
    rc == 0 && out.contains("package:")
}

/// Detect any OTHER running `rejoin.py` or `garnt-rejoin` process so two rejoiners never fight each other!
pub fn find_other_rejoiners() -> Vec<(u32, String)> {
    let my_pid = std::process::id();
    let ppid = unsafe { libc::getppid() as u32 };
    let (_, out) = sh("ps -A -o PID,ARGS 2>/dev/null || ps -ef 2>/dev/null", is_root(), 15);
    let mut found = Vec::new();
    for line in out.lines() {
        let t = line.trim();
        let lo = t.to_ascii_lowercase();
        if !(lo.contains("rejoin.py") || lo.contains("garnt-rejoin")) {
            continue;
        }
        if lo.contains("grep ") || lo.contains("ps -a") {
            continue;
        }
        let mut parts = t.split_whitespace();
        let first = parts.next().unwrap_or("");
        let pid_opt = first
            .parse::<u32>()
            .ok()
            .or_else(|| parts.next().and_then(|s| s.parse::<u32>().ok()));
        if let Some(pid) = pid_opt {
            if pid != my_pid && pid != ppid && pid > 1 {
                found.push((pid, t.chars().take(100).collect()));
            }
        }
    }
    found
}

pub fn kill_other_rejoiners() -> usize {
    let others = find_other_rejoiners();
    if others.is_empty() {
        return 0;
    }
    let pids: Vec<String> = others.iter().map(|(p, _)| p.to_string()).collect();
    sh(&format!("kill {} 2>/dev/null; sleep 1; kill -9 {} 2>/dev/null", pids.join(" "), pids.join(" ")), is_root(), 12);
    others.len()
}

pub fn foreground_text() -> String {
    if SNAP_FG.load(Ordering::Relaxed) {
        return snapshot().1;
    }
    let (_, out) = sh(
        "dumpsys window 2>/dev/null | grep -E 'mCurrentFocus|mFocusedApp'",
        true,
        20,
    );
    out
}

pub fn proc_alive(pkg: &str) -> bool {
    let (procs, _, ps_ok) = snapshot();
    if procs.contains(pkg) {
        return true;
    }
    if is_root() && ps_ok {
        return false;
    }
    pidof_alive(pkg)
}

pub fn pidof_alive(pkg: &str) -> bool {
    let (rc, out) = sh(&format!("pidof {}", sh_quote(pkg)), is_root(), 10);
    if rc != 0 || out.contains("not found") {
        return false;
    }
    out.split_whitespace()
        .any(|tok| !tok.is_empty() && tok.bytes().all(|b| b.is_ascii_digit()))
}

pub fn mem_available_mb() -> Option<u64> {
    let txt = fs::read_to_string("/proc/meminfo").ok()?;
    let mut avail = None;
    let mut free = 0u64;
    let mut cached = 0u64;
    for line in txt.lines() {
        if let Some((k, rest)) = line.split_once(':') {
            let kb = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
            match k {
                "MemAvailable" => avail = Some(kb),
                "MemFree" => free = kb,
                "Cached" => cached = kb,
                _ => {}
            }
        }
    }
    Some(avail.unwrap_or(free + cached) / 1024)
}

pub fn sys_load() -> Option<f64> {
    let txt = fs::read_to_string("/proc/loadavg").ok()?;
    txt.split_whitespace().next()?.parse::<f64>().ok()
}

pub fn cpu_text() -> String {
    fn sample() -> Option<(u64, u64)> {
        let txt = fs::read_to_string("/proc/stat").ok()?;
        let line = txt.lines().next()?;
        let vals: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|v| v.parse().ok())
            .collect();
        if vals.len() < 4 {
            return None;
        }
        let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
        let total: u64 = vals.iter().sum();
        Some((total, idle))
    }
    if let Some((t1, i1)) = sample() {
        thread::sleep(Duration::from_millis(250));
        if let Some((t2, i2)) = sample() {
            let dt = t2.saturating_sub(t1);
            let di = i2.saturating_sub(i1);
            if dt > 0 {
                let pct = ((dt - di) as f64 / dt as f64) * 100.0;
                return format!("{:.0}%", pct);
            }
        }
    }
    sys_load()
        .map(|l| format!("~load {:.1}", l))
        .unwrap_or_else(|| "-".into())
}

pub fn apply_perf(cfg: &ConfigData) {
    if cfg.performance.low_cpu {
        unsafe {
            libc::nice(10);
        }
    }
}

pub fn wake_lock(on: bool) {
    if on {
        let _ = sh("termux-wake-lock", false, 8);
        if is_root() {
            let _ = fs::write("/sys/power/wake_lock", b"garnt_rejoin\n")
                .or_else(|_| {
                    sh("echo garnt_rejoin > /sys/power/wake_lock", true, 8);
                    Ok::<(), std::io::Error>(())
                });
        }
    } else {
        let _ = sh("termux-wake-unlock", false, 8);
        if is_root() {
            let _ = fs::write("/sys/power/wake_unlock", b"garnt_rejoin\n")
                .or_else(|_| {
                    sh("echo garnt_rejoin > /sys/power/wake_unlock", true, 8);
                    Ok::<(), std::io::Error>(())
                });
        }
    }
}

pub fn uid_packages() -> HashMap<u32, String> {
    let lock = UID_MAP_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(g) = lock.lock() {
        if let Some((ts, ref map)) = *g {
            if ts.elapsed() < Duration::from_secs(600) {
                return map.clone();
            }
        }
    }
    let (_, out) = sh("pm list packages -U", is_root(), 35);
    let mut map = HashMap::new();
    for line in out.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("package:") {
            let mut parts = rest.split_whitespace();
            if let (Some(pkg), Some(uid_tok)) = (parts.next(), parts.next()) {
                if let Some(uid_str) = uid_tok.strip_prefix("uid:") {
                    if let Ok(uid) = uid_str.parse::<u32>() {
                        map.insert(uid, pkg.to_string());
                    }
                }
            }
        }
    }
    if let Ok(mut g) = lock.lock() {
        *g = Some((Instant::now(), map.clone()));
    }
    map
}

pub fn scan_packages(prefixes: &[String]) -> Vec<String> {
    let mut out = String::new();
    let root_modes: &[bool] = if is_root() { &[true, false] } else { &[false] };
    'outer: for &r in root_modes {
        for cmd in ["pm list packages", "cmd package list packages"] {
            let (_, o) = sh(cmd, r, 35);
            if o.contains("package:") {
                out = o;
                break 'outer;
            }
        }
    }
    let mut set = HashSet::new();
    for line in out.lines() {
        if let Some(pkg) = line.trim().strip_prefix("package:") {
            let name = pkg.trim();
            if prefixes.iter().any(|p| name.starts_with(p.as_str())) {
                set.insert(name.to_string());
            }
        }
    }
    let main_pref = prefixes.first().map(|s| s.as_str()).unwrap_or("");
    let mut v: Vec<String> = set.into_iter().collect();
    v.sort_by(|a, b| {
        let ka = (a != "com.roblox.client", !a.starts_with(main_pref), a.as_str());
        let kb = (b != "com.roblox.client", !b.starts_with(main_pref), b.as_str());
        ka.cmp(&kb)
    });
    v
}

/// Return `(uri, place_id)` or `None`.
pub fn parse_link(link: &str) -> Option<(String, String)> {
    let s = link.trim();
    if s.is_empty() {
        return None;
    }
    if s.len() >= 3 && s.bytes().all(|b| b.is_ascii_digit()) {
        return Some((format!("roblox://placeID={}", s), s.to_string()));
    }
    let lo = s.to_ascii_lowercase();
    if lo.starts_with("roblox://") || lo.starts_with("robloxmobile://") {
        let pid = extract_digits_after_ci(s, "placeid=").unwrap_or_default();
        return Some((s.to_string(), pid));
    }
    if let Some(idx) = lo.find("roblox.com/") {
        let tail = &s[idx + "roblox.com/".len()..];
        // Support Roblox share links (e.g. https://www.roblox.com/share?code=XXX&type=Server)
        // Clones often only register roblox:// scheme, not https:// App Links!
        if tail.to_ascii_lowercase().starts_with("share?") {
            if let Some(code) = extract_token_after(s, "code=") {
                let typ = extract_token_after(s, "type=").unwrap_or_else(|| "Server".into());
                return Some((
                    format!("roblox://navigation/share_links?code={}&type={}", code, typ),
                    String::new(),
                ));
            }
        }
        if let Some(gidx) = tail.to_ascii_lowercase().find("games/") {
            let after = &tail[gidx + 6..];
            let pid: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !pid.is_empty() {
                let code = extract_token_after(s, "privateServerLinkCode=");
                let uri = match code {
                    Some(c) if !c.is_empty() => format!("roblox://placeID={}&linkCode={}", pid, c),
                    _ => format!("roblox://placeID={}", pid),
                };
                return Some((uri, pid));
            }
        }
    }
    if lo.starts_with("http://roblox.com/")
        || lo.starts_with("https://roblox.com/")
        || lo.starts_with("http://www.roblox.com/")
        || lo.starts_with("https://www.roblox.com/")
        || lo.starts_with("http://ro.blox.com/")
        || lo.starts_with("https://ro.blox.com/")
    {
        return Some((s.to_string(), String::new()));
    }
    None
}

fn extract_digits_after_ci(hay: &str, needle_lo: &str) -> Option<String> {
    let lo = hay.to_ascii_lowercase();
    let idx = lo.find(needle_lo)?;
    let digits: String = hay[idx + needle_lo.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() { None } else { Some(digits) }
}

fn extract_token_after(hay: &str, needle: &str) -> Option<String> {
    let idx = hay.find(needle)?;
    let tok: String = hay[idx + needle.len()..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if tok.is_empty() { None } else { Some(tok) }
}

pub fn link_for(cfg: &ConfigData, pkg: &str) -> String {
    if let Some(own) = cfg.game_links.get(pkg) {
        if !own.trim().is_empty() && parse_link(own).is_some() {
            return own.clone();
        }
    }
    cfg.game_link.clone()
}

pub fn open_game(pkg: &str, uri: &str, force_stop: bool) -> (bool, String) {
    if is_root() && force_stop && proc_alive(pkg) {
        if let Some(cmd) = stop_cmd(pkg, "relaunch") {
            sh(&cmd, true, 20);
            thread::sleep(Duration::from_secs(2));
        }
    }
    let start_cmd = format!(
        "{} start -a android.intent.action.VIEW -d {} -p {} -f 0x10008000",
        am_bin(),
        sh_quote(uri),
        sh_quote(pkg)
    );
    let (rc, out) = sh(&start_cmd, is_root(), 30);
    let lo = out.to_ascii_lowercase();
    if rc != 0 || lo.contains("error") || lo.contains("exception") || lo.contains("unable to resolve") {
        // Check if package is actually installed before retrying
        if !pkg_installed(pkg) {
            return (false, format!("MISSING_PKG: ไม่พบแอป {} ในเครื่อง (อาจถูกลบหรือปิดใช้งาน)", pkg));
        }
        let monkey = format!(
            "monkey -p {} -c android.intent.category.LAUNCHER 1",
            sh_quote(pkg)
        );
        let (rc2, out2) = sh(&monkey, is_root(), 30);
        if rc2 != 0 {
            let msg = scrub(&format!("{} | {}", out.trim(), out2.trim()));
            return (false, msg.chars().take(180).collect());
        }
        return (true, "เปิดแอปแล้วแต่ลิงก์เกมไม่ทำงาน (ใช้ launcher แทน)".into());
    }
    (true, "ok".into())
}

pub fn take_shot(pkg: &str) -> Option<PathBuf> {
    if !is_root() {
        return None;
    }
    let suffix = pkg.rsplit('.').next().unwrap_or("app");
    let name = format!("{}_{}.png", Local::now().format("%Y%m%d_%H%M%S"), suffix);
    let fp = paths().shot_dir.join(name);
    let cmd = format!("screencap -p {}", sh_quote(&fp.to_string_lossy()));
    let (rc, _) = sh(&cmd, true, 20);
    if rc == 0 && fs::metadata(&fp).map(|m| m.len() > 1000).unwrap_or(false) {
        prune_shots(20);
        Some(fp)
    } else {
        let _ = fs::remove_file(&fp);
        None
    }
}

fn prune_shots(keep: usize) {
    let Ok(rd) = fs::read_dir(&paths().shot_dir) else { return };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("png"))
        .collect();
    files.sort();
    if files.len() > keep {
        for old in &files[..files.len() - keep] {
            let _ = fs::remove_file(old);
        }
    }
}

fn home_pkg() -> String {
    let lock = HOME_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(g) = lock.lock() {
        if let Some((ts, ref s)) = *g {
            if ts.elapsed() < Duration::from_secs(3600) {
                return s.clone();
            }
        }
    }
    let (_, o) = sh(
        "cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.HOME",
        true,
        15,
    );
    let mut res = String::new();
    for line in o.lines().rev() {
        let t = line.trim();
        if let Some((pkg, _)) = t.split_once('/') {
            if valid_pkg_name(pkg) {
                res = pkg.to_string();
                break;
            }
        }
    }
    if let Ok(mut g) = lock.lock() {
        *g = Some((Instant::now(), res.clone()));
    }
    res
}

fn protected_lists(cfg: &ConfigData) -> (Vec<String>, HashSet<String>) {
    let mut prot: Vec<String> = cfg
        .ram
        .protect
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    for p in cfg.prefixes() {
        prot.push(p.to_ascii_lowercase());
    }
    for x in ["termux", "magisk", "controlthescreenorientation"] {
        prot.push(x.to_string());
    }
    for x in EXTRA_PROTECT {
        prot.push((*x).to_string());
    }
    let mut keep: HashSet<String> = cfg.detected.iter().cloned().collect();
    for k in KEEP_PKGS {
        keep.insert((*k).to_string());
    }
    let hp = home_pkg();
    if !hp.is_empty() {
        keep.insert(hp);
    }
    (prot, keep)
}

fn third_party_pkgs() -> HashSet<String> {
    let (_, out) = sh("pm list packages -3", true, 30);
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("package:"))
        .map(|s| s.trim().to_string())
        .collect()
}

pub fn drop_ram(cfg: &ConfigData) -> (bool, Option<u64>, Option<u64>, String) {
    if !is_root() {
        return (false, None, None, "ต้องใช้รูท".into());
    }
    let before = mem_available_mb();
    let mut steps: Vec<(&str, bool, String)> = Vec::new();
    let drop_lock = DROP_CACHES_OK.get_or_init(|| Mutex::new(None));
    let mut drop_ok = *drop_lock.lock().unwrap();
    if drop_ok.is_none() {
        let (rc, _) = sh("[ -w /proc/sys/vm/drop_caches ]", true, 10);
        drop_ok = Some(rc == 0);
        *drop_lock.lock().unwrap() = drop_ok;
        if drop_ok == Some(false) {
            steps.push(("drop_caches", false, "unavailable (read-only)".into()));
        }
    }
    let level = cfg.ram.drop_level.clamp(1, 3);
    if drop_ok == Some(false) && !cfg.ram.kill_cached && !cfg.ram.kill_others {
        // Cloud phone containers lock /proc/sys/vm/drop_caches read-only; skip cleanly without error spam.
        return (true, before, before, "skipped (cloud phone drop_caches read-only)".into());
    }
    if drop_ok == Some(true) {
        let ok = fs::write("/proc/sys/vm/drop_caches", format!("{}\n", level)).is_ok()
            || sh(&format!("echo {} > /proc/sys/vm/drop_caches", level), true, 15).0 == 0;
        if ok {
            steps.push(("drop_caches", true, format!("level {}", level)));
        } else {
            *drop_lock.lock().unwrap() = Some(false);
            steps.push(("drop_caches", false, "denied".into()));
        }
    }

    let (prot, keep) = protected_lists(cfg);
    if cfg.ram.kill_cached {
        let mut victims: Vec<String> = third_party_pkgs()
            .into_iter()
            .filter(|p| {
                let lo = p.to_ascii_lowercase();
                !keep.contains(p) && !prot.iter().any(|x| lo.contains(x.as_str()))
            })
            .collect();
        victims.sort();
        victims.truncate(80);
        if !victims.is_empty() {
            let cmd = victims
                .iter()
                .map(|p| format!("{} kill {}", am_bin(), sh_quote(p)))
                .collect::<Vec<_>>()
                .join("; ");
            sh(&cmd, true, 45);
            steps.push(("kill-cached", true, format!("bg kill: {} apps", victims.len())));
        } else {
            steps.push(("kill-cached", true, "nothing to close".into()));
        }
    }
    if cfg.ram.kill_others {
        let (procs, _, ps_ok) = snapshot();
        if !ps_ok {
            steps.push(("kill-others", true, "skipped (no proc list)".into()));
        } else {
            let running: HashSet<String> = procs
                .into_iter()
                .map(|p| p.split(':').next().unwrap_or("").to_string())
                .collect();
            let mut victims: Vec<String> = third_party_pkgs()
                .into_iter()
                .filter(|p| {
                    let lo = p.to_ascii_lowercase();
                    running.contains(p)
                        && !keep.contains(p)
                        && !prot.iter().any(|x| lo.contains(x.as_str()))
                })
                .collect();
            victims.sort();
            let cmds: Vec<String> = victims
                .iter()
                .filter_map(|p| stop_cmd(p, "kill_others"))
                .collect();
            if !cmds.is_empty() {
                sh(&cmds.join("; "), true, 45);
                steps.push(("kill-others", true, format!("closed {}", cmds.len())));
            } else {
                steps.push(("kill-others", true, "nothing to close".into()));
            }
        }
    }

    thread::sleep(Duration::from_secs(1));
    let after = mem_available_mb();
    let detail = steps
        .iter()
        .map(|(n, _, m)| format!("{}: {}", n, m))
        .collect::<Vec<_>>()
        .join("; ");
    let any_ok = steps.iter().any(|(_, ok, _)| *ok);
    log_info(&format!("ram steps: {}", detail));
    (any_ok, before, after, detail)
}

pub fn peer_uid(client_port: u16, server_port: u16) -> Option<u32> {
    for fp in ["/proc/net/tcp6", "/proc/net/tcp"] {
        let Ok(txt) = fs::read_to_string(fp) else { continue };
        for line in txt.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() <= 7 {
                continue;
            }
            let local_port = cols[1]
                .rsplit_once(':')
                .and_then(|(_, p)| u16::from_str_radix(p, 16).ok());
            let rem_port = cols[2]
                .rsplit_once(':')
                .and_then(|(_, p)| u16::from_str_radix(p, 16).ok());
            if local_port == Some(client_port) && rem_port == Some(server_port) {
                if let Ok(uid) = cols[7].parse::<u32>() {
                    return Some(uid);
                }
            }
        }
    }
    None
}

pub fn launch_all_roblox(cfg: &ConfigData) {
    let pkgs = cfg.selected_packages();
    let delay = cfg.open_all_delay;
    for (idx, pkg) in pkgs.iter().enumerate() {
        let link = link_for(cfg, pkg);
        if let Some((uri, _)) = parse_link(&link) {
            let (ok, msg) = open_game(pkg, &uri, false);
            println!("  [{}/{}] {} -> {}", idx + 1, pkgs.len(), pkg, if ok { "OK" } else { &msg });
        } else {
            let (rc, _) = sh(
                &format!("monkey -p {} -c android.intent.category.LAUNCHER 1", sh_quote(pkg)),
                is_root(),
                20,
            );
            println!("  [{}/{}] {} -> {}", idx + 1, pkgs.len(), pkg, if rc == 0 { "OK (launcher)" } else { "ERR" });
        }
        if idx + 1 < pkgs.len() && delay > 0 {
            thread::sleep(Duration::from_secs(delay));
        }
    }
}

pub fn kill_all_roblox(cfg: &ConfigData) {
    if !is_root() {
        println!("  ต้องใช้สิทธิ์รูทเพื่อปิดแอป");
        return;
    }
    let pkgs = cfg.selected_packages();
    let cmds: Vec<String> = pkgs
        .iter()
        .filter_map(|p| stop_cmd(p, "close_all"))
        .collect();
    if !cmds.is_empty() {
        sh(&cmds.join("; "), true, 45);
        println!("  ปิดแอป Roblox แล้ว {} ตัว", cmds.len());
    }
}
