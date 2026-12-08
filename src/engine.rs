use crate::config::{
    hide_name, hide_users, is_streamer, log_info, scrub, set_streamer, tr, ConfigData, VERSION,
};
use crate::heartbeat::{cap_txt, now_f64, Heartbeats};
use crate::notify::{tg_get_updates, tg_send_photo, tg_send_text, ConsoleHook, Hook, TG_HELP};
use crate::roblox_api::{
    inject_cookie, read_cookies, set_cookie_lines, RobloxClient,
};
use crate::sys_android::{
    cpu_text, drop_ram, foreground_text, is_root, link_for, mem_available_mb, open_game,
    parse_link, pidof_alive, proc_alive, set_snap_fg, sys_load, take_shot, wake_lock,
};
use chrono::Local;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

pub fn fmt_dur(sec: f64) -> String {
    let s = sec.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

pub fn reason_label(reason: &str) -> &'static str {
    match reason {
        "dead" => tr("แอปปิด/ค้าง (ไม่พบโปรเซส)", "App closed/crashed (process not found)"),
        "background" => tr("แอปไม่ได้อยู่หน้าจอ", "App not in foreground"),
        "noheartbeat" => tr("ไม่มี heartbeat จากสคริปต์ในเกม", "No heartbeat from in-game script"),
        "disconnected" => tr(
            "พบหน้าต่าง Disconnected (เช่น Error Code 277)",
            "Disconnected dialog detected (e.g. Error 277)",
        ),
        "notingame" => tr("ไม่ได้อยู่ในเกม", "Not in game"),
        "timed" => tr("รีจอยตามเวลาที่ตั้งไว้", "Scheduled timed rejoin"),
        _ => "unknown",
    }
}

pub fn state_label(st: &str) -> (&'static str, &'static str) {
    match st {
        "queued" => (tr("รอคิวเปิด", "Queued"), "\x1b[2m"),
        "launching" => (tr("กำลังเปิดแอป", "Launching"), "\x1b[36m"),
        "joining" => (tr("กำลังเข้าเกม", "Joining"), "\x1b[33m"),
        "teleporting" => (tr("เปลี่ยนแมพ/รอโหลด", "Teleporting"), "\x1b[36m"),
        "ok" => (tr("ปกติ", "OK"), "\x1b[1;32m"),
        "unknown" => (tr("ไม่ทราบสถานะ", "Unknown"), "\x1b[35m"),
        "backoff" => (tr("รอรีจอย", "Backoff"), "\x1b[1;31m"),
        "stopped" => (tr("หยุดแล้ว", "Stopped"), "\x1b[2m"),
        "paused" => (tr("หยุดชั่วคราว", "Paused"), "\x1b[33m"),
        _ => ("?", ""),
    }
}

pub const CONSOLE_HELP: &str =
    "rejoin <n|all> | pause <n|all> | resume <n|all> | status | ram | shot | streamer | lite | help | quit";

pub struct InstState {
    pub idx: usize,
    pub pkg: String,
    pub label: String,
    pub cookie: Option<String>,
    pub client: Option<Arc<RobloxClient>>,
    pub uid: Option<u64>,
    pub user: String,
    pub cookie_bad: bool,
    pub pres_at: f64,
    pub pres_val: Option<bool>,
    pub cmd: String,
    pub paused: bool,
    pub state: String,
    pub detail: String,
    pub fails: u32,
    pub rejoins: u32,
    pub launched_at: f64,
    pub ok_since: Option<f64>,
    pub next_at: f64,
    pub fail_ts: VecDeque<f64>,
    pub alert_at: f64,
    pub banned: bool,
    pub bad_handled: bool,
    pub mod_at: f64,
    pub chal_at: f64,
    pub acct_since: f64,
    pub proc_miss_at: f64,
    pub hb_seen: bool,
    pub hb_miss: u32,
    pub hb_warned: bool,
    pub out_since: f64,
    pub out_hits: u32,
    pub err_since: f64,
    pub hb_api_warned: bool,
}

pub struct InstHandle {
    pub st: Mutex<InstState>,
    pub wake_mu: Mutex<bool>,
    pub wake_cv: Condvar,
}

impl InstHandle {
    pub fn new(idx: usize, pkg: String, cookie: Option<String>) -> Arc<Self> {
        let now = now_f64();
        let label = format!("#{} {}", idx, pkg);
        let client = cookie.as_deref().map(|c| Arc::new(RobloxClient::new(c)));
        Arc::new(Self {
            st: Mutex::new(InstState {
                idx,
                pkg,
                label,
                cookie,
                client,
                uid: None,
                user: String::new(),
                cookie_bad: false,
                pres_at: 0.0,
                pres_val: None,
                cmd: String::new(),
                paused: false,
                state: "queued".into(),
                detail: String::new(),
                fails: 0,
                rejoins: 0,
                launched_at: 0.0,
                ok_since: None,
                next_at: 0.0,
                fail_ts: VecDeque::with_capacity(50),
                alert_at: 0.0,
                banned: false,
                bad_handled: false,
                mod_at: 0.0,
                chal_at: 0.0,
                acct_since: now,
                proc_miss_at: 0.0,
                hb_seen: false,
                hb_miss: 0,
                hb_warned: false,
                out_since: 0.0,
                out_hits: 0,
                err_since: 0.0,
                hb_api_warned: false,
            }),
            wake_mu: Mutex::new(false),
            wake_cv: Condvar::new(),
        })
    }

    pub fn notify(&self) {
        let mut g = self.wake_mu.lock().unwrap();
        *g = true;
        self.wake_cv.notify_all();
    }

    pub fn wait_timeout(&self, dur: Duration) -> bool {
        let mut g = self.wake_mu.lock().unwrap();
        if *g {
            *g = false;
            return true;
        }
        let (mut g2, _) = self.wake_cv.wait_timeout(g, dur).unwrap();
        let woke = *g2;
        *g2 = false;
        woke
    }

    pub fn send_cmd(&self, cmd: &str) {
        self.st.lock().unwrap().cmd = cmd.to_string();
        self.notify();
    }
}

pub struct Engine {
    pub cfg: Arc<Mutex<ConfigData>>,
    pub hook: Hook,
    pub chook: ConsoleHook,
    pub default_uri: String,
    pub insts: Vec<Arc<InstHandle>>,
    pub hb: Option<Heartbeats>,
    pub stop: Arc<AtomicBool>,
    gate: Mutex<f64>,
    pres_lock: Mutex<()>,
    swap_lock: Mutex<()>,
    bad_spares: Mutex<HashSet<String>>,
    events: Mutex<VecDeque<(String, String, &'static str)>>,
    threads: Mutex<Vec<thread::JoinHandle<()>>>,
    pub t0: f64,
    last_ram_alert: Mutex<f64>,
    last_dropall: Mutex<f64>,
    stat_cache: Mutex<(f64, Option<u64>, Option<f64>)>,
    lite_mode: AtomicBool,
}

impl Engine {
    pub fn new(
        cfg: Arc<Mutex<ConfigData>>,
        hook: Hook,
        chook: ConsoleHook,
        default_uri: String,
        insts: Vec<Arc<InstHandle>>,
        hb: Option<Heartbeats>,
    ) -> Arc<Self> {
        let lite = cfg.lock().unwrap().performance.lite_ui;
        Arc::new(Self {
            cfg,
            hook,
            chook,
            default_uri,
            insts,
            hb,
            stop: Arc::new(AtomicBool::new(false)),
            gate: Mutex::new(0.0),
            pres_lock: Mutex::new(()),
            swap_lock: Mutex::new(()),
            bad_spares: Mutex::new(HashSet::new()),
            events: Mutex::new(VecDeque::with_capacity(12)),
            threads: Mutex::new(Vec::new()),
            t0: now_f64(),
            last_ram_alert: Mutex::new(0.0),
            last_dropall: Mutex::new(0.0),
            stat_cache: Mutex::new((0.0, None, None)),
            lite_mode: AtomicBool::new(lite),
        })
    }

    pub fn event(&self, msg: &str, ansi: &'static str) {
        let clean = scrub(msg);
        let ts = Local::now().format("%H:%M:%S").to_string();
        {
            let mut ev = self.events.lock().unwrap();
            if ev.len() >= 10 {
                ev.pop_front();
            }
            ev.push_back((ts.clone(), clean.clone(), ansi));
        }
        log_info(&clean);
        self.chook.push(&format!("{} {}", ts, clean));
    }

    pub fn interval(&self) -> u64 {
        self.cfg.lock().unwrap().check_interval.max(10)
    }

    pub fn tp_grace(&self) -> f64 {
        self.cfg.lock().unwrap().teleport_grace.max(30) as f64
    }

    pub fn hb_timeout(&self) -> f64 {
        let c = self.cfg.lock().unwrap();
        let iv = c.heartbeat.interval;
        let to = c.heartbeat.timeout;
        (2 * iv + 5).max(to) as f64
    }

    fn sleep_interruptible(&self, secs: f64) -> bool {
        let end = now_f64() + secs.max(0.0);
        while !self.stop.load(Ordering::Relaxed) {
            let left = end - now_f64();
            if left <= 0.0 {
                return false;
            }
            thread::sleep(Duration::from_millis((left * 1000.0).min(200.0) as u64));
        }
        true
    }

    pub fn start(self: &Arc<Self>) {
        let (fg_chk, pkgs_joined, iv) = {
            let c = self.cfg.lock().unwrap();
            let pj = self
                .insts
                .iter()
                .map(|i| i.st.lock().unwrap().pkg.clone())
                .collect::<Vec<_>>()
                .join(", ");
            (is_root() && c.auto.foreground_check, pj, c.check_interval.max(10))
        };
        set_snap_fg(fg_chk);

        let mode = if is_root() { "ROOT" } else { "NO-ROOT" };
        self.event(
            &format!(
                "เริ่มทำงาน {} อินสแตนซ์ (โหมด {} | Rust v{})",
                self.insts.len(),
                mode,
                VERSION
            ),
            "\x1b[32m",
        );
        self.hook.send(
            "start",
            "▶️ เริ่มรีจอยอัตโนมัติ (Rust)",
            &format!("เริ่มจัดการ {} อินสแตนซ์", self.insts.len()),
            vec![
                ("โหมด".into(), mode.into()),
                ("ตรวจทุก".into(), format!("{}s", iv)),
                ("แพ็กเกจ".into(), pkgs_joined),
            ],
            None,
            false,
        );

        let mut handles = self.threads.lock().unwrap();
        for inst in &self.insts {
            let eng = Arc::clone(self);
            let ins = Arc::clone(inst);
            handles.push(thread::spawn(move || eng.worker(ins)));
        }
        {
            let eng = Arc::clone(self);
            handles.push(thread::spawn(move || eng.housekeeper()));
        }
        {
            let eng = Arc::clone(self);
            handles.push(thread::spawn(move || eng.hb_sequencer()));
        }
        {
            let (tg_on, tok, cid) = {
                let c = self.cfg.lock().unwrap();
                (
                    c.remote.enabled && !c.remote.bot_token.is_empty() && !c.remote.chat_id.is_empty(),
                    c.remote.bot_token.clone(),
                    c.remote.chat_id.clone(),
                )
            };
            if tg_on {
                let eng = Arc::clone(self);
                self.event("บอท Telegram ควบคุมระยะไกลทำงาน (/help)", "\x1b[32m");
                handles.push(thread::spawn(move || eng.telegram_loop(tok, cid)));
            }
        }
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        for i in &self.insts {
            i.notify();
        }
        let handles: Vec<_> = self.threads.lock().unwrap().drain(..).collect();
        for h in handles {
            let _ = h.join();
        }
        wake_lock(false);
        set_snap_fg(false);
        let up = fmt_dur(now_f64() - self.t0);
        self.event(&format!("หยุดการทำงาน (รันมา {})", up), "\x1b[33m");
        let fields: Vec<(String, String)> = self
            .insts
            .iter()
            .map(|i| {
                let g = i.st.lock().unwrap();
                (g.pkg.clone(), format!("รีจอย {} ครั้ง", g.rejoins))
            })
            .collect();
        self.hook.send(
            "stop",
            "⏹️ หยุดรีจอยอัตโนมัติ",
            &format!("รันมาแล้ว {}", up),
            fields,
            None,
            true,
        );
    }

