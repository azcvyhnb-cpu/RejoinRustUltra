use crate::config::{add_secret, add_user, paths, scrub, ConfigData};
use crate::sys_android::{is_root, sh, sh_quote, stop_cmd};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct RobloxClient {
    agent: ureq::Agent,
    cookie: String,
    csrf: Mutex<String>,
}

impl RobloxClient {
    pub fn new(cookie: &str) -> Self {
        add_secret(cookie);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(8))
            .timeout(Duration::from_secs(12))
            .user_agent("Roblox/Android")
            .build();
        Self {
            agent,
            cookie: cookie.to_string(),
            csrf: Mutex::new(String::new()),
        }
    }

    fn cookie_header(&self) -> String {
        format!(".ROBLOSECURITY={}", self.cookie)
    }

    pub fn get_json(&self, url: &str) -> Result<(u16, Value), String> {
        let resp = self
            .agent
            .get(url)
            .set("Cookie", &self.cookie_header())
            .call();
        match resp {
            Ok(r) => {
                let code = r.status();
                let v = r.into_json::<Value>().unwrap_or(Value::Null);
                Ok((code, v))
            }
            Err(ureq::Error::Status(code, r)) => {
                let v = r.into_json::<Value>().unwrap_or(Value::Null);
                Ok((code, v))
            }
            Err(e) => Err(scrub(&e.to_string())),
        }
    }

    pub fn post_json(&self, url: &str, body: &Value) -> Result<(u16, Value, HashMap<String, String>), String> {
        for attempt in 0..2 {
            let token = self.csrf.lock().unwrap().clone();
            let mut req = self
                .agent
                .post(url)
                .set("Cookie", &self.cookie_header())
                .set("Content-Type", "application/json");
            if !token.is_empty() {
                req = req.set("X-CSRF-TOKEN", &token);
            }
            match req.send_json(body.clone()) {
                Ok(r) => {
                    let code = r.status();
                    let hdrs = collect_headers(&r);
                    let v = r.into_json::<Value>().unwrap_or(Value::Null);
                    return Ok((code, v, hdrs));
                }
                Err(ureq::Error::Status(403, r)) if attempt == 0 => {
                    if let Some(new_tok) = r.header("x-csrf-token") {
                        *self.csrf.lock().unwrap() = new_tok.to_string();
                        continue;
                    }
                    let hdrs = collect_headers(&r);
                    let v = r.into_json::<Value>().unwrap_or(Value::Null);
                    return Ok((403, v, hdrs));
                }
                Err(ureq::Error::Status(code, r)) => {
                    let hdrs = collect_headers(&r);
                    let v = r.into_json::<Value>().unwrap_or(Value::Null);
                    return Ok((code, v, hdrs));
                }
                Err(e) => return Err(scrub(&e.to_string())),
            }
        }
        Err("csrf retry exhausted".into())
    }

    /// -> `Ok((uid, username))` or `Err((is_bad_cookie, message))`
    pub fn who_am_i(&self) -> Result<(u64, String), (bool, String)> {
        match self.get_json("https://users.roblox.com/v1/users/authenticated") {
            Ok((200, v)) => {
                let uid = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                let name = v
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("?")
                    .to_string();
                if uid > 0 {
                    add_user(&name);
                    Ok((uid, name))
                } else {
                    Err((false, "invalid json".into()))
                }
            }
            Ok((401, _)) => Err((true, "คุกกี้หมดอายุ/ไม่ถูกต้อง".into())),
            Ok((code, _)) => Err((false, format!("HTTP {}", code))),
            Err(e) => Err((false, e.chars().take(80).collect())),
        }
    }

    /// Batch presence check for up to 50 userIds in ONE HTTPS POST!
    pub fn in_game_batch(&self, uids: &[u64]) -> Option<HashMap<u64, bool>> {
        let mut clean: Vec<u64> = Vec::new();
        for &u in uids {
            if u > 0 && !clean.contains(&u) {
                clean.push(u);
                if clean.len() >= 50 {
                    break;
                }
            }
        }
        if clean.is_empty() {
            return Some(HashMap::new());
        }
        let (code, v, _) = self
            .post_json(
                "https://presence.roblox.com/v1/presence/users",
                &json!({ "userIds": clean }),
            )
            .ok()?;
        if code != 200 {
            return None;
        }
        let mut out = HashMap::new();
        if let Some(arr) = v.get("userPresences").and_then(|x| x.as_array()) {
            for item in arr {
                if let Some(u) = item.get("userId").and_then(|x| x.as_u64()) {
                    let pt = item
                        .get("userPresenceType")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0);
                    out.insert(u, pt == 2);
                }
            }
        }
        Some(out)
    }

    pub fn in_game(&self, uid: u64) -> Option<bool> {
        self.in_game_batch(&[uid])?.get(&uid).copied()
    }

    /// Account moderation check -> `"ok"`, `"restricted"`, or `"unknown"`
    pub fn mod_status(&self) -> &'static str {
        let Ok((code, v)) = self.get_json("https://usermoderation.roblox.com/v1/not-approved") else {
            return "unknown";
        };
        if code != 200 {
            return "unknown";
        }
        if v.get("punishmentTypeDescription")
            .and_then(|x| x.as_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false)
            || v.get("punishmentId").and_then(|x| x.as_u64()).unwrap_or(0) > 0
        {
            "restricted"
        } else {
            "ok"
        }
    }

    /// Check if Roblox demands Captcha / FaceID challenge before joining `place_id`.
    pub fn join_challenge(&self, place_id: u64) -> Option<String> {
        let (code, _, hdrs) = self
            .post_json(
                "https://gamejoin.roblox.com/v1/join-game",
                &json!({ "placeId": place_id, "isTeleport": false }),
            )
            .ok()?;
        if code == 403 {
            if let Some(ct) = hdrs.get("rblx-challenge-type") {
                if !ct.is_empty() {
                    return Some(ct.clone());
                }
            }
        }
        None
    }
}

