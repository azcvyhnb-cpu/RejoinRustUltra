use crate::config::{log_warn, scrub, ConfigData};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn event_color(event: &str) -> u32 {
    match event {
        "start" => 0x2ecc71,
        "crash" => 0xe74c3c,
        "rejoin" => 0x3498db,
        "stop" => 0x95a5a6,
        "status" => 0x1abc9c,
        "alert" => 0xe67e22,
        "ban" => 0xc0392b,
        "captcha" => 0xf1c40f,
        "test" => 0x9b59b6,
        _ => 0x5865f2,
    }
}

fn event_enabled(cfg: &ConfigData, event: &str) -> bool {
    if event == "test" {
        return true;
    }
    if !cfg.webhook.enabled || cfg.webhook.url.is_empty() {
        return false;
    }
    let e = &cfg.webhook.events;
    match event {
        "start" => e.start,
        "crash" => e.crash,
        "rejoin" => e.rejoin,
        "stop" => e.stop,
        "status" => e.status,
        "alert" => e.alert,
        "ban" => e.ban,
        "captcha" => e.captcha,
        _ => true,
    }
}

fn ping_for(cfg: &ConfigData, event: &str) -> Option<String> {
    if !matches!(event, "crash" | "alert" | "ban" | "captcha") {
        return None;
    }
    let p = cfg.webhook.ping.trim();
    if p.is_empty() { None } else { Some(p.to_string()) }
}

fn footer_text(cfg: &ConfigData) -> String {
    let dn = cfg.webhook.device_name.replace(['\r', '\n'], " ");
    let dn = dn.trim();
    if dn.is_empty() {
        "GARNT TOOL REJOIN (Rust)".into()
    } else {
        format!("GARNT TOOL REJOIN (Rust) • {}", dn.chars().take(40).collect::<String>())
    }
}

#[derive(Clone)]
pub struct Hook {
    cfg: Arc<Mutex<ConfigData>>,
    agent: ureq::Agent,
}

impl Hook {
    pub fn new(cfg: Arc<Mutex<ConfigData>>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .build();
        Self { cfg, agent }
    }

    pub fn send(
        &self,
        event: &str,
        title: &str,
        desc: &str,
        fields: Vec<(String, String)>,
        shot: Option<PathBuf>,
        sync: bool,
    ) -> bool {
        let (url, mut payload, valid_shot) = {
            let c = self.cfg.lock().unwrap();
            if !event_enabled(&c, event) {
                return true;
            }
            if c.webhook.url.is_empty() {
                return false;
            }
            let flds: Vec<Value> = fields
                .into_iter()
                .take(25)
                .map(|(k, v)| {
                    let sv = scrub(&v);
                    json!({
                        "name": scrub(&k),
                        "value": if sv.is_empty() { "-".to_string() } else { sv },
                        "inline": true
                    })
                })
                .collect();
            let embed = json!({
                "title": scrub(title),
                "description": scrub(desc),
                "color": event_color(event),
                "timestamp": Utc::now().to_rfc3339(),
                "footer": { "text": footer_text(&c) },
                "fields": flds,
            });
            let mut pl = json!({
                "username": "GARNT TOOL REJOIN",
                "embeds": [embed],
            });
            if let Some(ping) = ping_for(&c, event) {
                pl["content"] = json!(ping);
            }
            let sh = shot.filter(|p| c.webhook.send_screenshot && p.exists());
            (c.webhook.url.clone(), pl, sh)
        };

        if let Some(ref p) = valid_shot {
            let fname = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("screen.png")
                .to_string();
            payload["embeds"][0]["image"] = json!({ "url": format!("attachment://{}", fname) });
        }

        if sync {
            post_discord(&self.agent, &url, &payload, valid_shot.as_ref())
        } else {
            let agent = self.agent.clone();
            thread::spawn(move || {
                let _ = post_discord(&agent, &url, &payload, valid_shot.as_ref());
            });
            true
        }
    }
}

fn post_discord(agent: &ureq::Agent, url: &str, payload: &Value, shot: Option<&PathBuf>) -> bool {
    for _ in 0..2 {
        let resp = if let Some(fp) = shot {
            match build_multipart_png(payload, fp) {
                Ok((boundary, body)) => agent
                    .post(url)
                    .set(
                        "Content-Type",
                        &format!("multipart/form-data; boundary={}", boundary),
                    )
                    .send_bytes(&body),
                Err(_) => agent.post(url).send_json(payload.clone()),
            }
        } else {
            agent.post(url).send_json(payload.clone())
        };
        match resp {
            Ok(r) => return r.status() < 300,
            Err(ureq::Error::Status(429, r)) => {
                let wait = r
                    .into_json::<Value>()
                    .ok()
                    .and_then(|v| v.get("retry_after").and_then(|x| x.as_f64()))
                    .unwrap_or(2.0)
                    .clamp(1.0, 10.0);
                thread::sleep(Duration::from_secs_f64(wait));
            }
            Err(ureq::Error::Status(code, _)) => {
                log_warn(&format!("webhook HTTP {}", code));
                return false;
            }
            Err(e) => {
                log_warn(&format!("webhook error: {}", scrub(&e.to_string())));
                return false;
            }
        }
    }
    false
}