    fn next_tick(&self) -> f64 {
        let iv = self.interval() as f64;
        let elapsed = (now_f64() - self.t0).max(0.0);
        self.t0 + ((elapsed / iv).floor() + 1.0) * iv
    }

    // ----------------------------------------------------------------- Heartbeat helpers

    fn latest_hb(&self, inst: &InstState) -> Option<crate::heartbeat::HbRec> {
        let enabled = self.cfg.lock().unwrap().heartbeat.enabled;
        if !enabled {
            return None;
        }
        let hb = self.hb.as_ref()?;
        hb.latest(&inst.pkg, inst.idx, inst.uid, &inst.user, inst.launched_at)
    }

    pub fn in_tp_grace(&self, inst: &InstState, now: f64) -> (bool, u64) {
        let Some(rec) = self.latest_hb(inst) else {
            return (false, 0);
        };
        if rec.ts < inst.launched_at || rec.tp_ts <= 0.0 || rec.tp_ts < inst.launched_at {
            return (false, 0);
        }
        let left = self.tp_grace() - (now - rec.tp_ts);
        if left > 0.0 {
            (true, left.ceil() as u64)
        } else {
            (false, 0)
        }
    }

    fn hb_state(&self, inst: &mut InstState, now: f64) -> Option<(&'static str, String)> {
        let rec = self.latest_hb(inst)?;
        if rec.ts < inst.launched_at {
            return Some(("stale", "ยังไม่มี heartbeat หลังเปิดเกมใหม่".into()));
        }
        if !rec.user.is_empty() && inst.user.is_empty() {
            inst.user = rec.user.clone();
        }
        if inst.uid.is_none() {
            if let Ok(u) = rec.uid.parse::<u64>() {
                if u > 0 {
                    inst.uid = Some(u);
                }
            }
        }
        let age = (now - rec.ts).max(0.0);
        let to = self.hb_timeout();
        if !rec.err.is_empty() && age <= to {
            return Some(("err", format!("Disconnected: {}", rec.err)));
        }
        let who = if !rec.user.is_empty() {
            format!(" [{}]", rec.user)
        } else {
            String::new()
        };
        if age <= to {
            let tag = if rec.loading {
                format!("กำลังโหลดด่าน ({}s ก่อน)", age as u64)
            } else {
                format!("heartbeat {}s ก่อน", age as u64)
            };
            let fps_s = if !rec.fps.is_empty() {
                format!(" | FPS {}{}", rec.fps, cap_txt(&rec))
            } else {
                String::new()
            };
            Some(("ok", format!("{}{}{}", tag, who, fps_s)))
        } else {
            Some(("stale", format!("ไม่มี heartbeat มา {}s{}", age as u64, who)))
        }
    }

    fn hb_fresh(&self, inst: &InstState, now: f64) -> bool {
        let Some(rec) = self.latest_hb(inst) else {
            return false;
        };
        if rec.ts < inst.launched_at || !rec.err.is_empty() {
            return false;
        }
        let iv = self.cfg.lock().unwrap().heartbeat.interval;
        let gap = (2 * iv + 5) as f64;
        (now - rec.ts) <= gap
    }

    fn hb_alive(&self, inst: &InstState, now: f64) -> bool {
        let Some(rec) = self.latest_hb(inst) else {
            return false;
        };
        if rec.ts < inst.launched_at || !rec.err.is_empty() {
            return false;
        }
        (now - rec.ts) <= self.hb_timeout()
    }

    // ----------------------------------------------------------------- Presence API (with Batch Coalescing!)

    pub fn presence(&self, inst_h: &Arc<InstHandle>, force: bool) -> Option<bool> {
        let (pres_on, low_cpu) = {
            let c = self.cfg.lock().unwrap();
            (c.auto.presence_check, c.performance.low_cpu)
        };
        if !pres_on {
            return None;
        }

        let (client, mut uid_opt, label) = {
            let mut g = inst_h.st.lock().unwrap();
            if g.cookie.is_none() || g.cookie_bad {
                return None;
            }
            if g.client.is_none() {
                g.client = g.cookie.as_deref().map(|ck| Arc::new(RobloxClient::new(ck)));
            }
            (g.client.clone()?, g.uid, g.label.clone())
        };

        if uid_opt.is_none() {
            match client.who_am_i() {
                Ok((uid, name)) => {
                    let mut g = inst_h.st.lock().unwrap();
                    g.uid = Some(uid);
                    g.user = name;
                    uid_opt = Some(uid);
                }
                Err((bad, err)) => {
                    if bad {
                        inst_h.st.lock().unwrap().cookie_bad = true;
                        self.event(&format!("{}: {}", label, err), "\x1b[31m");
                    }
                    return None;
                }
            }
        }
        let uid = uid_opt?;

        let ttl: f64 = if low_cpu { 60.0 } else { 0.0 };
        let cache_ok = |pres_at: f64, pres_val: Option<bool>, now: f64| -> bool {
            if ttl <= 0.0 || pres_at <= 0.0 {
                return false;
            }
            // Cache True for 60s; cache False/None for at most 10s so teleports never stick on stale False!
            let eff = if pres_val == Some(true) { ttl } else { ttl.min(10.0) };
            (now - pres_at) < (eff - 1.0)
        };

        let now = now_f64();
        if !force {
            let g = inst_h.st.lock().unwrap();
            if cache_ok(g.pres_at, g.pres_val, now) {
                return g.pres_val;
            }
        }

        // Batch coalesce across multiple instances when not forced
        if !force && self.insts.len() >= 2 {
            let _pg = self.pres_lock.lock().unwrap();
            let now2 = now_f64();
            {
                let g = inst_h.st.lock().unwrap();
                if cache_ok(g.pres_at, g.pres_val, now2) {
                    return g.pres_val;
                }
            }
            let mut uids = Vec::new();
            let mut targets: Vec<(Arc<InstHandle>, u64)> = Vec::new();
            for x in &self.insts {
                let g = x.st.lock().unwrap();
                if Arc::ptr_eq(x, inst_h)
                    || (g.cookie.is_some()
                        && !g.cookie_bad
                        && g.uid.is_some()
                        && !cache_ok(g.pres_at, g.pres_val, now2 + 5.0))
                {
                    if let Some(u) = g.uid {
                        uids.push(u);
                        targets.push((Arc::clone(x), u));
                    }
                }
            }
            if uids.len() >= 2 {
                if let Some(res) = client.in_game_batch(&uids) {
                    if !res.is_empty() {
                        let ts = now_f64();
                        for (x, u) in targets {
                            if let Some(&v) = res.get(&u) {
                                let mut g = x.st.lock().unwrap();
                                g.pres_val = Some(v);
                                g.pres_at = ts;
                            }
                        }
                        if let Some(&v) = res.get(&uid) {
                            return Some(v);
                        }
                    }
                }
            }
        }

        let val = client.in_game(uid);
        let ts = now_f64();
        let mut g = inst_h.st.lock().unwrap();
        g.pres_val = val;
        g.pres_at = ts;
        val
    }

    // ----------------------------------------------------------------- Recovered-already pre-launch safety check

    fn recovered_already(&self, inst_h: &Arc<InstHandle>, reason: &str) -> bool {
        if reason == "timed" {
            return false;
        }
        let now = now_f64();
        let (pkg, has_err, fresh, in_tp) = {
            let mut g = inst_h.st.lock().unwrap();
            let hs = self.hb_state(&mut g, now);
            let he = matches!(hs, Some(("err", _)));
            let fr = self.hb_fresh(&g, now);
            let (tp, _) = self.in_tp_grace(&g, now);
            (g.pkg.clone(), he, fr, tp)
        };
        if has_err {
            return false;
        }
        if fresh {
            return true;
        }
        if in_tp && (!is_root() || proc_alive(&pkg)) {
            return true;
        }
        if matches!(reason, "notingame" | "noheartbeat" | "dead") {
            if (!is_root() || proc_alive(&pkg)) && self.presence(inst_h, true) == Some(true) {
                return true;
            }
        }
        false
    }

    // ----------------------------------------------------------------- Core Check State Machine

    /// Double-check with `pidof` before ever declaring an app `"dead"` (guards against ps/proc hiccups).
    /// Returns `None` if `pidof` confirms the app IS still running!
    fn confirm_dead(
        &self,
        inst_h: &Arc<InstHandle>,
        pkg: &str,
        now: f64,
        proc_wait: f64,
        wait_msg: &str,
    ) -> Option<(String, String)> {
        let left = {
            let mut g = inst_h.st.lock().unwrap();
            if g.proc_miss_at <= 0.0 {
                g.proc_miss_at = now;
            }
            proc_wait - (now - g.proc_miss_at)
        };
        if left > 0.0 {
            return Some((
                "procwait".into(),
                format!("{} {}s", wait_msg, left.ceil() as u64),
            ));
        }
        if pidof_alive(pkg) {
            inst_h.st.lock().unwrap().proc_miss_at = 0.0;
            return None;
        }
        Some(("dead".into(), reason_label("dead").into()))
    }