fn collect_headers(r: &ureq::Response) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for name in r.headers_names() {
        if let Some(val) = r.header(&name) {
            map.insert(name.to_ascii_lowercase(), val.to_string());
        }
    }
    map
}

// ----------------------------------------------------------------- cookie.txt management

pub fn clean_cookie(line: &str) -> String {
    let s = line.trim();
    if s.is_empty() || s.starts_with('#') || s == "-" {
        return String::new();
    }
    if let Some(idx) = s.find("_|WARNING:-DO-NOT-SHARE-THIS.") {
        return s[idx..]
            .split(|c: char| c.is_whitespace() || c == ';' || c == '"' || c == '\'')
            .next()
            .unwrap_or("")
            .to_string();
    }
    if let Some(rest) = s.strip_prefix(".ROBLOSECURITY=") {
        return rest.split(';').next().unwrap_or("").trim().to_string();
    }
    s.to_string()
}

pub fn ensure_cookie_file() -> PathBuf {
    let p = paths().cookie_path.clone();
    if !p.exists() {
        let _ = fs::write(
            &p,
            "# วางคุกกี้ .ROBLOSECURITY 1 บรรทัดต่อ 1 บัญชี (เรียงตามลำดับแพ็กเกจในเมนู 4, ใส่ - ถ้าข้าม)\n",
        );
    }
    p
}

pub fn read_cookies() -> Vec<String> {
    let p = &paths().cookie_path;
    let Ok(txt) = fs::read_to_string(p) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in txt.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let ck = clean_cookie(t);
        if !ck.is_empty() {
            add_secret(&ck);
        }
        out.push(ck);
    }
    out
}

pub fn cookie_pairs(cfg: &ConfigData) -> (Vec<(String, String)>, usize) {
    let cookies = read_cookies();
    let n = cookies.iter().filter(|c| !c.is_empty()).count();
    let mut pairs = Vec::new();
    for (pkg, ck) in cfg.detected.iter().zip(cookies.iter()) {
        if !ck.is_empty() {
            pairs.push((pkg.clone(), ck.clone()));
        }
    }
    (pairs, n)
}