fn build_multipart_png(payload: &Value, fp: &PathBuf) -> std::io::Result<(String, Vec<u8>)> {
    let bytes = fs::read(fp)?;
    let fname = fp
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("shot.png");
    let boundary = "----GarntRejoinBoundary7MA4YWxkTrZu0gW".to_string();
    let mut body = Vec::with_capacity(bytes.len() + 1024);
    let json_str = serde_json::to_string(payload).unwrap_or_else(|_| "{}".into());

    body.extend_from_slice(format!("--{}\r\n", boundary).as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"payload_json\"\r\n\r\n");
    body.extend_from_slice(json_str.as_bytes());
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(format!("--{}\r\n", boundary).as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\nContent-Type: image/png\r\n\r\n",
            fname
        )
        .as_bytes(),
    );
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());
    Ok((boundary, body))
}

// ----------------------------------------------------------------- ConsoleHook

#[derive(Clone)]
pub struct ConsoleHook {
    cfg: Arc<Mutex<ConfigData>>,
    q: Arc<Mutex<VecDeque<String>>>,
    stop: Arc<AtomicBool>,
    agent: ureq::Agent,
}

impl ConsoleHook {
    pub fn new(cfg: Arc<Mutex<ConfigData>>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(8))
            .timeout(Duration::from_secs(15))
            .build();
        Self {
            cfg,
            q: Arc::new(Mutex::new(VecDeque::with_capacity(300))),
            stop: Arc::new(AtomicBool::new(false)),
            agent,
        }
    }

    fn target_url(&self) -> Option<(String, u64)> {
        let c = self.cfg.lock().unwrap();
        if !c.console_webhook.enabled {
            return None;
        }
        let u = if !c.console_webhook.url.is_empty() {
            c.console_webhook.url.clone()
        } else {
            c.webhook.url.clone()
        };
        if u.is_empty() {
            None
        } else {
            Some((u, c.console_webhook.flush_sec.max(3)))
        }
    }

    pub fn push(&self, line: &str) {
        if self.target_url().is_none() {
            return;
        }
        let mut q = self.q.lock().unwrap();
        if q.len() >= 300 {
            q.pop_front();
        }
        q.push_back(scrub(line).chars().take(300).collect());
    }

    pub fn start(&self) {
        if self.target_url().is_none() {
            return;
        }
        let me = self.clone();
        thread::spawn(move || {
            while !me.stop.load(Ordering::Relaxed) {
                let sec = me.target_url().map(|(_, s)| s).unwrap_or(10);
                for _ in 0..(sec * 5) {
                    if me.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
                me.flush();
            }
        });
    }

    pub fn flush(&self) {
        let Some((url, _)) = self.target_url() else {
            return;
        };
        let lines: Vec<String> = {
            let mut q = self.q.lock().unwrap();
            q.drain(..).collect()
        };
        if lines.is_empty() {
            return;
        }
        let mut chunk = String::new();
        for ln in lines {
            if chunk.len() + ln.len() + 1 > 1850 && !chunk.is_empty() {
                self.post_raw(&url, &chunk);
                chunk.clear();
            }
            if !chunk.is_empty() {
                chunk.push('\n');
            }
            chunk.push_str(&ln);
        }
        if !chunk.is_empty() {
            self.post_raw(&url, &chunk);
        }
    }

    pub fn post_raw(&self, url: &str, text: &str) -> bool {
        let pl = json!({
            "username": "GARNT CONSOLE",
            "content": format!("```\n{}\n```", text),
        });
        post_discord(&self.agent, url, &pl, None)
    }

    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.flush();
    }
}

// ----------------------------------------------------------------- Telegram RemoteBot

pub const TG_HELP: &str = "/status — สถานะทุกอินสแตนซ์\n/rejoin <n|all> — รีจอยทันที\n/pause <n|all> — หยุดชั่วคราว\n/resume <n|all> — เล่นต่อ\n/shot — แคปหน้าจอ (รูท)\n/ram — ล้างแรม (รูท)";

pub fn tg_send_text(token: &str, chat_id: &str, text: &str) -> bool {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .build();
    let url = format!("https://api.telegram.org/bot{}/sendMessage", token);
    agent
        .post(&url)
        .send_json(json!({ "chat_id": chat_id, "text": text }))
        .map(|r| r.status() == 200)
        .unwrap_or(false)
}

pub fn tg_send_photo(token: &str, chat_id: &str, fp: &PathBuf) -> bool {
    let Ok(bytes) = fs::read(fp) else { return false };
    let fname = fp.file_name().and_then(|n| n.to_str()).unwrap_or("shot.png");
    let boundary = "----GarntTgPhotoBoundary987654321";
    let mut body = Vec::with_capacity(bytes.len() + 512);
    body.extend_from_slice(format!("--{}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{}\r\n", boundary, chat_id).as_bytes());
    body.extend_from_slice(format!("--{}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"{}\"\r\nContent-Type: image/png\r\n\r\n", boundary, fname).as_bytes());
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(25))
        .build();
    let url = format!("https://api.telegram.org/bot{}/sendPhoto", token);
    agent
        .post(&url)
        .set("Content-Type", &format!("multipart/form-data; boundary={}", boundary))
        .send_bytes(&body)
        .map(|r| r.status() == 200)
        .unwrap_or(false)
}

pub fn tg_get_updates(agent: &ureq::Agent, token: &str, offset: i64) -> Option<Vec<Value>> {
    let url = format!(
        "https://api.telegram.org/bot{}/getUpdates?timeout=20&offset={}",
        token, offset
    );
    let r = agent.get(&url).call().ok()?;
    let v = r.into_json::<Value>().ok()?;
    v.get("result")?.as_array().cloned()
}