    pub fn check(&self, inst_h: &Arc<InstHandle>) -> (String, String) {
        let now = now_f64();
        let (err_confirm, proc_wait, fg_check) = {
            let c = self.cfg.lock().unwrap();
            (c.err_confirm as f64, c.proc_wait as f64, c.auto.foreground_check)
        };

        // Step 1: Heartbeat & Teleport state
        let (pkg, who, hs, rec, in_tp, tp_left, fresh, alive_hb) = {
            let mut g = inst_h.st.lock().unwrap();
            let hs = self.hb_state(&mut g, now);
            let rec = self.latest_hb(&g);
            let (in_tp, tp_left) = self.in_tp_grace(&g, now);
            let fresh = self.hb_fresh(&g, now);
            let alive_hb = self.hb_alive(&g, now);
            let who = if !g.user.is_empty() {
                format!(" [{}]", g.user)
            } else {
                String::new()
            };
            (g.pkg.clone(), who, hs, rec, in_tp, tp_left, fresh, alive_hb)
        };

        // 1A: Error dialog confirmation (20s normal, 45s teleport errors 769-774)
        if let Some(("err", ref msg)) = hs {
            let ec = rec.as_ref().map(|r| r.errcode.as_str()).unwrap_or("");
            let is_tp_err = matches!(ec, "769" | "770" | "771" | "772" | "773" | "774")
                || msg.to_ascii_lowercase().contains("teleport");
            let need = if is_tp_err || in_tp {
                err_confirm.max(45.0)
            } else {
                err_confirm
            };
            let mut g = inst_h.st.lock().unwrap();
            if g.err_since <= 0.0 {
                g.err_since = now;
            }
            let left = need - (now - g.err_since);
            if left > 0.0 {
                return ("errwait".into(), format!("{} (รอยืนยันอีก {}s)", msg, left.ceil() as u64));
            }
            return ("disconnected".into(), msg.clone());
        } else {
            inst_h.st.lock().unwrap().err_since = 0.0;
        }

        // 1B: Explicit OnTeleport grace (only fails if process is confirmed dead by both snapshot + pidof!)
        if in_tp {
            let alive = if is_root() { proc_alive(&pkg) } else { true };
            if alive {
                let mut g = inst_h.st.lock().unwrap();
                g.proc_miss_at = 0.0;
                g.out_since = 0.0;
                g.out_hits = 0;
                return (
                    "tpwait".into(),
                    format!("กำลังเปลี่ยนแมพ/โหลดด่าน (รอสูงสุด {}s){}", tp_left, who),
                );
            }
            if let Some(dead_or_wait) = self.confirm_dead(inst_h, &pkg, now, proc_wait, "ไม่พบโปรเซส รอเช็กซ้ำอีก") {
                return dead_or_wait;
            }
            return (
                "tpwait".into(),
                format!("กำลังเปลี่ยนแมพ/โหลดด่าน (รอสูงสุด {}s){}", tp_left, who),
            );
        }

        let mut result: Option<(String, String)> = None;

        // 1C: Very fresh heartbeat
        if fresh {
            let mut g = inst_h.st.lock().unwrap();
            g.proc_miss_at = 0.0;
            g.out_since = 0.0;
            g.out_hits = 0;
            g.hb_api_warned = false;
            let det = hs.as_ref().map(|(_, d)| d.clone()).unwrap_or_else(|| format!("heartbeat ปกติ{}", who));
            result = Some(("ok".into(), det));
        }

        // 1D: Heartbeat within configured timeout + process alive
        if result.is_none() && alive_hb {
            let alive = if is_root() { proc_alive(&pkg) } else { true };
            if alive {
                inst_h.st.lock().unwrap().proc_miss_at = 0.0;
                let det = hs.as_ref().map(|(_, d)| d.clone()).unwrap_or_else(|| format!("heartbeat ปกติ{}", who));
                result = Some(("ok".into(), det));
            } else if is_root() {
                if let Some(dead_or_wait) = self.confirm_dead(inst_h, &pkg, now, proc_wait, "ไม่พบโปรเซส รอเช็กซ้ำอีก") {
                    return dead_or_wait;
                }
                let det = hs.as_ref().map(|(_, d)| d.clone()).unwrap_or_else(|| format!("heartbeat ปกติ{}", who));
                result = Some(("ok".into(), det));
            }
        }

        // Step 2: Roblox Presence API (with teleport_grace confirmation while app is alive!)
        if result.is_none() {
            match self.presence(inst_h, false) {
                Some(true) => {
                    let mut g = inst_h.st.lock().unwrap();
                    g.proc_miss_at = 0.0;
                    g.out_since = 0.0;
                    g.out_hits = 0;
                    result = Some(("ok".into(), format!("อยู่ในเกม{}", who)));
                }
                Some(false) => {
                    let alive = if is_root() { proc_alive(&pkg) } else { true };
                    if is_root() && !alive {
                        if let Some(dead_or_wait) = self.confirm_dead(inst_h, &pkg, now, proc_wait, "ไม่พบโปรเซส รอเช็ก API/heartbeat อีก") {
                            return dead_or_wait;
                        }
                    }
                    let (left, hits) = {
                        let mut g = inst_h.st.lock().unwrap();
                        g.proc_miss_at = 0.0;
                        if g.out_since <= 0.0 {
                            g.out_since = now;
                            g.out_hits = 1;
                        } else {
                            g.out_hits += 1;
                        }
                        (self.tp_grace() - (now - g.out_since), g.out_hits)
                    };
                    if left > 0.0 || hits < 2 {
                        return (
                            "tpwait".into(),
                            format!("กำลังโหลด/เปลี่ยนแมพ (API ยังไม่ขึ้นในเกม รออีก {}s){}", left.ceil().max(1.0) as u64, who),
                        );
                    }
                    // Final uncached verification before declaring notingame!
                    let fresh_now = {
                        let g = inst_h.st.lock().unwrap();
                        self.hb_fresh(&g, now_f64())
                    };
                    if fresh_now || self.presence(inst_h, true) == Some(true) {
                        let mut g = inst_h.st.lock().unwrap();
                        g.out_since = 0.0;
                        g.out_hits = 0;
                        result = Some(("ok".into(), format!("อยู่ในเกม{}", who)));
                    } else {
                        result = Some(("notingame".into(), format!("{}{}", reason_label("notingame"), who)));
                    }
                }
                None => {}
            }
        }

        // Step 3: Process check (zero-fork /proc when euid==0, else `su -c ps` + pidof double-check)
        if result.is_none() {
            if proc_alive(&pkg) {
                inst_h.st.lock().unwrap().proc_miss_at = 0.0;
                result = Some(("ok".into(), "แอปทำงานอยู่ (ไม่มีข้อมูลสถานะเกม)".into()));
            } else if is_root() {
                if let Some(dead_or_wait) = self.confirm_dead(inst_h, &pkg, now, proc_wait, "ไม่พบโปรเซส รอเช็ก API/heartbeat อีก") {
                    return dead_or_wait;
                }
                result = Some(("ok".into(), "แอปทำงานอยู่ (pidof ยืนยัน)".into()));
            } else {
                return ("unknown".into(), "ไม่ทราบสถานะ (ไม่รูท/ไม่มีคุกกี้)".into());
            }
        }

        let res = result.unwrap();
        if res.0 == "ok" && is_root() && fg_check {
            if !foreground_text().contains(&format!("{}/", pkg)) {
                return ("background".into(), reason_label("background").into());
            }
        }
        res
    }

    // ----------------------------------------------------------------- Worker / Launch / Recover

    fn try_attach_running(&self, inst_h: &Arc<InstHandle>) -> bool {
        let (attach, hb_on) = {
            let c = self.cfg.lock().unwrap();
            (c.auto.attach_running, c.heartbeat.enabled)
        };
        if !attach {
            return false;
        }
        let pkg = inst_h.st.lock().unwrap().pkg.clone();
        if is_root() && !proc_alive(&pkg) {
            return false;
        }
        if hb_on {
            let mut g = inst_h.st.lock().unwrap();
            if let Some(rec) = self.latest_hb(&g) {
                if rec.err.is_empty() && (now_f64() - rec.ts) <= self.hb_timeout() {
                    if !rec.user.is_empty() && g.user.is_empty() {
                        g.user = rec.user;
                    }
                    if g.uid.is_none() {
                        if let Ok(u) = rec.uid.parse::<u64>() {
                            if u > 0 {
                                g.uid = Some(u);
                            }
                        }
                    }
                    return true;
                }
            }
        }
        self.presence(inst_h, false) == Some(true)
    }

    fn worker(self: Arc<Self>, inst_h: Arc<InstHandle>) {
        if self.try_attach_running(&inst_h) {
            let jg = self.cfg.lock().unwrap().join_grace.max(90) as f64;
            let now = now_f64();
            let label = {
                let mut g = inst_h.st.lock().unwrap();
                g.launched_at = now - jg;
                g.ok_since = Some(now);
                g.state = "ok".into();
                g.detail = "แนบดูแลต่อ (เปิดอยู่ในเกมแล้ว)".into();
                g.label.clone()
            };
            self.event(&format!("{}: เปิดและอยู่ในเกมอยู่แล้ว — แนบดูแลต่อโดยไม่รีสตาร์ท", label), "\x1b[32m");
        } else if !self.launch(&inst_h, "start", false, None) {
            inst_h.st.lock().unwrap().state = "stopped".into();
            return;
        }

        while !self.stop.load(Ordering::Relaxed) {
            let nxt = self.next_tick();
            inst_h.st.lock().unwrap().next_at = nxt;
            let wait_s = (nxt - now_f64()).max(0.1);
            let woke = inst_h.wait_timeout(Duration::from_secs_f64(wait_s));
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            if woke {
                self.handle_manual(&inst_h);
            } else {
                let paused = inst_h.st.lock().unwrap().paused;
                if !paused {
                    self.tick(&inst_h);
                }
            }
        }
        inst_h.st.lock().unwrap().state = "stopped".into();
    }

    fn handle_manual(&self, inst_h: &Arc<InstHandle>) {
        let (cmd, label) = {
            let mut g = inst_h.st.lock().unwrap();
            let c = std::mem::take(&mut g.cmd);
            (c, g.label.clone())
        };
        match cmd.as_str() {
            "pause" => {
                let mut g = inst_h.st.lock().unwrap();
                g.paused = true;
                g.state = "paused".into();
                g.detail = "หยุดชั่วคราวด้วยคำสั่ง (พิมพ์ resume)".into();
                drop(g);
                self.event(&format!("{}: หยุดชั่วคราว", label), "\x1b[33m");
            }
            "rotate" => {
                self.switch_account(inst_h, "rotate");
            }
            "hbfail" => {
                if self.recovered_already(inst_h, "noheartbeat") {
                    let mut g = inst_h.st.lock().unwrap();
                    g.state = "ok".into();
                    g.detail = "กลับมาปกติแล้ว (ยกเลิกรีจอย)".into();
                    drop(g);
                    self.event(&format!("{}: กลับมาปกติแล้ว — ยกเลิกคำสั่งรีจอยจาก heartbeat", label), "\x1b[32m");
                    return;
                }
                self.recover(inst_h, "noheartbeat");
            }
            "rejoin" | "resume" => {
                {
                    let mut g = inst_h.st.lock().unwrap();
                    g.paused = false;
                    g.fails = 0;
                    g.ok_since = None;
                    g.chal_at = 0.0;
                }
                self.event(&format!("{}: รีจอยด้วยคำสั่ง", label), "\x1b[36m");
                self.launch(inst_h, "rejoin", true, None);
            }
            _ => {}
        }
    }