pub fn set_cookie_lines(updates: &BTreeMap<usize, String>) -> std::io::Result<()> {
    let p = ensure_cookie_file();
    let mut lines = read_cookies();
    let max_idx = updates.keys().copied().max().unwrap_or(0);
    if lines.len() <= max_idx {
        lines.resize(max_idx + 1, String::new());
    }
    for (&idx, val) in updates {
        lines[idx] = if val == "-" { String::new() } else { val.clone() };
    }
    let mut body = String::from("# GARNT TOOL REJOIN cookies (1 line per instance, '-' = empty)\n");
    for ck in &lines {
        if ck.is_empty() {
            body.push_str("-\n");
        } else {
            body.push_str(ck);
            body.push('\n');
        }
    }
    let tmp = p.with_extension("txt.tmp");
    fs::write(&tmp, body)?;
    fs::rename(&tmp, &p)?;
    Ok(())
}

pub fn store_cookies(cfg: &ConfigData, found: &HashMap<String, String>) -> std::io::Result<()> {
    let mut upd = BTreeMap::new();
    for (i, pkg) in cfg.detected.iter().enumerate() {
        if let Some(ck) = found.get(pkg) {
            upd.insert(i, ck.clone());
        }
    }
    set_cookie_lines(&upd)
}

// ----------------------------------------------------------------- Root SQLite cookie inject / pull / logout

fn chrome_now() -> i64 {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    (unix + 11_644_473_600) * 1_000_000
}

fn find_cookie_db(pkg: &str) -> Option<String> {
    let cmd = format!(
        "for p in /data/data/{0}/app_webview/Default/Cookies /data/data/{0}/app_webview/Cookies /data/user/0/{0}/app_webview/Default/Cookies /data/user/0/{0}/app_webview/Cookies; do [ -f \"$p\" ] && echo \"$p\" && break; done",
        pkg
    );
    let (_, out) = sh(&cmd, true, 15);
    let p = out.lines().next().unwrap_or("").trim();
    if p.is_empty() { None } else { Some(p.to_string()) }
}