    fn launch(&self, inst_h: &Arc<InstHandle>, kind: &str, force: bool, reason: Option<&str>) -> bool {
        let (pkg, label) = {
            let mut g = inst_h.st.lock().unwrap();
            g.state = "queued".into();
            g.detail = "รอคิวเปิดแอป".into();
            (g.pkg.clone(), g.label.clone())
        };

        let (ok, msg) = {
            let mut last = self.gate.lock().unwrap();
            let ldelay = self.cfg.lock().unwrap().launch_delay as f64;
            let wait = (*last + ldelay) - now_f64();
            if wait > 0.0 && self.sleep_interruptible(wait) {
                return false;
            }
            if self.stop.load(Ordering::Relaxed) {
                return false;
            }
            // Last-millisecond safety check right before am force-stop!
            if kind == "rejoin" && !force {
                if let Some(r) = reason {
                    if self.recovered_already(inst_h, r) {
                        let mut g = inst_h.st.lock().unwrap();
                        g.fails = g.fails.saturating_sub(1);
                        g.out_since = 0.0;
                        g.out_hits = 0;
                        g.err_since = 0.0;
                        g.state = "ok".into();
                        g.detail = "กลับมาปกติแล้ว (ยกเลิกรีจอย)".into();
                        drop(g);
                        self.event(&format!("{}: กลับมาปกติแล้วระหว่างรอคิวรีจอย — ยกเลิกไม่เตะออกจากเกม", label), "\x1b[32m");
                        return true;
                    }
                }
            }
            {
                let mut g = inst_h.st.lock().unwrap();
                g.state = "launching".into();
                g.detail.clear();
            }
            let (uri, fstop) = {
                let c = self.cfg.lock().unwrap();
                let u = parse_link(&link_for(&c, &pkg))
                    .map(|(u, _)| u)
                    .unwrap_or_else(|| self.default_uri.clone());
                (u, c.auto.force_stop || force)
            };
            let res = open_game(&pkg, &uri, fstop);
            *last = now_f64();
            res
        };

        let (rejoins, user) = {
            let mut g = inst_h.st.lock().unwrap();
            g.launched_at = now_f64();
            g.pres_at = 0.0;
            g.proc_miss_at = 0.0;
            g.out_since = 0.0;
            g.out_hits = 0;
            g.err_since = 0.0;
            g.hb_api_warned = false;
            g.state = "joining".into();
            g.detail = "รอเข้าเกม".into();
            if ok && kind != "start" {
                g.rejoins += 1;
            }
            (g.rejoins, g.user.clone())
        };

        if !ok {
            if msg.starts_with("MISSING_PKG:") {
                let mut g = inst_h.st.lock().unwrap();
                g.paused = true;
                g.state = "paused".into();
                g.detail = "ไม่พบแอปนี้ในเครื่อง (หยุดอัตโนมัติ — ไปเมนู 4 สแกนใหม่)".into();
                drop(g);
                self.event(&format!("{}: {} — หยุดดูแลตัวนี้ชั่วคราว", label, msg), "\x1b[1;31m");
                return true;
            }
            self.event(&format!("{}: เปิดเกมไม่สำเร็จ: {}", label, msg), "\x1b[31m");
            return true;
        }
        if kind == "start" {
            self.event(&format!("{}: เปิดเกมแล้ว", label), "\x1b[32m");
        } else {
            self.event(&format!("{}: รีจอยแล้ว (ครั้งที่ {})", label, rejoins), "\x1b[36m");
            self.hook.send(
                "rejoin",
                "🔁 รีจอยแล้ว",
                &label,
                vec![
                    ("แพ็กเกจ".into(), pkg),
                    ("บัญชี".into(), if user.is_empty() { "-".into() } else { user }),
                    ("ครั้งที่".into(), rejoins.to_string()),
                ],
                None,
                false,
            );
        }
        true
    }

    fn tick(&self, inst_h: &Arc<InstHandle>) {
        if self.guard(inst_h) {
            return;
        }
        let now = now_f64();
        let (status, detail) = self.check(inst_h);
        inst_h.st.lock().unwrap().detail = detail;

        if status == "procwait" {
            let mut g = inst_h.st.lock().unwrap();
            g.state = "unknown".into();
            g.ok_since = None;
            return;
        }
        if status == "tpwait" || status == "errwait" {
            inst_h.st.lock().unwrap().state = if status == "tpwait" {
                "teleporting".into()
            } else {
                "joining".into()
            };
            return;
        }
        if status == "ok" || status == "unknown" {
            let (stable_reset, timed_min) = {
                let c = self.cfg.lock().unwrap();
                (c.stable_reset as f64, c.auto.timed_rejoin_min)
            };
            let (reset_msg, do_timed) = {
                let mut g = inst_h.st.lock().unwrap();
                g.state = status.clone();
                if g.ok_since.is_none() {
                    g.ok_since = Some(now);
                }
                let mut rmsg = None;
                if status == "ok" && g.fails > 0 && now - g.ok_since.unwrap_or(now) >= stable_reset {
                    g.fails = 0;
                    rmsg = Some(format!("{}: เสถียรครบ {}s รีเซ็ต backoff", g.label, stable_reset as u64));
                }
                let dt = timed_min > 0 && (now - g.launched_at) >= (timed_min * 60) as f64;
                (rmsg, dt)
            };
            if let Some(m) = reset_msg {
                self.event(&m, "\x1b[32m");
            }
            if do_timed {
                self.recover(inst_h, "timed");
            }
            return;
        }

        let (elapsed, jg) = {
            let g = inst_h.st.lock().unwrap();
            let jg = self.cfg.lock().unwrap().join_grace as f64;
            (now - g.launched_at, jg)
        };
        let early = match status.as_str() {
            "dead" => 30.0_f64.min(jg),
            "disconnected" => 15.0_f64.min(jg),
            _ => jg,
        };
        if elapsed < early {
            inst_h.st.lock().unwrap().state = "joining".into();
            return;
        }
        self.recover(inst_h, &status);
    }

    pub fn recover(&self, inst_h: &Arc<InstHandle>, reason: &str) {
        let prev_ok = {
            let mut g = inst_h.st.lock().unwrap();
            let p = g.ok_since;
            g.ok_since = None;
            p
        };
        if reason != "timed" && self.challenge_pause(inst_h) {
            return;
        }
        let (delay, label, pkg, user, fails) = {
            let c = self.cfg.lock().unwrap();
            let mut g = inst_h.st.lock().unwrap();
            if reason != "timed" {
                g.fails += 1;
                let shift = (g.fails.saturating_sub(1)).min(16);
                let d = c.backoff_base.saturating_mul(1u64 << shift).min(c.backoff_max);
                (d, g.label.clone(), g.pkg.clone(), g.user.clone(), g.fails)
            } else {
                (0, g.label.clone(), g.pkg.clone(), g.user.clone(), g.fails)
            }
        };

        if reason != "timed" {
            self.event(
                &format!("{}: {} (ครั้งที่ {}) รีจอยใน {}s", label, reason_label(reason), fails, delay),
                "\x1b[31m",
            );
        } else {
            self.event(&format!("{}: {}", label, reason_label(reason)), "\x1b[36m");
        }

        if delay > 0 {
            {
                let mut g = inst_h.st.lock().unwrap();
                g.state = "backoff".into();
                g.next_at = now_f64() + delay as f64;
            }
            if inst_h.wait_timeout(Duration::from_secs(delay)) {
                if self.stop.load(Ordering::Relaxed) {
                    return;
                }
                let cmd = {
                    let mut g = inst_h.st.lock().unwrap();
                    std::mem::take(&mut g.cmd)
                };
                if cmd == "pause" {
                    let mut g = inst_h.st.lock().unwrap();
                    g.paused = true;
                    g.state = "paused".into();
                    g.detail = "หยุดชั่วคราวด้วยคำสั่ง (พิมพ์ resume)".into();
                    return;
                }
            }
        }

        // Re-check after backoff: if screen already entered the stage normally, cancel rejoin!
        if self.recovered_already(inst_h, reason) {
            let mut g = inst_h.st.lock().unwrap();
            g.fails = g.fails.saturating_sub(1);
            g.ok_since = Some(prev_ok.unwrap_or_else(now_f64));
            g.out_since = 0.0;
            g.out_hits = 0;
            g.err_since = 0.0;
            g.state = "ok".into();
            g.detail = "กลับมาปกติแล้ว (ยกเลิกรีจอย)".into();
            drop(g);
            self.event(&format!("{}: กลับมาปกติแล้วระหว่างรอรีจอย — ยกเลิกไม่เตะออกจากเกม", label), "\x1b[32m");
            return;
        }

        if reason != "timed" {
            self.check_storm(inst_h);
            self.drop_others(inst_h);
            let do_shot = self.cfg.lock().unwrap().auto.screenshot_on_crash;
            let shot = if do_shot { take_shot(&pkg) } else { None };
            self.hook.send(
                "crash",
                "⚠️ หลุด/ค้าง",
                &label,
                vec![
                    ("สาเหตุ".into(), reason_label(reason).into()),
                    ("แพ็กเกจ".into(), pkg),
                    ("บัญชี".into(), if user.is_empty() { "-".into() } else { user }),
                    ("ล้มเหลวติดกัน".into(), fails.to_string()),
                    ("รีจอยใน".into(), format!("{}s", delay)),
                ],
                shot,
                false,
            );
        }

        self.launch(inst_h, "rejoin", false, Some(reason));
    }

    // ----------------------------------------------------------------- Heartbeat Sequencer

    fn hb_sequencer(self: Arc<Self>) {
        while !self.stop.load(Ordering::Relaxed) {
            let hb_on = self.cfg.lock().unwrap().heartbeat.enabled && self.hb.is_some();
            if hb_on {
                for inst in &self.insts {
                    if self.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    self.hb_wait_one(inst);
                }
            }
            if self.sleep_interruptible(self.interval() as f64) {
                return;
            }
        }
    }

    pub fn hb_wait_one(&self, inst_h: &Arc<InstHandle>) {
        let (seq_wait, trust_api, jg) = {
            let c = self.cfg.lock().unwrap();
            (c.heartbeat.seq_wait, c.heartbeat.trust_api, c.join_grace)
        };
        if seq_wait == 0 {
            return;
        }
        let wait = seq_wait.max(30) as f64;
        let is_busy = |st: &str| matches!(st, "queued" | "launching" | "backoff" | "paused" | "stopped");

        let (launched, init_wait, api_warned, pkg) = {
            let mut g = inst_h.st.lock().unwrap();
            if g.paused || is_busy(&g.state) || g.proc_miss_at > 0.0 {
                return;
            }
            let now = now_f64();
            if self.hb_alive(&g, now) {
                g.hb_seen = true;
                g.hb_miss = 0;
                g.hb_api_warned = false;
                return;
            }
            if self.in_tp_grace(&g, now).0 {
                return;
            }
            let iw = if g.state == "joining" { wait.max(jg as f64) } else { wait };
            (g.launched_at, iw, g.hb_api_warned, g.pkg.clone())
        };

        // Fast-skip clones already known to have missing autoexec while API confirms InGame
        if api_warned && trust_api {
            if (!is_root() || proc_alive(&pkg)) && self.presence(inst_h, false) == Some(true) {
                return;
            }
            inst_h.st.lock().unwrap().hb_api_warned = false;
        }

        let mut cur_launched = launched;
        let mut t_end = now_f64() + init_wait;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let now = now_f64();
            {
                let mut g = inst_h.st.lock().unwrap();
                if g.paused || is_busy(&g.state) || g.proc_miss_at > 0.0 {
                    return;
                }
                if (g.launched_at - cur_launched).abs() > 0.01 {
                    cur_launched = g.launched_at;
                    t_end = now + wait;
                }
                if self.hb_alive(&g, now) {
                    g.hb_seen = true;
                    g.hb_miss = 0;
                    g.hb_api_warned = false;
                    return;
                }
                let (in_tp, tp_left) = self.in_tp_grace(&g, now);
                if in_tp {
                    t_end = t_end.max(now + tp_left as f64 + 30.0);
                } else if g.state == "teleporting" && g.out_since > 0.0 {
                    let rem = self.tp_grace() - (now - g.out_since);
                    if rem > 0.0 {
                        t_end = t_end.max(now + rem + 15.0);
                    }
                }
            }
            if now >= t_end {
                break;
            }
            if self.sleep_interruptible(2.0) {
                return;
            }
        }

        let (skip_never_seen, warn_msg, label) = {
            let mut g = inst_h.st.lock().unwrap();
            if !g.hb_seen {
                g.hb_miss += 1;
                if g.hb_miss >= 2 {
                    let wm = if !g.hb_warned {
                        g.hb_warned = true;
                        Some(format!(
                            "{}: ไม่เคยได้ heartbeat เลย หยุดรีจอยเพราะ heartbeat (ตรวจว่าลงสคริปต์แล้ว/ID ตรงกัน)",
                            g.label
                        ))
                    } else {
                        None
                    };
                    (true, wm, g.label.clone())
                } else {
                    (false, None, g.label.clone())
                }
            } else {
                (false, None, g.label.clone())
            }
        };
        if skip_never_seen {
            if let Some(m) = warn_msg {
                self.event(&m, "\x1b[33m");
            }
            return;
        }

        // Cross-check fresh Roblox Presence API before forcing rejoin!
        if trust_api && (!is_root() || proc_alive(&pkg)) && self.presence(inst_h, true) == Some(true) {
            let mut g = inst_h.st.lock().unwrap();
            if !g.hb_api_warned {
                g.hb_api_warned = true;
                drop(g);
                self.event(
                    &format!(
                        "{}: ไม่เจอ heartbeat ใน {}s แต่ Roblox API ยืนยันว่ายังอยู่ในเกม (ไม่รีจอย — สคริปต์อาจไม่รันซ้ำหลังเปลี่ยนด่าน)",
                        label, wait as u64
                    ),
                    "\x1b[36m",
                );
            }
            return;
        }

        self.event(&format!("{}: ไม่เจอ heartbeat ใน {}s → รีจอย แล้วไปบัญชีถัดไป", label, wait as u64), "\x1b[33m");
        inst_h.send_cmd("hbfail");
    }

    // ----------------------------------------------------------------- Guards / Alerts / Switching / Housekeeper

    fn guard(&self, inst_h: &Arc<InstHandle>) -> bool {
        let do_bad = {
            let mut g = inst_h.st.lock().unwrap();
            if g.cookie_bad && !g.bad_handled {
                g.bad_handled = true;
                Some((g.label.clone(), g.pkg.clone(), g.user.clone()))
            } else {
                None
            }
        };
        if let Some((label, pkg, user)) = do_bad {
            self.hook.send(
                "alert",
                "🍪 คุกกี้หมดอายุ/ใช้ไม่ได้",
                &label,
                vec![
                    ("แพ็กเกจ".into(), pkg),
                    ("บัญชี".into(), if user.is_empty() { "-".into() } else { user }),
                ],
                None,
                false,
            );
            if self.switch_account(inst_h, "cookie") {
                return true;
            }
        }
        self.check_moderation(inst_h)
    }

    fn check_moderation(&self, inst_h: &Arc<InstHandle>) -> bool {
        let (ban_on, gap_sec) = {
            let c = self.cfg.lock().unwrap();
            (c.auto.ban_check, c.auto.ban_check_min.max(1) as f64 * 60.0)
        };
        if !ban_on {
            return false;
        }
        let now = now_f64();
        let client = {
            let mut g = inst_h.st.lock().unwrap();
            if g.cookie.is_none() || g.cookie_bad || now - g.mod_at < gap_sec {
                return false;
            }
            g.mod_at = now;
            if g.client.is_none() {
                g.client = g.cookie.as_deref().map(|ck| Arc::new(RobloxClient::new(ck)));
            }
            g.client.clone()
        };
        let Some(cli) = client else { return false };
        match cli.mod_status() {
            "ok" => {
                inst_h.st.lock().unwrap().banned = false;
                false
            }
            "restricted" => {
                let (first_hit, label, pkg, user, idx) = {
                    let mut g = inst_h.st.lock().unwrap();
                    let fh = !g.banned;
                    g.banned = true;
                    (fh, g.label.clone(), g.pkg.clone(), g.user.clone(), g.idx)
                };
                if !first_hit {
                    return false;
                }
                self.event(&format!("{}: บัญชีถูกจำกัด/แบน/ถูกเตือน (ตรวจจาก Roblox)", label), "\x1b[1;31m");
                self.hook.send(
                    "ban",
                    "⛔ บัญชีถูกจำกัด/แบน/ถูกเตือน",
                    &label,
                    vec![
                        ("แพ็กเกจ".into(), pkg),
                        ("บัญชี".into(), if user.is_empty() { "-".into() } else { user }),
                    ],
                    None,
                    false,
                );
                if self.switch_account(inst_h, "banned") {
                    return true;
                }
                let mut g = inst_h.st.lock().unwrap();
                g.paused = true;
                g.state = "paused".into();
                g.detail = format!("บัญชีถูกจำกัด/แบน หยุดรีจอยแล้ว (พิมพ์ resume {} ถ้าต้องการลองต่อ)", idx);
                true
            }
            _ => false,
        }
    }

    fn challenge_pause(&self, inst_h: &Arc<InstHandle>) -> bool {
        let cap_on = self.cfg.lock().unwrap().auto.captcha_pause;
        if !cap_on {
            return false;
        }
        let now = now_f64();
        let (client, pkg, label, user, idx) = {
            let mut g = inst_h.st.lock().unwrap();
            if g.cookie.is_none() || g.cookie_bad || now - g.chal_at < 300.0 {
                return false;
            }
            g.chal_at = now;
            if g.client.is_none() {
                g.client = g.cookie.as_deref().map(|ck| Arc::new(RobloxClient::new(ck)));
            }
            (g.client.clone(), g.pkg.clone(), g.label.clone(), g.user.clone(), g.idx)
        };
        let Some(cli) = client else { return false };
        let pid_opt = {
            let c = self.cfg.lock().unwrap();
            parse_link(&link_for(&c, &pkg)).and_then(|(_, p)| p.parse::<u64>().ok())
        };
        let Some(pid) = pid_opt else { return false };
        let Some(ch) = cli.join_challenge(pid) else { return false };

        {
            let mut g = inst_h.st.lock().unwrap();
            g.paused = true;
            g.state = "paused".into();
            g.detail = format!("Roblox ขอให้ยืนยันตัวตน ({}) ทำเองในแอป แล้วพิมพ์ resume {}", ch, idx);
        }
        self.event(&format!("{}: ต้องยืนยัน {} หยุดรีจอยตัวนี้ไว้", label, ch), "\x1b[1;31m");
        let shot = if self.cfg.lock().unwrap().auto.screenshot_on_crash {
            take_shot(&pkg)
        } else {
            None
        };
        self.hook.send(
            "captcha",
            "🧩 ต้องยืนยัน Captcha/FaceID",
            &label,
            vec![
                ("ชนิด".into(), ch),
                ("แพ็กเกจ".into(), pkg),
                ("บัญชี".into(), if user.is_empty() { "-".into() } else { user }),
            ],
            shot,
            false,
        );
        true
    }

    fn spare_cookies(&self) -> Vec<(usize, String)> {
        let n = self.cfg.lock().unwrap().detected.len();
        let bad = self.bad_spares.lock().unwrap();
        read_cookies()
            .into_iter()
            .enumerate()
            .filter(|(i, c)| *i >= n && !c.is_empty() && !bad.contains(c))
            .collect()
    }

    fn switch_account(&self, inst_h: &Arc<InstHandle>, why: &str) -> bool {
        if !self.cfg.lock().unwrap().auto.account_switch {
            return false;
        }
        let (pkg, label) = {
            let g = inst_h.st.lock().unwrap();
            (g.pkg.clone(), g.label.clone())
        };
        if !is_root() {
            self.event(&format!("{}: สลับบัญชีไม่ได้ (ต้องใช้รูท)", label), "\x1b[33m");
            return false;
        }
        let li = match self.cfg.lock().unwrap().detected.iter().position(|p| p == &pkg) {
            Some(i) => i,
            None => return false,
        };
        let _sg = self.swap_lock.lock().unwrap();
        let running_ck: HashSet<String> = self
            .insts
            .iter()
            .filter_map(|i| i.st.lock().unwrap().cookie.clone())
            .collect();
        let running_uids: HashSet<u64> = self
            .insts
            .iter()
            .filter_map(|i| i.st.lock().unwrap().uid)
            .collect();

        for (si, ck) in self.spare_cookies() {
            if running_ck.contains(&ck) {
                continue;
            }
            let cli = Arc::new(RobloxClient::new(&ck));
            let Ok((uid, name)) = cli.who_am_i() else {
                self.bad_spares.lock().unwrap().insert(ck);
                continue;
            };
            if cli.mod_status() == "restricted" {
                self.bad_spares.lock().unwrap().insert(ck);
                continue;
            }
            if running_uids.contains(&uid) {
                continue;
            }
            let (ok, msg) = inject_cookie(&pkg, &ck);
            if !ok {
                self.event(&format!("{}: สลับบัญชีไม่สำเร็จ: {}", label, msg), "\x1b[31m");
                return false;
            }
            let old_ck = {
                let mut g = inst_h.st.lock().unwrap();
                let old = g.cookie.clone().unwrap_or_default();
                g.cookie = Some(ck.clone());
                g.client = Some(cli);
                g.uid = Some(uid);
                g.user = name.clone();
                g.cookie_bad = false;
                g.banned = false;
                g.bad_handled = false;
                g.acct_since = now_f64();
                old
            };
            let mut upd = BTreeMap::new();
            upd.insert(li, ck);
            upd.insert(si, if old_ck.is_empty() { "-".into() } else { old_ck.clone() });
            let _ = set_cookie_lines(&upd);
            if why != "rotate" && !old_ck.is_empty() {
                self.bad_spares.lock().unwrap().insert(old_ck);
            }
            let lbl = match why {
                "cookie" => "คุกกี้ตาย",
                "banned" => "บัญชีถูกแบน",
                "rotate" => "หมุนเวียนตามเวลา",
                _ => why,
            };
            self.event(&format!("{}: สลับไปบัญชี {} ({})", label, name, lbl), "\x1b[1;36m");
            self.hook.send(
                "rejoin",
                "🔀 สลับบัญชี",
                &label,
                vec![
                    ("สาเหตุ".into(), lbl.into()),
                    ("บัญชีใหม่".into(), name),
                    ("แพ็กเกจ".into(), pkg),
                ],
                None,
                false,
            );
            drop(_sg);
            self.launch(inst_h, "rejoin", true, None);
            return true;
        }
        self.event(&format!("{}: ไม่มีบัญชีสำรองที่ใช้ได้ใน cookie.txt", label), "\x1b[33m");
        false
    }