pub fn read_app_cookie(pkg: &str) -> Option<String> {
    if !is_root() {
        return None;
    }
    let db_path = find_cookie_db(pkg)?;
    let tmp = paths().base.join(format!(".tmp_pull_{}.db", pkg));
    let tmp_str = tmp.to_string_lossy().into_owned();
    let (rc, _) = sh(&format!("cp {} {} && chmod 644 {}", sh_quote(&db_path), sh_quote(&tmp_str), sh_quote(&tmp_str)), true, 15);
    if rc != 0 {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    let res = (|| -> Option<String> {
        let conn = Connection::open(&tmp).ok()?;
        let mut stmt = conn
            .prepare("SELECT value FROM cookies WHERE name = '.ROBLOSECURITY' AND host_key LIKE '%roblox.com' ORDER BY last_access_utc DESC LIMIT 1")
            .ok()?;
        let val: String = stmt.query_row([], |r| r.get(0)).ok()?;
        let ck = clean_cookie(&val);
        if ck.is_empty() { None } else { Some(ck) }
    })();
    let _ = fs::remove_file(&tmp);
    res
}

pub fn pull_validated(pkgs: &[String]) -> Vec<(String, Option<String>, String, String)> {
    let mut out = Vec::new();
    for pkg in pkgs {
        match read_app_cookie(pkg) {
            Some(ck) => {
                let cli = RobloxClient::new(&ck);
                match cli.who_am_i() {
                    Ok((_, name)) => out.push((pkg.clone(), Some(ck), name, "ok".into())),
                    Err((_, err)) => out.push((pkg.clone(), None, String::new(), err)),
                }
            }
            None => out.push((pkg.clone(), None, String::new(), "ไม่พบคุกกี้ในแอป".into())),
        }
    }
    out
}

pub fn inject_cookie(pkg: &str, cookie: &str) -> (bool, String) {
    if !is_root() {
        return (false, "ต้องใช้รูท".into());
    }
    if let Some(cmd) = stop_cmd(pkg, "inject_cookie") {
        sh(&cmd, true, 15);
    }
    let Some(db_path) = find_cookie_db(pkg) else {
        return (false, "ไม่พบฐานข้อมูล Cookies ของแอป (ลองเปิดแอปก่อน 1 ครั้ง)".into());
    };
    let tmp = paths().base.join(format!(".tmp_inj_{}.db", pkg));
    let tmp_str = tmp.to_string_lossy().into_owned();
    let (rc, _) = sh(
        &format!("cp {} {} && chmod 666 {}", sh_quote(&db_path), sh_quote(&tmp_str), sh_quote(&tmp_str)),
        true,
        15,
    );
    if rc != 0 {
        let _ = fs::remove_file(&tmp);
        return (false, "คัดลอกไฟล์ Cookies ไม่สำเร็จ".into());
    }

    let edit_res = edit_cookie_db(&tmp, cookie);
    if let Err(e) = edit_res {
        let _ = fs::remove_file(&tmp);
        return (false, e);
    }

    // Preserve owner UID/GID when writing back
    let cmd = format!(
        "OWNER=$(stat -c '%u:%g' {0} 2>/dev/null || ls -ld {0} | awk '{{print $3\":\"$4}}'); cp {1} {0} && rm -f {0}-wal {0}-shm {0}-journal && [ -n \"$OWNER\" ] && chown $OWNER {0}; chmod 600 {0}",
        sh_quote(&db_path),
        sh_quote(&tmp_str)
    );
    let (rc2, out2) = sh(&cmd, true, 20);
    let _ = fs::remove_file(&tmp);
    if rc2 == 0 {
        (true, "ใส่คุกกี้สำเร็จ".into())
    } else {
        (false, format!("เขียนกลับไม่สำเร็จ: {}", scrub(&out2)))
    }
}

fn edit_cookie_db(dbfile: &PathBuf, cookie: &str) -> Result<(), String> {
    let conn = Connection::open(dbfile).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("PRAGMA table_info(cookies)")
        .map_err(|e| e.to_string())?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();
    if cols.is_empty() {
        return Err("ไม่พบตาราง cookies".into());
    }
    let _ = conn.execute("DELETE FROM cookies WHERE name = '.ROBLOSECURITY'", []);
    let now = chrome_now();
    let exp = now + 400 * 86_400 * 1_000_000;

    let mut col_names: Vec<String> = Vec::new();
    let mut params: Vec<rusqlite::types::Value> = Vec::new();
    for c in &cols {
        use rusqlite::types::Value as SqlVal;
        let val = match c.as_str() {
            "creation_utc" | "last_access_utc" | "last_update_utc" => SqlVal::Integer(now),
            "expires_utc" => SqlVal::Integer(exp),
            "host_key" => SqlVal::Text(".roblox.com".into()),
            "top_frame_site_key" => SqlVal::Text(String::new()),
            "name" => SqlVal::Text(".ROBLOSECURITY".into()),
            "value" => SqlVal::Text(cookie.to_string()),
            "encrypted_value" => SqlVal::Blob(Vec::new()),
            "path" => SqlVal::Text("/".into()),
            "is_secure" | "is_httponly" | "has_expires" | "is_persistent" | "priority" | "source_scheme" => {
                SqlVal::Integer(if c == "source_scheme" { 2 } else { 1 })
            }
            "samesite" => SqlVal::Integer(-1),
            "source_port" => SqlVal::Integer(443),
            "is_same_party" | "source_type" | "has_cross_site_ancestor" => SqlVal::Integer(0),
            _ => continue,
        };
        col_names.push(c.clone());
        params.push(val);
    }
    let placeholders = vec!["?"; col_names.len()].join(",");
    let sql = format!(
        "INSERT INTO cookies ({}) VALUES ({})",
        col_names.join(","),
        placeholders
    );
    conn.execute(&sql, rusqlite::params_from_iter(params))
        .map_err(|e| format!("SQLite insert error: {}", e))?;
    Ok(())
}

pub fn logout_package(pkg: &str) -> (bool, String) {
    if !is_root() {
        return (false, "ต้องใช้รูท".into());
    }
    if let Some(cmd) = stop_cmd(pkg, "logout") {
        sh(&cmd, true, 15);
    }
    let cmd = format!(
        "rm -f /data/data/{0}/app_webview/Default/Cookies* /data/data/{0}/app_webview/Cookies* /data/data/{0}/files/appData/LocalStorage/appStorage.json",
        pkg
    );
    let (rc, out) = sh(&cmd, true, 20);
    if rc == 0 {
        (true, "ล็อกเอาต์แล้ว".into())
    } else {
        (false, scrub(&out))
    }
}