    fn check_storm(&self, inst_h: &Arc<InstHandle>) {
        let (enabled, limit, win_sec, cool_sec) = {
            let c = self.cfg.lock().unwrap();
            (
                c.alert.enabled,
                c.alert.storm_count.clamp(2, 50) as usize,
                c.alert.storm_window_min.max(1) as f64 * 60.0,
                c.alert.cooldown_min.max(1) as f64 * 60.0,
            )
        };
        let now = now_f64();
        let hit = {
            let mut g = inst_h.st.lock().unwrap();
            if g.fail_ts.len() >= 50 {
                g.fail_ts.pop_front();
            }
            g.fail_ts.push_back(now);
            if !enabled {
                None
            } else {
                let n = g.fail_ts.iter().filter(|&&t| now - t <= win_sec).count();
                if n >= limit && now - g.alert_at >= cool_sec {
                    g.alert_at = now;
                    Some((n, g.label.clone(), g.pkg.clone(), g.user.clone()))
                } else {
                    None
                }
            }
        };
        if let Some((n, label, pkg, user)) = hit {
            let mins = (win_sec / 60.0) as u64;
            self.event(&format!("{}: หลุด/ค้าง {} ครั้งใน {} นาที (ผิดปกติ)", label, n, mins), "\x1b[1;31m");
            self.hook.send(
                "alert",
                "🚨 รีจอยถี่ผิดปกติ",
                &label,
                vec![
                    ("แพ็กเกจ".into(), pkg),
                    ("บัญชี".into(), if user.is_empty() { "-".into() } else { user }),
                    ("หลุดในช่วงเวลา".into(), format!("{} ครั้ง / {} นาที", n, mins)),
                ],
                None,
                false,
            );
        }
    }

    fn check_low_ram(&self) {
        let (enabled, lim, cool_sec) = {
            let c = self.cfg.lock().unwrap();
            let l = if c.alert.low_ram_mb > 0 { c.alert.low_ram_mb } else { c.ram.min_free_mb };
            (c.alert.enabled, l, c.alert.cooldown_min.max(1) as f64 * 60.0)
        };
        if !enabled || lim == 0 {
            return;
        }
        let Some(free) = mem_available_mb() else { return };
        let now = now_f64();
        let mut last = self.last_ram_alert.lock().unwrap();
        if free < lim && now - *last >= cool_sec {
            *last = now;
            drop(last);
            self.event(&format!("แรมว่างต่ำ {} MB (เกณฑ์ {} MB)", free, lim), "\x1b[1;31m");
            self.hook.send(
                "alert",
                "🚨 แรมว่างต่ำ",
                &format!("แรมว่าง {} MB ต่ำกว่าเกณฑ์ {} MB", free, lim),
                vec![
                    ("แรมว่าง".into(), format!("{} MB", free)),
                    ("เกณฑ์".into(), format!("{} MB", lim)),
                ],
                None,
                false,
            );
        }
    }

    fn drop_others(&self, inst_h: &Arc<InstHandle>) {
        if !self.cfg.lock().unwrap().auto.kill_all_on_drop || self.insts.len() < 2 {
            return;
        }
        let now = now_f64();
        let mut last = self.last_dropall.lock().unwrap();
        if now - *last < 120.0 {
            return;
        }
        *last = now;
        drop(last);
        let mut hit = Vec::new();
        for o in &self.insts {
            if !Arc::ptr_eq(o, inst_h) {
                let (ok, idx) = {
                    let g = o.st.lock().unwrap();
                    (!g.paused && matches!(g.state.as_str(), "ok" | "unknown"), g.idx)
                };
                if ok {
                    o.send_cmd("rejoin");
                    hit.push(idx.to_string());
                }
            }
        }
        if !hit.is_empty() {
            let label = inst_h.st.lock().unwrap().label.clone();
            self.event(&format!("{} หลุด → สั่งรีจอยอินสแตนซ์ {} ด้วย", label, hit.join(", ")), "\x1b[33m");
        }
    }

    pub fn clear_ram(&self, why: &str) {
        let cfg = self.cfg.lock().unwrap().clone();
        let (ok, b4, af, det) = drop_ram(&cfg);
        if ok {
            let bs = b4.map(|v| v.to_string()).unwrap_or_else(|| "?".into());
            let as_ = af.map(|v| v.to_string()).unwrap_or_else(|| "?".into());
            self.event(&format!("ล้างแรม ({}): ว่าง {} → {} MB | {}", why, bs, as_, det), "\x1b[36m");
        } else {
            self.event(&format!("ล้างแรมไม่สำเร็จ: {}", det), "\x1b[31m");
        }
    }

    pub fn report(&self, minutes: Option<u64>, shot: Option<PathBuf>) {
        let (send_shot, active) = {
            let c = self.cfg.lock().unwrap();
            let act = c.webhook.enabled && !c.webhook.url.is_empty() && (c.webhook.events.status || minutes.is_none());
            (c.webhook.send_screenshot, act)
        };
        if !active {
            return;
        }
        let final_shot = shot.or_else(|| {
            if minutes.is_some() && is_root() && send_shot {
                take_shot("status")
            } else {
                None
            }
        });
        let now = now_f64();
        let to = self.hb_timeout();
        let mut fields: Vec<(String, String)> = self
            .insts
            .iter()
            .take(22)
            .map(|i| {
                let g = i.st.lock().unwrap();
                let fps_txt = self
                    .latest_hb(&g)
                    .filter(|r| !r.fps.is_empty() && now - r.ts <= to)
                    .map(|r| format!(" | FPS {}{}", r.fps, cap_txt(&r)))
                    .unwrap_or_default();
                let user_s = if g.user.is_empty() {
                    String::new()
                } else {
                    format!(" | {}", g.user)
                };
                (
                    g.label.clone(),
                    format!(
                        "{} | รีจอย {} | ล้มเหลว {}{}{}",
                        state_label(&g.state).0,
                        g.rejoins,
                        g.fails,
                        user_s,
                        fps_txt
                    ),
                )
            })
            .collect();
        fields.push((
            "RAM ว่าง".into(),
            mem_available_mb()
                .map(|m| format!("{} MB", m))
                .unwrap_or_else(|| "-".into()),
        ));
        fields.push(("รันมาแล้ว".into(), fmt_dur(now - self.t0)));
        fields.push(("CPU".into(), cpu_text()));
        let desc = match minutes {
            Some(m) => format!("รายงานประจำทุก {} นาที", m),
            None => "รายงานตามคำสั่ง".into(),
        };
        self.hook.send("status", "📸 รายงานสถานะ", &desc, fields, final_shot, false);
    }

    fn housekeeper(self: Arc<Self>) {
        let mut last_ram = now_f64();
        let mut last_rep = now_f64();
        let mut last_rot = now_f64();
        while !self.sleep_interruptible(30.0) {
            let now = now_f64();
            let (rot_min, ram_on, ram_iv, ram_min, pm) = {
                let c = self.cfg.lock().unwrap();
                (
                    c.auto.rotate_min,
                    c.ram.enabled,
                    c.ram.interval_min,
                    c.ram.min_free_mb,
                    c.webhook.periodic_min,
                )
            };
            if rot_min > 0 && is_root() && now - last_rot >= (rot_min * 60) as f64 {
                last_rot = now;
                if !self.spare_cookies().is_empty() {
                    let pick = self
                        .insts
                        .iter()
                        .filter(|i| {
                            let g = i.st.lock().unwrap();
                            g.cookie.is_some() && !g.paused && matches!(g.state.as_str(), "ok" | "unknown")
                        })
                        .min_by(|a, b| {
                            a.st.lock()
                                .unwrap()
                                .acct_since
                                .total_cmp(&b.st.lock().unwrap().acct_since)
                        })
                        .cloned();
                    if let Some(p) = pick {
                        p.send_cmd("rotate");
                    }
                }
            }
            if ram_on && is_root() {
                let free = mem_available_mb();
                let due = ram_iv > 0 && now - last_ram >= (ram_iv * 60) as f64;
                let low = ram_min > 0 && free.map(|f| f < ram_min).unwrap_or(false) && now - last_ram >= 60.0;
                let busy = self.insts.iter().any(|i| {
                    matches!(
                        i.st.lock().unwrap().state.as_str(),
                        "queued" | "launching" | "teleporting"
                    )
                });
                if (due || low) && !busy {
                    self.clear_ram(if low { "แรมว่างต่ำ" } else { "ตามเวลา" });
                    last_ram = now_f64();
                }
            }
            self.check_low_ram();
            if pm > 0 && now - last_rep >= (pm * 60) as f64 {
                last_rep = now;
                self.report(Some(pm), None);
            }
        }
    }

    // ----------------------------------------------------------------- Telegram Remote Bot

    fn telegram_loop(self: Arc<Self>, token: String, chat_id: String) {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build();
        let mut offset: i64 = 0;
        // Drain backlog on start
        if let Some(items) = tg_get_updates(&agent, &token, -1) {
            if let Some(last) = items.last().and_then(|v| v.get("update_id")).and_then(|v| v.as_i64()) {
                offset = last + 1;
            }
        }
        while !self.stop.load(Ordering::Relaxed) {
            if let Some(items) = tg_get_updates(&agent, &token, offset) {
                for item in items {
                    if let Some(uid) = item.get("update_id").and_then(|v| v.as_i64()) {
                        offset = uid + 1;
                    }
                    let msg = &item["message"];
                    let cid = msg["chat"]["id"]
                        .as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| msg["chat"]["id"].as_str().map(String::from))
                        .unwrap_or_default();
                    if cid != chat_id {
                        continue;
                    }
                    if let Some(text) = msg["text"].as_str() {
                        let reply = self.handle_tg_cmd(&token, &chat_id, text.trim());
                        if !reply.is_empty() {
                            tg_send_text(&token, &chat_id, &reply);
                        }
                    }
                }
            } else {
                self.sleep_interruptible(3.0);
            }
        }
    }

    fn handle_tg_cmd(&self, token: &str, chat_id: &str, text: &str) -> String {
        let mut parts = text.split_whitespace();
        let cmd = parts
            .next()
            .unwrap_or("")
            .trim_start_matches('/')
            .split('@')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let arg = parts.next().unwrap_or("").to_ascii_lowercase();
        match cmd.as_str() {
            "start" | "help" => TG_HELP.to_string(),
            "status" => {
                let mut lines = vec![format!(
                    "GARNT Rust v{} | รันมา {} | RAM {} MB",
                    VERSION,
                    fmt_dur(now_f64() - self.t0),
                    mem_available_mb().map(|m| m.to_string()).unwrap_or_else(|| "?".into())
                )];
                for i in &self.insts {
                    let g = i.st.lock().unwrap();
                    lines.push(format!(
                        "#{} {} [{}] rj:{} | {}",
                        g.idx,
                        g.pkg,
                        state_label(&g.state).0,
                        g.rejoins,
                        g.detail
                    ));
                }
                lines.join("\n")
            }
            "rejoin" | "pause" | "resume" => {
                let ts = self.targets(&arg);
                if ts.is_empty() {
                    return format!("ใช้: /{} <เลข|all>", cmd);
                }
                let mut ids = Vec::new();
                for i in ts {
                    ids.push(i.st.lock().unwrap().idx.to_string());
                    i.send_cmd(&cmd);
                }
                format!("สั่ง {} อินสแตนซ์ {} แล้ว", cmd, ids.join(", "))
            }
            "ram" => {
                if !is_root() {
                    return "ต้องใช้รูท".into();
                }
                self.clear_ram("Telegram");
                "ล้างแรมแล้ว".into()
            }
            "shot" => {
                if !is_root() {
                    return "ต้องใช้รูท".into();
                }
                if let Some(fp) = take_shot("tg") {
                    tg_send_photo(token, chat_id, &fp);
                    String::new()
                } else {
                    "แคปหน้าจอไม่สำเร็จ".into()
                }
            }
            _ => "ไม่รู้จักคำสั่ง (พิมพ์ /help)".into(),
        }
    }

    // ----------------------------------------------------------------- Console & Live Render

    fn targets(&self, arg: &str) -> Vec<Arc<InstHandle>> {
        if matches!(arg, "all" | "a" | "*") {
            return self.insts.clone();
        }
        if let Ok(n) = arg.parse::<usize>() {
            return self
                .insts
                .iter()
                .filter(|i| i.st.lock().unwrap().idx == n)
                .cloned()
                .collect();
        }
        Vec::new()
    }

    pub fn console(self: &Arc<Self>, line: &str) -> bool {
        let t = line.trim();
        if t.is_empty() {
            return false;
        }
        self.event(&format!("› {}", t), "\x1b[2m");
        let mut parts = t.split_whitespace();
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg = parts.next().unwrap_or("").to_ascii_lowercase();

        match cmd.as_str() {
            "quit" | "exit" | "q" => return true,
            "help" | "?" | "h" => self.event(CONSOLE_HELP, "\x1b[36m"),
            "rejoin" | "r" | "pause" | "p" | "resume" => {
                let act = match cmd.as_str() {
                    "r" => "rejoin",
                    "p" => "pause",
                    other => other,
                };
                let ts = self.targets(&arg);
                if ts.is_empty() {
                    self.event(&format!("ใช้: {} <เลขอินสแตนซ์|all>", cmd), "\x1b[31m");
                } else {
                    let mut ids = Vec::new();
                    for i in ts {
                        ids.push(i.st.lock().unwrap().idx.to_string());
                        i.send_cmd(act);
                    }
                    self.event(&format!("สั่ง {} อินสแตนซ์ {}", act, ids.join(", ")), "\x1b[36m");
                }
            }
            "status" => {
                for i in &self.insts {
                    let g = i.st.lock().unwrap();
                    self.event(
                        &format!("#{} {} | {}", g.idx, state_label(&g.state).0, if g.detail.is_empty() { "-" } else { &g.detail }),
                        "",
                    );
                }
            }
            "streamer" | "hide" => {
                let on = if arg.is_empty() {
                    !is_streamer()
                } else {
                    matches!(arg.as_str(), "on" | "1" | "yes" | "y")
                };
                set_streamer(on);
                {
                    let mut c = self.cfg.lock().unwrap();
                    c.ui.streamer_mode = on;
                    let _ = c.save();
                }
                self.event(&format!("โหมดซ่อนชื่อบัญชี (streamer): {}", if on { "เปิด" } else { "ปิด" }), "\x1b[36m");
            }
            "lite" => {
                let on = if arg.is_empty() {
                    !self.lite_mode.load(Ordering::Relaxed)
                } else {
                    matches!(arg.as_str(), "on" | "1" | "yes" | "y")
                };
                self.lite_mode.store(on, Ordering::Relaxed);
                {
                    let mut c = self.cfg.lock().unwrap();
                    c.performance.lite_ui = on;
                    let _ = c.save();
                }
                self.event(&format!("Lite UI: {}", if on { "เปิด" } else { "ปิด" }), "\x1b[36m");
            }
            "ram" | "shot" => {
                if !is_root() {
                    self.event(&format!("คำสั่ง {} ต้องใช้รูท", cmd), "\x1b[31m");
                } else {
                    let eng = Arc::clone(self);
                    let c_owned = cmd.clone();
                    thread::spawn(move || {
                        if c_owned == "ram" {
                            eng.clear_ram("คำสั่ง");
                        } else if let Some(fp) = take_shot("console") {
                            let name = fp.file_name().and_then(|s| s.to_str()).unwrap_or("shot.png");
                            eng.event(&format!("บันทึกภาพหน้าจอ: {}", name), "\x1b[36m");
                            eng.report(None, Some(fp));
                        } else {
                            eng.event("แคปหน้าจอไม่สำเร็จ", "\x1b[31m");
                        }
                    });
                }
            }
            _ => self.event(&format!("ไม่รู้จักคำสั่ง: {} (พิมพ์ help)", cmd), "\x1b[31m"),
        }
        false
    }

    fn sys_stats(&self, now: f64) -> (Option<u64>, Option<f64>) {
        let mut g = self.stat_cache.lock().unwrap();
        if now - g.0 >= 5.0 {
            *g = (now, mem_available_mb(), sys_load());
        }
        (g.1, g.2)
    }

    pub fn render_screen(&self, buf: &str) -> String {
        let now = now_f64();
        let (mem, load) = self.sys_stats(now);
        let lite = self.lite_mode.load(Ordering::Relaxed);
        let mode = if is_root() { "\x1b[1;32mROOT\x1b[0m" } else { "\x1b[1;33mNO-ROOT\x1b[0m" };
        let mem_s = mem.map(|m| format!(" | RAM {}MB", m)).unwrap_or_default();
        let load_s = load.map(|l| format!(" | Load {:.1}", l)).unwrap_or_default();

        let mut out = String::with_capacity(2048);
        if lite {
            out.push_str(&format!(
                "=== GARNT REJOIN RUST v{} [LITE] | {} | {}{}{} ===\n",
                VERSION,
                if is_root() { "ROOT" } else { "NO-ROOT" },
                fmt_dur(now - self.t0),
                mem_s,
                load_s
            ));
            for i in &self.insts {
                let g = i.st.lock().unwrap();
                let (lbl, _) = state_label(&g.state);
                let up = g
                    .ok_since
                    .filter(|_| matches!(g.state.as_str(), "ok" | "teleporting"))
                    .map(|t| fmt_dur(now - t))
                    .unwrap_or_else(|| "-".into());
                let usr = if g.user.is_empty() { "-".into() } else { hide_name(&g.user) };
                out.push_str(&format!(
                    "#{} {} ({}) [{}] up:{} rj:{} | {}\n",
                    g.idx,
                    g.pkg,
                    usr,
                    lbl,
                    up,
                    g.rejoins,
                    hide_users(&g.detail)
                ));
            }
            out.push_str("------------------------------------------------------------\n");
            for (ts, msg, _) in self.events.lock().unwrap().iter().rev().take(6) {
                out.push_str(&format!("{}  {}\n", ts, hide_users(msg)));
            }
            out.push_str(&format!("› {}█   (help / lite / quit)", scrub(buf)));
            return out;
        }

        // Rich ANSI Dashboard (zero external TUI crate, ultra-fast!)
        out.push_str(&format!(
            "\x1b[1;36m╔══ GARNT TOOL REJOIN [RUST v{}] ══════════════════════════════╗\x1b[0m\n",
            VERSION
        ));
        out.push_str(&format!(
            " โหมด: {} | ตรวจทุก {}s | รันมา \x1b[1m{}\x1b[0m{}{}\n",
            mode,
            self.interval(),
            fmt_dur(now - self.t0),
            mem_s,
            load_s
        ));
        out.push_str("\x1b[2m พิมพ์คำสั่งแล้วกด Enter (help | lite | quit หรือ Ctrl+C)\x1b[0m\n");
        out.push_str("\x1b[36m─────────────────────────────────────────────────────────────────\x1b[0m\n");
        out.push_str("\x1b[1;36m #  แพ็กเกจ                บัญชี         สถานะ            เล่นมา    รีจอย  ถัดไป  รายละเอียด\x1b[0m\n");

        for i in &self.insts {
            let g = i.st.lock().unwrap();
            let (lbl, col) = state_label(&g.state);
            let nxt = if g.next_at > 0.0
                && matches!(
                    g.state.as_str(),
                    "ok" | "unknown" | "joining" | "teleporting" | "backoff"
                ) {
                format!("{}s", (g.next_at - now).max(0.0) as u64)
            } else {
                "-".into()
            };
            let up = g
                .ok_since
                .filter(|_| matches!(g.state.as_str(), "ok" | "teleporting"))
                .map(|t| fmt_dur(now - t))
                .unwrap_or_else(|| "-".into());
            let usr = if g.user.is_empty() { "-".into() } else { hide_name(&g.user) };
            out.push_str(&format!(
                " {:<2} {:<22} {:<12} {}{:<15}\x1b[0m {:<9} {:<5} {:<5} {}\n",
                g.idx,
                truncate_str(&g.pkg, 22),
                truncate_str(&usr, 12),
                col,
                truncate_str(lbl, 15),
                up,
                g.rejoins,
                nxt,
                truncate_str(&hide_users(&g.detail), 48)
            ));
        }
        out.push_str("\x1b[34m── เหตุการณ์ล่าสุด ──────────────────────────────────────────────\x1b[0m\n");
        for (ts, msg, ansi) in self.events.lock().unwrap().iter().rev().take(7) {
            out.push_str(&format!(" \x1b[2m{}\x1b[0m  {}{}\x1b[0m\n", ts, ansi, hide_users(msg)));
        }
        out.push_str("\x1b[33m─────────────────────────────────────────────────────────────────\x1b[0m\n");
        out.push_str(&format!(" \x1b[1;33m›\x1b[0m \x1b[1m{}\x1b[0m█", scrub(buf)));
        out
    }

    pub fn run_live_loop(self: &Arc<Self>) {
        let refresh = {
            let c = self.cfg.lock().unwrap();
            if c.performance.low_cpu {
                c.performance.ui_refresh_sec.max(2)
            } else {
                1
            }
        };
        let mut raw = RawTerm::enter();
        let mut buf = String::new();
        let mut out = io::stdout();

        let draw = |out: &mut io::Stdout, buf: &str| {
            let screen = self.render_screen(buf);
            let _ = write!(out, "\x1b[2J\x1b[H{}\n", screen);
            let _ = out.flush();
        };
        draw(&mut out, &buf);
        let mut last = now_f64();

        while !self.stop.load(Ordering::Relaxed) {
            let eff_refresh = if self.lite_mode.load(Ordering::Relaxed) {
                refresh.max(4)
            } else {
                refresh
            };
            let (lines, dirty, ctrl_c) = raw.poll(&mut buf, (eff_refresh * 1000).min(1000) as i32);
            if ctrl_c {
                break;
            }
            for ln in lines {
                if self.console(&ln) {
                    draw(&mut out, &buf);
                    return;
                }
            }
            if dirty || (now_f64() - last) >= eff_refresh as f64 {
                draw(&mut out, &buf);
                last = now_f64();
            }
        }
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let cnt = s.chars().count();
    if cnt <= max_chars {
        s.to_string()
    } else if max_chars > 1 {
        let mut t: String = s.chars().take(max_chars - 1).collect();
        t.push('…');
        t
    } else {
        s.chars().take(max_chars).collect()
    }
}

// ----------------------------------------------------------------- Raw POSIX Terminal Input (non-blocking poll)

struct RawTerm {
    fd: i32,
    saved: Option<libc::termios>,
}

impl RawTerm {
    fn enter() -> Self {
        let fd = libc::STDIN_FILENO;
        let is_tty = unsafe { libc::isatty(fd) == 1 };
        if !is_tty {
            return Self { fd: -1, saved: None };
        }
        unsafe {
            let mut old: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut old) != 0 {
                return Self { fd: -1, saved: None };
            }
            let mut raw = old;
            raw.c_lflag &= !(libc::ICANON | libc::ECHO);
            raw.c_cc[libc::VMIN] = 0;
            raw.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(fd, libc::TCSANOW, &raw) != 0 {
                return Self { fd: -1, saved: None };
            }
            Self { fd, saved: Some(old) }
        }
    }

    fn poll(&mut self, buf: &mut String, timeout_ms: i32) -> (Vec<String>, bool, bool) {
        if self.fd < 0 {
            thread::sleep(Duration::from_millis(timeout_ms.max(100) as u64));
            return (Vec::new(), false, false);
        }
        let mut pfd = libc::pollfd {
            fd: self.fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc <= 0 || (pfd.revents & libc::POLLIN) == 0 {
            return (Vec::new(), false, false);
        }
        let mut bytes = [0u8; 256];
        let n = unsafe { libc::read(self.fd, bytes.as_mut_ptr() as *mut libc::c_void, bytes.len()) };
        if n <= 0 {
            return (Vec::new(), false, false);
        }
        let s = String::from_utf8_lossy(&bytes[..n as usize]);
        let mut lines = Vec::new();
        let mut dirty = false;
        let mut ctrl_c = false;
        let mut skip_esc = 0;
        for ch in s.chars() {
            if skip_esc > 0 {
                skip_esc -= 1;
                continue;
            }
            match ch {
                '\x03' => {
                    ctrl_c = true;
                    break;
                }
                '\x1b' => {
                    skip_esc = 2;
                }
                '\r' | '\n' => {
                    lines.push(std::mem::take(buf));
                    dirty = true;
                }
                '\x7f' | '\x08' => {
                    buf.pop();
                    dirty = true;
                }
                '\x15' => {
                    buf.clear();
                    dirty = true;
                }
                c if !c.is_control() && buf.chars().count() < 120 => {
                    buf.push(c);
                    dirty = true;
                }
                _ => {}
            }
        }
        (lines, dirty, ctrl_c)
    }
}

impl Drop for RawTerm {
    fn drop(&mut self) {
        if let Some(ref old) = self.saved {
            unsafe {
                libc::tcsetattr(self.fd, libc::TCSANOW, old);
            }
        }
    }
}

// ----------------------------------------------------------------- Unit Tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heartbeat::{HbServer, HB_MARK};
    use crate::sys_android::set_root_for_test;
    use std::collections::HashMap;
    use std::io::Read;
    use std::net::TcpStream;

    fn test_cfg() -> Arc<Mutex<ConfigData>> {
        let mut c = ConfigData::default();
        c.teleport_grace = 120;
        c.err_confirm = 20;
        c.backoff_base = 0;
        c.launch_delay = 0;
        c.auto.presence_check = false;
        c.auto.screenshot_on_crash = false;
        c.auto.ban_check = false;
        c.auto.captcha_pause = false;
        Arc::new(Mutex::new(c))
    }

    fn test_inst(idx: usize, pkg: &str, user: &str, uid: u64) -> Arc<InstHandle> {
        let h = InstHandle::new(idx, pkg.into(), None);
        {
            let mut g = h.st.lock().unwrap();
            g.user = user.into();
            g.uid = Some(uid);
            g.launched_at = now_f64() - 300.0;
            g.state = "ok".into();
            g.ok_since = Some(now_f64() - 250.0);
        }
        h
    }

    #[test]
    fn test_teleport_tp_signal_grace_and_arrival() {
        set_root_for_test(false);
        let cfg = test_cfg();
        let hb = Heartbeats::new(false);
        let inst = test_inst(1, "com.roblox.clienuU", "Alice", 1001);
        let eng = Engine::new(
            cfg.clone(),
            Hook::new(cfg.clone()),
            ConsoleHook::new(cfg),
            "roblox://placeID=100".into(),
            vec![inst.clone()],
            Some(hb.clone()),
        );

        let mut q = HashMap::new();
        q.insert("id".into(), "auto".into());
        q.insert("user".into(), "Alice".into());
        q.insert("uid".into(), "1001".into());
        q.insert("place".into(), "100".into());
        q.insert("job".into(), "LOBBY1".into());
        q.insert("fps".into(), "60".into());
        assert!(hb.put(&q, Some("com.roblox.clienuU".into())));
        assert_eq!(eng.check(&inst).0, "ok");

        // Fire OnTeleport (tp=1)
        q.insert("tp".into(), "1".into());
        assert!(hb.put(&q, Some("com.roblox.clienuU".into())));
        // Simulate 65s of map loading
        hb.shift_all_ts(-65.0);
        assert_eq!(eng.check(&inst).0, "tpwait");

        // Arrive in Stage (place=200, job=STAGE1, loading=1)
        q.remove("tp");
        q.insert("place".into(), "200".into());
        q.insert("job".into(), "STAGE1".into());
        q.insert("loading".into(), "1".into());
        assert!(hb.put(&q, Some("com.roblox.clienuU".into())));
        assert_eq!(eng.check(&inst).0, "ok");
    }

    #[test]
    fn test_multi_instance_latest_no_stale_shadow_or_steal() {
        let hb = Heartbeats::new(false);
        let launched = now_f64() - 300.0;

        let mut q1 = HashMap::new();
        q1.insert("id".into(), "auto".into());
        q1.insert("user".into(), "P1".into());
        q1.insert("uid".into(), "111".into());
        q1.insert("place".into(), "100".into());
        q1.insert("job".into(), "A".into());
        assert!(hb.put(&q1, Some("com.roblox.clien1".into())));
        hb.shift_all_ts(-200.0);

        // Second beat arrives without peer_pkg -> recovers pkg via uid_to_pkg AND updates by_uid/by_user
        q1.insert("place".into(), "200".into());
        q1.insert("job".into(), "B".into());
        assert!(hb.put(&q1, None));

        let r1 = hb.latest("com.roblox.clien1", 1, Some(111), "P1", launched).unwrap();
        assert_eq!(r1.place, "200");
        assert!(now_f64() - r1.ts < 5.0);

        // Clone 2 must NOT steal Clone 1's heartbeat
        assert!(hb.latest("com.roblox.clien2", 2, Some(222), "P2", launched).is_none());
    }

    #[test]
    fn test_transient_vs_persistent_error_277() {
        set_root_for_test(false);
        let cfg = test_cfg();
        let hb = Heartbeats::new(false);
        let inst = test_inst(1, "com.roblox.clienuU", "Grace", 7007);
        let eng = Engine::new(
            cfg.clone(),
            Hook::new(cfg.clone()),
            ConsoleHook::new(cfg),
            "roblox://placeID=100".into(),
            vec![inst.clone()],
            Some(hb.clone()),
        );

        let mut q = HashMap::new();
        q.insert("id".into(), "com.roblox.clienuU".into());
        q.insert("user".into(), "Grace".into());
        q.insert("uid".into(), "7007".into());
        q.insert("err".into(), "Teleport failed 773".into());
        q.insert("errcode".into(), "773".into());
        hb.put(&q, Some("com.roblox.clienuU".into()));
        assert_eq!(eng.check(&inst).0, "errwait");

        // Error clears
        q.remove("err");
        q.remove("errcode");
        hb.put(&q, Some("com.roblox.clienuU".into()));
        assert_eq!(eng.check(&inst).0, "ok");

        // Real Error 277 persists > 20s
        q.insert("err".into(), "Lost connection 277".into());
        q.insert("errcode".into(), "277".into());
        hb.put(&q, Some("com.roblox.clienuU".into()));
        assert_eq!(eng.check(&inst).0, "errwait");
        inst.st.lock().unwrap().err_since -= 25.0;
        assert_eq!(eng.check(&inst).0, "disconnected");
    }

    #[test]
    fn test_live_hb_http_server_endpoints() {
        let cfg = test_cfg();
        let hb = Heartbeats::new(false);
        let allowed: HashSet<String> = ["com.roblox.clienuU".to_string()].into_iter().collect();
        let srv = HbServer::start(hb.clone(), 0, vec!["com.roblox.".into()], allowed, cfg.clone()).unwrap();
        let port = srv.port;

        let req = |path: &str| -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = format!("GET {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n", path);
            s.write_all(raw.as_bytes()).unwrap();
            let mut resp = String::new();
            s.read_to_string(&mut resp).unwrap();
            resp
        };

        let r1 = req("/ping");
        assert!(r1.contains("200 OK") && r1.ends_with("pong"));

        let r2 = req("/hb?id=com.roblox.clienuU&user=Zed&uid=9009&place=111&job=J1&tp=1&fps=60");
        assert!(r2.contains("200 OK") && r2.ends_with("ok"));

        let r3 = req("/hb.lua?id=com.roblox.clienuU");
        assert!(r3.contains("200 OK"));
        assert!(r3.contains(HB_MARK));
        assert!(r3.contains("OnTeleport"));
        assert!(r3.contains("queue_on_teleport"));
        assert!(r3.contains("__GARNT_HB_GAME"));
        assert!(r3.contains("com.roblox.clienuU"));

        srv.stop();
    }

    #[test]
    fn test_parse_link_variants() {
        assert_eq!(parse_link("123456"), Some(("roblox://placeID=123456".into(), "123456".into())));
        assert_eq!(
            parse_link("https://www.roblox.com/games/998877/Test?privateServerLinkCode=abc-123"),
            Some(("roblox://placeID=998877&linkCode=abc-123".into(), "998877".into()))
        );
        assert_eq!(
            parse_link("https://www.roblox.com/share?code=99aabbcc&type=Server"),
            Some(("roblox://navigation/share_links?code=99aabbcc&type=Server".into(), String::new()))
        );
        assert!(parse_link("not a link").is_none());
    }

    #[test]
    fn test_seq_wait_zero_and_lite_render() {
        set_root_for_test(false);
        let cfg = test_cfg();
        cfg.lock().unwrap().heartbeat.seq_wait = 0;
        let hb = Heartbeats::new(false);
        let inst = test_inst(1, "com.roblox.clienuU", "Tester", 1234);
        inst.st.lock().unwrap().hb_seen = true;
        let eng = Engine::new(
            cfg.clone(),
            Hook::new(cfg.clone()),
            ConsoleHook::new(cfg),
            "roblox://placeID=100".into(),
            vec![inst.clone()],
            Some(hb),
        );
        eng.hb_wait_one(&inst);
        assert!(inst.st.lock().unwrap().cmd.is_empty());

        let rich_ui = eng.render_screen("status");
        assert!(rich_ui.contains("GARNT TOOL REJOIN") && rich_ui.contains("com.roblox.clienuU"));
        eng.lite_mode.store(true, Ordering::Relaxed);
        let lite_ui = eng.render_screen("status");
        assert!(lite_ui.contains("[LITE]") && lite_ui.contains("com.roblox.clienuU"));
    }
}
