use crate::config::{
    add_secret, hide_id, hide_name, is_lang_en, list_backups, paths, scrub, set_lang_en,
    set_streamer, tr, ConfigData, FPS_CAP_MAX, FPS_CAP_MIN, VERSION,
};
use crate::engine::{Engine, InstHandle};
use crate::heartbeat::{
    autoexec_targets, install_autoexec, install_custom_script, remove_custom_script,
    write_heartbeat_files, HbServer, Heartbeats,
};
use crate::notify::{tg_send_text, ConsoleHook, Hook, TG_HELP};
use crate::roblox_api::{
    cookie_pairs, ensure_cookie_file, inject_cookie, logout_package, pull_validated, read_cookies,
    store_cookies, RobloxClient,
};
use crate::sys_android::{
    apply_perf, drop_ram, find_other_rejoiners, foreground_text, is_root, kill_all_roblox,
    kill_other_rejoiners, launch_all_roblox, link_for, mem_available_mb, parse_link, proc_alive,
    scan_packages, sys_load, valid_pkg_name, wake_lock,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn clear_screen() {
    print!("\x1b[2J\x1b[H");
    let _ = io::stdout().flush();
}

fn ask(prompt: &str) -> String {
    print!("\x1b[1;36m{}\x1b[0m ", prompt);
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    line.trim().to_string()
}

fn pause() {
    let _ = ask(tr("กด Enter เพื่อกลับ...", "Press Enter to continue..."));
}

fn confirm(prompt: &str) -> bool {
    let a = ask(&format!("{} (y/N):", prompt)).to_ascii_lowercase();
    matches!(a.as_str(), "y" | "yes")
}

fn onoff(v: bool) -> &'static str {
    if v {
        "\x1b[1;32mON\x1b[0m"
    } else {
        "\x1b[2mOFF\x1b[0m"
    }
}

fn banner(cfg: &ConfigData) {
    clear_screen();
    let mode = if is_root() {
        "\x1b[1;32mROOT\x1b[0m"
    } else {
        "\x1b[1;33mNO-ROOT\x1b[0m"
    };
    let mem = mem_available_mb()
        .map(|m| format!("{} MB", m))
        .unwrap_or_else(|| "?".into());
    println!("\x1b[1;36m╔══════════════════════════════════════════════════════════╗\x1b[0m");
    println!(
        "\x1b[1;36m║\x1b[0m  \x1b[1;37mGARNT TOOL REJOIN\x1b[0m \x1b[1;32m[RUST ARM64 v{}]\x1b[0m  Teleport-Safe   \x1b[1;36m║\x1b[0m",
        VERSION
    );
    println!("\x1b[1;36m╚══════════════════════════════════════════════════════════╝\x1b[0m");
    println!(
        "  โหมด: {} | แพ็กเกจ: {} | ตรวจทุก {}s | รอเปลี่ยนแมพ {}s | RAM ว่าง {}\n",
        mode,
        cfg.selected_packages().len(),
        cfg.check_interval,
        cfg.teleport_grace,
        mem
    );
}

pub fn report_autoexec(cfg: &mut ConfigData, results: &[(String, String)], quiet_ok: bool) {
    let mut created_any = false;
    for (p, st) in results {
        if st == "ok" && quiet_ok {
            continue;
        }
        if st == "created" {
            created_any = true;
        }
        let col = if st.starts_with("error") {
            "\x1b[31m"
        } else if st == "skipped" {
            "\x1b[33m"
        } else {
            "\x1b[32m"
        };
        println!("  {}heartbeat.lua: {} → {}\x1b[0m", col, st, p);
    }
    if created_any && !cfg.autoexec.enabled_once {
        cfg.autoexec.enabled_once = true;
        cfg.heartbeat.enabled = true;
        let _ = cfg.save();
    }
}

pub fn refresh_packages(cfg: &mut ConfigData) -> Vec<String> {
    let found = scan_packages(&cfg.prefixes());
    if !found.is_empty() {
        cfg.detected = found.clone();
        if !cfg.packages.is_empty() {
            cfg.packages.retain(|p| cfg.detected.contains(p));
        }
        let _ = cfg.save();
    }
    found
}

// ----------------------------------------------------------------- 1. Start Rejoin

pub fn menu_start(cfg_arc: &Arc<Mutex<ConfigData>>, hook: &Hook, force_lite: bool) {
    // ป้องกันการรันตัวรีจอยซ้อนกัน (เช่น rejoin.py เก่าค้างอยู่ → แย่งพอร์ต 8765 และเตะจอชนกัน!)
    let others = find_other_rejoiners();
    if !others.is_empty() {
        println!("\x1b[1;31m⚠️ พบตัวรีจอยอื่นรันค้างอยู่ในเครื่อง ({} โปรเซส):\x1b[0m", others.len());
        for (pid, cmd) in &others {
            println!("  PID {}: {}", pid, cmd);
        }
        println!("\x1b[33mหากปล่อยรันซ้อนกัน ตัวเก่าจะแย่งพอร์ต heartbeat 8765 และสั่ง force-stop จอเกมชนกัน!\x1b[0m");
        let ans = ask("ปิดตัวรีจอยเก่าที่ค้างอยู่ก่อนเริ่มเลยไหม? (Y/n):").to_ascii_lowercase();
        if ans.is_empty() || ans == "y" || ans == "yes" {
            let killed = kill_other_rejoiners();
            println!("\x1b[32m✓ ปิดตัวรีจอยเก่าแล้ว {} โปรเซส\x1b[0m", killed);
        }
    }
    let (pkgs, default_uri) = {
        let mut c = cfg_arc.lock().unwrap();
        let pkgs = c.selected_packages();
        if pkgs.is_empty() {
            println!("\x1b[31mไม่พบแพ็กเกจ Roblox ไปที่เมนู 4 เพื่อสแกนก่อน\x1b[0m");
            drop(c);
            pause();
            return;
        }
        let nolink: Vec<String> = pkgs
            .iter()
            .filter(|p| parse_link(&link_for(&c, p)).is_none())
            .cloned()
            .collect();
        if !nolink.is_empty() {
            println!(
                "\x1b[31mยังไม่ได้ตั้งลิงก์เกม (หรือลิงก์ไม่ถูกต้อง) ไปที่เมนู 3 ก่อน | ขาดลิงก์: {}\x1b[0m",
                nolink.join(", ")
            );
            drop(c);
            pause();
            return;
        }
        if force_lite {
            c.performance.lite_ui = true;
        }
        if c.auto.cookie_pull_on_start && is_root() {
            let have: HashSet<String> = cookie_pairs(&c).0.into_iter().map(|(p, _)| p).collect();
            let need: Vec<String> = pkgs.iter().filter(|p| !have.contains(*p)).cloned().collect();
            if !need.is_empty() {
                println!("กำลังดึงคุกกี้จากแอป {} อินสแตนซ์...", need.len());
                let mut got = HashMap::new();
                for (pkg, ck, name, msg) in pull_validated(&need) {
                    if let Some(ck_s) = ck {
                        println!("  \x1b[32m{}: ได้คุกกี้ของ {}\x1b[0m", pkg, hide_name(&name));
                        got.insert(pkg, ck_s);
                    } else {
                        println!("  \x1b[33m{}: {}\x1b[0m", pkg, msg);
                    }
                }
                if !got.is_empty() {
                    let _ = store_cookies(&c, &got);
                }
            }
        }
        if c.auto.cookie_login_on_start {
            if is_root() {
                for (pkg, ck) in cookie_pairs(&c).0 {
                    if pkgs.contains(&pkg) {
                        let (ok, msg) = inject_cookie(&pkg, &ck);
                        println!(
                            "  {}{}: {}\x1b[0m",
                            if ok { "\x1b[32m" } else { "\x1b[31m" },
                            pkg,
                            msg
                        );
                    }
                }
            } else {
                println!("\x1b[33mข้ามการล็อกอินด้วยคุกกี้: ต้องใช้รูท\x1b[0m");
            }
        }
        if c.autoexec.auto_create {
            let res = install_autoexec(&c);
            report_autoexec(&mut c, &res, true);
        }
        let uri = parse_link(&c.game_link)
            .map(|(u, _)| u)
            .unwrap_or_else(|| parse_link(&link_for(&c, &pkgs[0])).unwrap().0);
        (pkgs, uri)
    };

    let (insts, hb, hbs) = {
        let c = cfg_arc.lock().unwrap();
        let cmap: HashMap<String, String> = cookie_pairs(&c).0.into_iter().collect();
        let insts: Vec<Arc<InstHandle>> = pkgs
            .iter()
            .map(|p| {
                let idx = c.detected.iter().position(|x| x == p).map(|i| i + 1).unwrap_or(1);
                InstHandle::new(idx, p.clone(), cmap.get(p).cloned())
            })
            .collect();
        let mut hb_opt = None;
        let mut hbs_opt = None;
        if c.heartbeat.enabled {
            let store = Heartbeats::new(insts.len() == 1);
            let allowed: HashSet<String> = pkgs.iter().cloned().collect();
            match HbServer::start(
                store.clone(),
                c.heartbeat.port,
                c.prefixes(),
                allowed,
                Arc::clone(cfg_arc),
            ) {
                Ok(srv) => {
                    println!(
                        "\x1b[32mรับ heartbeat ที่ 127.0.0.1:{} (พร้อม /hb.lua สำหรับ queue_on_teleport)\x1b[0m",
                        srv.port
                    );
                    hb_opt = Some(store);
                    hbs_opt = Some(srv);
                }
                Err(e) => {
                    println!("\x1b[31mเปิดพอร์ต heartbeat ไม่ได้ ({}) ข้ามการใช้ heartbeat\x1b[0m", e);
                }
            }
        }
        if c.auto.wake_lock {
            wake_lock(true);
        }
        apply_perf(&c);
        (insts, hb_opt, hbs_opt)
    };

    let chook = ConsoleHook::new(Arc::clone(cfg_arc));
    chook.start();
    let eng = Engine::new(
        Arc::clone(cfg_arc),
        hook.clone(),
        chook.clone(),
        default_uri,
        insts,
        hb,
    );
    eng.start();
    eng.run_live_loop();

    println!("\n\x1b[33mกำลังหยุด...\x1b[0m");
    eng.shutdown();
    chook.close();
    if let Some(s) = hbs {
        s.stop();
    }
    println!("\x1b[32mหยุดการทำงานแล้ว\x1b[0m");
    pause();
}

// ----------------------------------------------------------------- 2. Status

fn menu_status(cfg: &ConfigData) {
    banner(cfg);
    if cfg.detected.is_empty() {
        println!("\x1b[31mยังไม่พบแพ็กเกจ ลองเมนู 4 (สแกนแพ็กเกจ)\x1b[0m");
        return pause();
    }
    let (pairs, n_ck) = cookie_pairs(cfg);
    let cmap: HashSet<String> = pairs.into_iter().map(|(p, _)| p).collect();
    let sel: HashSet<String> = cfg.selected_packages().into_iter().collect();
    let fg = if is_root() { foreground_text() } else { String::new() };

    println!(" #  แพ็กเกจ                    เลือกรัน   คุกกี้   รันอยู่   อยู่หน้าจอ");
    println!(" ────────────────────────────────────────────────────────────────");
    for (i, pkg) in cfg.detected.iter().enumerate() {
        let alive = proc_alive(pkg);
        let run = if alive {
            "\x1b[32mใช่\x1b[0m"
        } else if is_root() {
            "\x1b[31mไม่\x1b[0m"
        } else {
            "\x1b[35m?\x1b[0m"
        };
        let front = if !is_root() {
            "-"
        } else if fg.contains(&format!("{}/", pkg)) {
            "\x1b[32mใช่\x1b[0m"
        } else {
            "ไม่"
        };
        println!(
            " {:<2} {:<26} {:<14} {:<6} {:<13} {}",
            i + 1,
            pkg,
            onoff(sel.contains(pkg)),
            if cmap.contains(pkg) { "มี" } else { "-" },
            run,
            front
        );
    }
    println!(
        "\n คุกกี้: {} บรรทัด | RAM ว่าง: {} MB | โหลด: {}",
        n_ck,
        mem_available_mb().map(|m| m.to_string()).unwrap_or_else(|| "?".into()),
        sys_load().map(|l| format!("{:.1}", l)).unwrap_or_else(|| "?".into())
    );
    pause();
}

// ----------------------------------------------------------------- 3. Settings & Multi-Map

fn menu_multi_map(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        println!("  ── ตั้งแมพแยกตามแอป (Multi Map) ──");
        for (i, pkg) in cfg.detected.iter().enumerate() {
            let link = link_for(cfg, pkg);
            let pid = parse_link(&link).map(|(_, p)| p).unwrap_or_default();
            let own = cfg.game_links.contains_key(pkg);
            println!(
                "  {:>2}) {:<24} | Place: {:<12} | {}{}",
                i + 1,
                pkg,
                if pid.is_empty() { "-" } else { &pid },
                if link.is_empty() { "(ยังไม่ตั้ง)" } else { &link },
                if own { " [เฉพาะแอป]" } else { " [หลัก]" }
            );
        }
        println!("\n  ใส่เลขแอป (เช่น 1,3) | a=ทุกแอป | c=ล้างทั้งหมด | 0=กลับ");
        let c = ask("เลือก:").to_ascii_lowercase().replace(' ', "");
        if c.is_empty() || c == "0" {
            return;
        }
        if c == "c" {
            cfg.game_links.clear();
            let _ = cfg.save();
            continue;
        }
        let targets: Vec<String> = if c == "a" {
            cfg.detected.clone()
        } else {
            c.split(',')
                .filter_map(|x| x.parse::<usize>().ok())
                .filter(|&i| i >= 1 && i <= cfg.detected.len())
                .map(|i| cfg.detected[i - 1].clone())
                .collect()
        };
        if targets.is_empty() {
            println!("\x1b[31mเลือกไม่ถูกต้อง\x1b[0m");
            pause();
            continue;
        }
        let v = ask(&format!("วางลิงก์เกม / Place ID สำหรับ {} แอป (- = ล้าง):", targets.len()));
        if v == "-" {
            for p in &targets {
                cfg.game_links.remove(p);
            }
        } else if !v.is_empty() {
            if parse_link(&v).is_none() {
                println!("\x1b[31mรูปแบบลิงก์ไม่ถูกต้อง\x1b[0m");
                pause();
                continue;
            }
            for p in &targets {
                cfg.game_links.insert(p.clone(), v.clone());
            }
        }
        let _ = cfg.save();
    }
}

fn menu_settings(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        println!("  ── ตั้งค่าหลัก ──");
        println!("  [1] ลิงก์เกม / Place ID       : {}", if cfg.game_link.is_empty() { "(ยังไม่ตั้ง)" } else { &cfg.game_link });
        println!("  [2] ช่วงเวลาตรวจสอบ (วินาที)   : {}", cfg.check_interval);
        println!("  [3] หน่วงเวลาเปิดแต่ละจอ (วิ) : {}", cfg.launch_delay);
        println!("  [4] ซ่อนชื่อบัญชี (Streamer)  : {}", onoff(cfg.ui.streamer_mode));
        println!("  [5] ตั้งแมพแยกตามแอป MultiMap : {} แอป", cfg.game_links.len());
        println!("  [0] กลับ");
        match ask("เลือก:").as_str() {
            "0" | "" => return,
            "1" => {
                let v = ask("วางลิงก์เกม (roblox.com/games/..., private server, หรือ Place ID):");
                if !v.is_empty() {
                    if parse_link(&v).is_some() {
                        cfg.game_link = v;
                        let _ = cfg.save();
                    } else {
                        println!("\x1b[31mรูปแบบลิงก์ไม่ถูกต้อง\x1b[0m");
                        pause();
                    }
                }
            }
            "2" => {
                if let Ok(n) = ask("ค่าใหม่ (วินาที, >=10):").parse::<u64>() {
                    if n >= 10 {
                        cfg.check_interval = n;
                        let _ = cfg.save();
                    }
                }
            }
            "3" => {
                if let Ok(n) = ask("ค่าใหม่ (วินาที, >=0):").parse::<u64>() {
                    cfg.launch_delay = n;
                    let _ = cfg.save();
                }
            }
            "4" => {
                cfg.ui.streamer_mode = !cfg.ui.streamer_mode;
                set_streamer(cfg.ui.streamer_mode);
                let _ = cfg.save();
            }
            "5" => menu_multi_map(cfg),
            _ => {}
        }
    }
}

// ----------------------------------------------------------------- 4. Scan & Select Packages

fn menu_scan(cfg: &mut ConfigData) {
    banner(cfg);
    println!("กำลังสแกนแพ็กเกจ {:?} ...", cfg.prefixes());
    let found = refresh_packages(cfg);
    if found.is_empty() {
        println!("\x1b[31mไม่พบแพ็กเกจ (พิมพ์ชื่อแพ็กเกจเองได้ คั่นด้วยคอมมา)\x1b[0m");
        let v = ask("แพ็กเกจ (Enter=ข้าม):");
        let names: Vec<String> = v
            .split(',')
            .map(str::trim)
            .filter(|s| valid_pkg_name(s))
            .map(String::from)
            .collect();
        if !names.is_empty() {
            cfg.detected = names;
            let _ = cfg.save();
        }
        return pause();
    }
    println!("\x1b[32mพบ {} แพ็กเกจ:\x1b[0m", cfg.detected.len());
    for (i, p) in cfg.detected.iter().enumerate() {
        println!("  {:>2}) {}", i + 1, p);
    }
    let v = ask("เลือกตัวที่จะรัน เช่น 1,2,3 | all=ทั้งหมด (Enter=ไม่เปลี่ยน):").to_ascii_lowercase();
    if v == "all" {
        cfg.packages.clear();
        let _ = cfg.save();
    } else if !v.is_empty() {
        let sel: Vec<String> = v
            .split(',')
            .filter_map(|x| x.trim().parse::<usize>().ok())
            .filter(|&i| i >= 1 && i <= cfg.detected.len())
            .map(|i| cfg.detected[i - 1].clone())
            .collect();
        if !sel.is_empty() {
            cfg.packages = sel;
            let _ = cfg.save();
        }
    }
    pause();
}

// ----------------------------------------------------------------- 5. Cookie Hub

fn menu_cookie_hub(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        let (_, n_ck) = cookie_pairs(cfg);
        println!("  ── จัดการคุกกี้ ({} บรรทัดใน cookie.txt) ──", n_ck);
        println!("  [1] ตรวจและใส่คุกกี้จาก cookie.txt ลงแอป (ล็อกอิน — รูท)");
        println!("  [2] ดึงคุกกี้จากแอป Roblox มาเก็บใน cookie.txt (ไว้เช็ก API — รูท)");
        println!("  [3] ล็อกเอาต์แพ็กเกจ (ลบ Cookies DB + appStorage — รูท)");
        println!("  [0] กลับ");
        match ask("เลือก:").as_str() {
            "0" | "" => return,
            "1" => {
                let p = ensure_cookie_file();
                let (pairs, _) = cookie_pairs(cfg);
                if pairs.is_empty() {
                    println!("\x1b[33mยังไม่มีคุกกี้ใน {}\x1b[0m", p.display());
                    pause();
                    continue;
                }
                for (pkg, ck) in &pairs {
                    let cli = RobloxClient::new(ck);
                    match cli.who_am_i() {
                        Ok((uid, name)) => println!("  \x1b[32m✓ {} -> {} ({})\x1b[0m", pkg, hide_name(&name), hide_id(&uid.to_string())),
                        Err((_, err)) => println!("  \x1b[31m✗ {} -> {}\x1b[0m", pkg, err),
                    }
                }
                if is_root() && confirm("ใส่คุกกี้ลงแอปทั้งหมดตอนนี้เลยไหม?") {
                    for (pkg, ck) in &pairs {
                        let (ok, msg) = inject_cookie(pkg, ck);
                        println!("  {}{}: {}\x1b[0m", if ok { "\x1b[32m" } else { "\x1b[31m" }, pkg, msg);
                    }
                }
                pause();
            }
            "2" => {
                if !is_root() {
                    println!("\x1b[31mต้องใช้สิทธิ์รูท\x1b[0m");
                    pause();
                    continue;
                }
                println!("กำลังดึงคุกกี้จากแอป {} ตัว...", cfg.detected.len());
                let mut found = HashMap::new();
                for (pkg, ck, name, msg) in pull_validated(&cfg.detected) {
                    if let Some(c) = ck {
                        println!("  \x1b[32m✓ {}: {}\x1b[0m", pkg, hide_name(&name));
                        found.insert(pkg, c);
                    } else {
                        println!("  \x1b[33m- {}: {}\x1b[0m", pkg, msg);
                    }
                }
                if !found.is_empty() {
                    let _ = store_cookies(cfg, &found);
                    println!("\x1b[32mบันทึกคุกกี้แล้ว {} บัญชี → {}\x1b[0m", found.len(), paths().cookie_path.display());
                }
                pause();
            }
            "3" => {
                if !is_root() {
                    println!("\x1b[31mต้องใช้สิทธิ์รูท\x1b[0m");
                    pause();
                    continue;
                }
                for (i, p) in cfg.detected.iter().enumerate() {
                    println!("  {:>2}) {}", i + 1, p);
                }
                let v = ask("เลือกแพ็กเกจ (เช่น 1,3 หรือ all):").to_ascii_lowercase();
                let targets: Vec<String> = if v == "all" {
                    cfg.detected.clone()
                } else {
                    v.split(',')
                        .filter_map(|x| x.trim().parse::<usize>().ok())
                        .filter(|&i| i >= 1 && i <= cfg.detected.len())
                        .map(|i| cfg.detected[i - 1].clone())
                        .collect()
                };
                if !targets.is_empty() && confirm(&format!("ล็อกเอาต์ {} แพ็กเกจ?", targets.len())) {
                    for p in &targets {
                        let (ok, msg) = logout_package(p);
                        println!("  {}{}: {}\x1b[0m", if ok { "\x1b[32m" } else { "\x1b[31m" }, p, msg);
                    }
                }
                pause();
            }
            _ => {}
        }
    }
}

// ----------------------------------------------------------------- 6. Automation / Heartbeat / Performance

fn menu_auto(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        println!("  ── ตั้งค่าอัตโนมัติ (Teleport & Party Safe) ──");
        println!("  [ 1] เริ่มรีจอยทันทีเมื่อเปิดโปรแกรม           : {}", onoff(cfg.auto.start_on_launch));
        println!("  [ 2] เปิด Wake-lock ขณะรัน                    : {}", onoff(cfg.auto.wake_lock));
        println!("  [ 3] Force-stop ก่อนเปิดเกมใหม่ (รูท)         : {}", onoff(cfg.auto.force_stop));
        println!("  [ 4] ตรวจว่าแอปอยู่หน้าจอ (เปิดหลายจอให้ปิด!) : {}", onoff(cfg.auto.foreground_check));
        println!("  [ 5] แคปหน้าจอเมื่อหลุด/ค้าง (รูท)            : {}", onoff(cfg.auto.screenshot_on_crash));
        println!("  [ 6] ล็อกอินด้วยคุกกี้อัตโนมัติก่อนเริ่ม (รูท) : {}", onoff(cfg.auto.cookie_login_on_start));
        println!("  [ 7] ตรวจสถานะในเกมผ่าน Roblox API            : {}", onoff(cfg.auto.presence_check));
        println!("  [ 8] ดึงคุกกี้จากแอปอัตโนมัติก่อนเริ่ม (รูท)  : {}", onoff(cfg.auto.cookie_pull_on_start));
        println!("  [ 9] หลุด 1 จอ -> รีจอยทุกจอ (ลงตี้ให้ปิด!)   : {}", onoff(cfg.auto.kill_all_on_drop));
        println!("  [10] ตรวจแบน/คำเตือนบัญชีผ่าน API             : {}", onoff(cfg.auto.ban_check));
        println!("  [11] หยุดรีจอยเมื่อเจอ Captcha/FaceID          : {}", onoff(cfg.auto.captcha_pause));
        println!("  [12] สลับบัญชีสำรองเมื่อคุกกี้ตาย/โดนแบน (รูท): {}", onoff(cfg.auto.account_switch));
        println!("  [13] แนบดูแลจอที่อยู่ในเกมแล้วตอนเริ่ม (ไม่เตะ): {}", onoff(cfg.auto.attach_running));
        println!("  ──────────────────────────────────────────────────────");
        println!("  [14] รีจอยตามเวลา (นาที, 0=ปิด)               : {}", cfg.auto.timed_rejoin_min);
        println!("  [15] เวลารอเข้าเกมหลังเปิดแอป (วินาที)         : {}", cfg.join_grace);
        println!("  [16] เวลารอเปลี่ยนแมพ/เข้าด่าน (วินาที)        : {}", cfg.teleport_grace);
        println!("  [17] ตั้งค่า Heartbeat / FPS Cap / Autoexec ... : {}", onoff(cfg.heartbeat.enabled));
        println!("  [18] ประสิทธิภาพ: ล้างแรม / CPU / Lite UI ...");
        println!("  [ 0] กลับ");
        match ask("เลือกหมายเลข:").as_str() {
            "0" | "" => return,
            "1" => cfg.auto.start_on_launch = !cfg.auto.start_on_launch,
            "2" => cfg.auto.wake_lock = !cfg.auto.wake_lock,
            "3" => cfg.auto.force_stop = !cfg.auto.force_stop,
            "4" => cfg.auto.foreground_check = !cfg.auto.foreground_check,
            "5" => cfg.auto.screenshot_on_crash = !cfg.auto.screenshot_on_crash,
            "6" => cfg.auto.cookie_login_on_start = !cfg.auto.cookie_login_on_start,
            "7" => cfg.auto.presence_check = !cfg.auto.presence_check,
            "8" => cfg.auto.cookie_pull_on_start = !cfg.auto.cookie_pull_on_start,
            "9" => cfg.auto.kill_all_on_drop = !cfg.auto.kill_all_on_drop,
            "10" => cfg.auto.ban_check = !cfg.auto.ban_check,
            "11" => cfg.auto.captcha_pause = !cfg.auto.captcha_pause,
            "12" => cfg.auto.account_switch = !cfg.auto.account_switch,
            "13" => cfg.auto.attach_running = !cfg.auto.attach_running,
            "14" => {
                if let Ok(n) = ask("รีจอยตามเวลา (นาที, 0=ปิด):").parse::<u64>() {
                    cfg.auto.timed_rejoin_min = n;
                }
            }
            "15" => {
                if let Ok(n) = ask("เวลารอเข้าเกมหลังเปิดแอป (30-600 วิ):").parse::<u64>() {
                    cfg.join_grace = n.clamp(30, 600);
                }
            }
            "16" => {
                if let Ok(n) = ask("เวลารอเปลี่ยนแมพ/เข้าด่าน (30-600 วิ):").parse::<u64>() {
                    cfg.teleport_grace = n.clamp(30, 600);
                }
            }
            "17" => menu_heartbeat(cfg),
            "18" => menu_perf(cfg),
            _ => continue,
        }
        let _ = cfg.save();
    }
}

fn menu_heartbeat(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        println!("  ── Heartbeat (สคริปต์ในเกม + กันหลุดเปลี่ยนด่าน) ──");
        println!("  [ 1] เปิดใช้ heartbeat                           : {}", onoff(cfg.heartbeat.enabled));
        println!("  [ 2] พอร์ตรับสัญญาณ (127.0.0.1)                  : {}", cfg.heartbeat.port);
        println!("  [ 3] สคริปต์ส่งทุก (วินาที)                      : {}", cfg.heartbeat.interval);
        println!("  [ 4] ถือว่าเงียบเมื่อเกิน (วินาที)               : {}", cfg.heartbeat.timeout);
        println!("  [ 5] สร้างไฟล์ .lua แยกแต่ละอินสแตนซ์ (heartbeat/)");
        println!("  [ 6] สร้าง/อัปเดต heartbeat.lua ใน autoexec ตอนนี้");
        println!("  [ 7] อัปเดต heartbeat.lua อัตโนมัติตอนเริ่ม      : {}", onoff(cfg.autoexec.auto_create));
        println!("  [ 8] แสดงตัวเลข FPS บนจอเกม                      : {}", onoff(cfg.heartbeat.show_fps));
        println!("  [ 9] FPS Cap ค่าเริ่มต้น (0=ไม่แตะ, 5-240)       : {}", cfg.heartbeat.fps_cap.default);
        println!("  [10] กราฟิกในเกม (0=ไม่แตะ, 1-10)                : {}", cfg.heartbeat.graphics);
        println!("  [11] ระดับเสียงในเกม (-1=ไม่แตะ, 0-100)          : {}", cfg.heartbeat.volume);
        println!("  [12] เปิด Reduce Motion                          : {}", onoff(cfg.heartbeat.reduce_motion));
        println!("  [13] เช็กทีละบัญชี: รอนานสุด (วิ, 0=ปิดรีจากเงียบ): {}", cfg.heartbeat.seq_wait);
        println!("  [14] เชื่อผล Roblox API เมื่อ heartbeat หาย      : {}", onoff(cfg.heartbeat.trust_api));
        println!("  [15] นำเข้า/ลบสคริปต์ของคุณลง autoexec");
        println!("  [ 0] กลับ");
        let c = ask("เลือก:");
        let mut sync_lua = false;
        match c.as_str() {
            "0" | "" => return,
            "1" => cfg.heartbeat.enabled = !cfg.heartbeat.enabled,
            "2" => {
                if let Ok(p) = ask("พอร์ต (1024-65535):").parse::<u16>() {
                    if p >= 1024 {
                        cfg.heartbeat.port = p;
                        sync_lua = true;
                    }
                }
            }
            "3" => {
                if let Ok(v) = ask("ส่งทุก (5-120 วิ):").parse::<u64>() {
                    cfg.heartbeat.interval = v.clamp(5, 120);
                    sync_lua = true;
                }
            }
            "4" => {
                if let Ok(v) = ask("timeout (30-600 วิ):").parse::<u64>() {
                    cfg.heartbeat.timeout = v.clamp(30, 600);
                }
            }
            "5" => {
                for p in write_heartbeat_files(cfg) {
                    println!("  \x1b[32mสร้างแล้ว: {}\x1b[0m", p.display());
                }
                pause();
            }
            "6" => {
                let res = install_autoexec(cfg);
                report_autoexec(cfg, &res, false);
                pause();
            }
            "7" => cfg.autoexec.auto_create = !cfg.autoexec.auto_create,
            "8" => {
                cfg.heartbeat.show_fps = !cfg.heartbeat.show_fps;
                sync_lua = true;
            }
            "9" => {
                let v = ask(&format!("FPS Cap เริ่มต้น (0=ไม่แตะ หรือ {}-{}):", FPS_CAP_MIN, FPS_CAP_MAX));
                if let Ok(n) = v.parse::<u32>() {
                    if n == 0 || (FPS_CAP_MIN..=FPS_CAP_MAX).contains(&n) {
                        cfg.heartbeat.fps_cap.default = n;
                        sync_lua = true;
                    }
                }
            }
            "10" => {
                if let Ok(n) = ask("กราฟิก (0-10):").parse::<u8>() {
                    cfg.heartbeat.graphics = n.min(10);
                    sync_lua = true;
                }
            }
            "11" => {
                let v = ask("เสียง (0-100 หรือ - = ไม่แตะ):");
                if v == "-" {
                    cfg.heartbeat.volume = -1;
                    sync_lua = true;
                } else if let Ok(n) = v.parse::<i32>() {
                    cfg.heartbeat.volume = n.clamp(-1, 100);
                    sync_lua = true;
                }
            }
            "12" => {
                cfg.heartbeat.reduce_motion = !cfg.heartbeat.reduce_motion;
                sync_lua = true;
            }
            "13" => {
                if let Ok(v) = ask("seq_wait (0=ปิด หรือ 30-900 วิ):").parse::<u64>() {
                    if v == 0 || (30..=900).contains(&v) {
                        cfg.heartbeat.seq_wait = v;
                    }
                }
            }
            "14" => cfg.heartbeat.trust_api = !cfg.heartbeat.trust_api,
            "15" => menu_custom_script(cfg),
            _ => continue,
        }
        let _ = cfg.save();
        if sync_lua && cfg.autoexec.auto_create {
            let res = install_autoexec(cfg);
            report_autoexec(cfg, &res, true);
        }
    }
}

fn menu_custom_script(cfg: &ConfigData) {
    println!("  1) อ่านจากไฟล์   2) ลบสคริปต์ที่นำเข้าไว้   0) กลับ");
    let c = ask("เลือก:");
    if c != "1" && c != "2" {
        return;
    }
    let name = ask("ชื่อไฟล์ (เช่น farm.lua):");
    let name = if name.is_empty() { "custom.lua".to_string() } else { name };
    if c == "2" {
        for (p, st) in remove_custom_script(cfg, &name) {
            println!("  {} -> {}", p, st);
        }
    } else {
        let p = ask("พาธไฟล์ต้นทาง:");
        match fs::read_to_string(&p) {
            Ok(code) => {
                for (fp, st) in install_custom_script(cfg, &name, &code) {
                    println!("  {} -> {}", fp, st);
                }
            }
            Err(e) => println!("\x1b[31mอ่านไฟล์ไม่ได้: {}\x1b[0m", e),
        }
    }
    pause();
}

fn menu_perf(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        println!("  ── ประสิทธิภาพ: ล้างแรม / CPU / Lite UI ──");
        println!("  [ 1] ล้างแรมอัตโนมัติ (รูท)              : {}", onoff(cfg.ram.enabled));
        println!("  [ 2] ล้างแรมทุก (นาที, 0=ปิดตามเวลา)     : {}", cfg.ram.interval_min);
        println!("  [ 3] ล้างเมื่อแรมว่างต่ำกว่า (MB)         : {}", cfg.ram.min_free_mb);
        println!("  [ 4] ปิดแอปพื้นหลัง cached (am kill)     : {}", onoff(cfg.ram.kill_cached));
        println!("  [ 5] ปิดแอปอื่นที่ไม่เกี่ยวข้อง (รูท)    : {}", onoff(cfg.ram.kill_others));
        println!("  [ 6] โหมดประหยัด CPU (nice + cache API)  : {}", onoff(cfg.performance.low_cpu));
        println!("  [ 7] รีเฟรชแผงสถานะทุก (1-30 วิ)         : {}", cfg.performance.ui_refresh_sec);
        println!("  [ 8] โหมดหน้าจอประหยัดสุดขีด (Lite UI)   : {}", onoff(cfg.performance.lite_ui));
        println!("  [ 9] ล้างแรมเดี๋ยวนี้");
        println!("  [ 0] กลับ");
        match ask("เลือก:").as_str() {
            "0" | "" => return,
            "1" => cfg.ram.enabled = !cfg.ram.enabled,
            "2" => {
                if let Ok(n) = ask("นาที (0-1440):").parse::<u64>() {
                    cfg.ram.interval_min = n.min(1440);
                }
            }
            "3" => {
                if let Ok(n) = ask("MB (0-8192):").parse::<u64>() {
                    cfg.ram.min_free_mb = n.min(8192);
                }
            }
            "4" => cfg.ram.kill_cached = !cfg.ram.kill_cached,
            "5" => cfg.ram.kill_others = !cfg.ram.kill_others,
            "6" => cfg.performance.low_cpu = !cfg.performance.low_cpu,
            "7" => {
                if let Ok(n) = ask("วินาที (1-30):").parse::<u64>() {
                    cfg.performance.ui_refresh_sec = n.clamp(1, 30);
                }
            }
            "8" => cfg.performance.lite_ui = !cfg.performance.lite_ui,
            "9" => {
                let (ok, b4, af, det) = drop_ram(cfg);
                println!("  ผล: {} | {:?} -> {:?} MB | {}", if ok { "OK" } else { "ERR" }, b4, af, det);
                pause();
            }
            _ => continue,
        }
        let _ = cfg.save();
    }
}

// ----------------------------------------------------------------- 7. Discord Webhook & Alerts

fn menu_webhook(cfg_arc: &Arc<Mutex<ConfigData>>, hook: &Hook) {
    loop {
        {
            let c = cfg_arc.lock().unwrap();
            banner(&c);
            let url_s = if c.webhook.url.is_empty() {
                "(ยังไม่ตั้ง)".to_string()
            } else {
                format!("{}…", c.webhook.url.chars().take(36).collect::<String>())
            };
            println!("  ── Discord Webhook & Alerts ──");
            println!("  [1] เปิดใช้ Webhook                   : {}", onoff(c.webhook.enabled));
            println!("  [2] URL Webhook                       : {}", url_s);
            println!("  [3] แนบภาพหน้าจอ (รูท)                : {}", onoff(c.webhook.send_screenshot));
            println!("  [4] รายงานสถานะทุก (นาที, 0=ปิด)       : {}", c.webhook.periodic_min);
            println!("  [5] ชื่อเครื่อง (footer)               : {}", if c.webhook.device_name.is_empty() { "-" } else { &c.webhook.device_name });
            println!("  [6] Console Webhook (ส่ง log สด)      : {}", onoff(c.console_webhook.enabled));
            println!("  [7] แจ้งเตือนผิดปกติ (รีจอยถี่/แรมต่ำ): {}", onoff(c.alert.enabled));
            println!("  [8] ส่งข้อความทดสอบ");
            println!("  [0] กลับ");
        }
        match ask("เลือก:").as_str() {
            "0" | "" => return,
            "1" => {
                let mut c = cfg_arc.lock().unwrap();
                c.webhook.enabled = !c.webhook.enabled;
                let _ = c.save();
            }
            "2" => {
                let v = ask("วาง Discord Webhook URL (Enter=ไม่เปลี่ยน):");
                if !v.is_empty() {
                    add_secret(&v);
                    let mut c = cfg_arc.lock().unwrap();
                    c.webhook.url = v;
                    let _ = c.save();
                }
            }
            "3" => {
                let mut c = cfg_arc.lock().unwrap();
                c.webhook.send_screenshot = !c.webhook.send_screenshot;
                let _ = c.save();
            }
            "4" => {
                if let Ok(n) = ask("นาที (0=ปิด):").parse::<u64>() {
                    let mut c = cfg_arc.lock().unwrap();
                    c.webhook.periodic_min = n;
                    let _ = c.save();
                }
            }
            "5" => {
                let v = ask("ชื่อเครื่อง:");
                let mut c = cfg_arc.lock().unwrap();
                c.webhook.device_name = v;
                let _ = c.save();
            }
            "6" => {
                let mut c = cfg_arc.lock().unwrap();
                c.console_webhook.enabled = !c.console_webhook.enabled;
                let _ = c.save();
            }
            "7" => {
                let mut c = cfg_arc.lock().unwrap();
                c.alert.enabled = !c.alert.enabled;
                let _ = c.save();
            }
            "8" => {
                let ok = hook.send(
                    "test",
                    "🧪 ทดสอบ Webhook (Rust)",
                    "เชื่อมต่อจาก GARNT TOOL REJOIN Rust สำเร็จ ✅",
                    vec![("เวอร์ชัน".into(), VERSION.into())],
                    None,
                    true,
                );
                println!("{}", if ok { "\x1b[32mส่งสำเร็จ ✅\x1b[0m" } else { "\x1b[31mส่งไม่สำเร็จ ❌\x1b[0m" });
                pause();
            }
            _ => {}
        }
    }
}

// ----------------------------------------------------------------- 8. Open / Close All

fn menu_open_all(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        println!("  ── เปิด / ปิด Roblox ทั้งหมด ──");
        println!("  [1] เปิด Roblox ทั้งหมดทีละตัว (หน่วง {}s)", cfg.open_all_delay);
        println!("  [2] ปิด Roblox ทั้งหมด (force-stop — รูท)");
        println!("  [3] ปรับหน่วงเวลาเปิดแต่ละตัว (วินาที)");
        println!("  [0] กลับ");
        match ask("เลือก:").as_str() {
            "0" | "" => return,
            "1" => {
                launch_all_roblox(cfg);
                pause();
            }
            "2" => {
                if confirm("ปิด Roblox ทุกตัวที่เลือก?") {
                    kill_all_roblox(cfg);
                    pause();
                }
            }
            "3" => {
                if let Ok(n) = ask("หน่วงกี่วินาที (0-120):").parse::<u64>() {
                    cfg.open_all_delay = n.min(120);
                    let _ = cfg.save();
                }
            }
            _ => {}
        }
    }
}

// ----------------------------------------------------------------- 9. Extras (Telegram / Rotate)

fn menu_extra(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        let spare = read_cookies()
            .into_iter()
            .enumerate()
            .filter(|(i, c)| *i >= cfg.detected.len() && !c.is_empty())
            .count();
        println!("  ── ฟีเจอร์เสริม (Telegram / สลับบัญชี) ──");
        println!("  [1] ตรวจแบนทุกกี่นาที                  : {}", cfg.auto.ban_check_min);
        println!("  [2] สลับบัญชีตามเวลา (นาที, 0=ปิด)      : {} (สำรอง: {} บัญชี)", cfg.auto.rotate_min, spare);
        println!("  [3] เปิดบอท Telegram ควบคุมระยะไกล     : {}", onoff(cfg.remote.enabled));
        println!("  [4] Bot Token                          : {}", if cfg.remote.bot_token.is_empty() { "(ยังไม่ตั้ง)" } else { "ตั้งแล้ว" });
        println!("  [5] Chat ID ที่อนุญาต                  : {}", if cfg.remote.chat_id.is_empty() { "(ยังไม่ตั้ง)" } else { &cfg.remote.chat_id });
        println!("  [6] ทดสอบบอท Telegram");
        println!("  [0] กลับ");
        match ask("เลือก:").as_str() {
            "0" | "" => return,
            "1" => {
                if let Ok(n) = ask("นาที (1-1440):").parse::<u64>() {
                    cfg.auto.ban_check_min = n.clamp(1, 1440);
                }
            }
            "2" => {
                if let Ok(n) = ask("นาที (0-10080):").parse::<u64>() {
                    cfg.auto.rotate_min = n.min(10080);
                }
            }
            "3" => cfg.remote.enabled = !cfg.remote.enabled,
            "4" => {
                let v = ask("วาง Bot Token จาก @BotFather:");
                if !v.is_empty() {
                    add_secret(&v);
                    cfg.remote.bot_token = v;
                }
            }
            "5" => {
                let v = ask("Chat ID (ตัวเลข):");
                if !v.is_empty() {
                    cfg.remote.chat_id = v;
                }
            }
            "6" => {
                let ok = tg_send_text(
                    &cfg.remote.bot_token,
                    &cfg.remote.chat_id,
                    &format!("GARNT TOOL REJOIN Rust v{}: ทดสอบบอท ✅\n{}", VERSION, TG_HELP),
                );
                println!("{}", if ok { "\x1b[32mส่งสำเร็จ ✅\x1b[0m" } else { "\x1b[31mส่งไม่สำเร็จ ❌\x1b[0m" });
                pause();
            }
            _ => continue,
        }
        let _ = cfg.save();
    }
}

// ----------------------------------------------------------------- 10. Backup & Logs

fn menu_tools(cfg: &mut ConfigData) {
    loop {
        banner(cfg);
        println!("  ── สำรอง/กู้ค่า + ดู Log ──");
        println!("  [1] สำรอง config.json -> backup/");
        println!("  [2] กู้ค่าตั้งค่าจากไฟล์สำรอง");
        println!("  [3] ดู log ล่าสุด 30 บรรทัด");
        println!("  [0] กลับ");
        match ask("เลือก:").as_str() {
            "0" | "" => return,
            "1" => {
                match cfg.export_backup("config") {
                    Ok(p) => println!("\x1b[32mสำรองแล้ว: {}\x1b[0m", p.display()),
                    Err(e) => println!("\x1b[31mสำรองไม่ได้: {}\x1b[0m", e),
                }
                pause();
            }
            "2" => {
                let names = list_backups();
                if names.is_empty() {
                    println!("\x1b[33mยังไม่มีไฟล์สำรอง\x1b[0m");
                } else {
                    for (i, n) in names.iter().take(15).enumerate() {
                        println!("  {:>2}) {}", i + 1, n);
                    }
                    if let Ok(idx) = ask("เลือกไฟล์ (0=ยกเลิก):").parse::<usize>() {
                        if idx >= 1 && idx <= names.len().min(15) {
                            match cfg.import_backup(&names[idx - 1]) {
                                Ok(_) => println!("\x1b[32mกู้ค่าสำเร็จ\x1b[0m"),
                                Err(e) => println!("\x1b[31mกู้ไม่ได้: {}\x1b[0m", e),
                            }
                        }
                    }
                }
                pause();
            }
            "3" => {
                let fp = paths().log_dir.join("rejoin.log");
                match fs::read_to_string(&fp) {
                    Ok(txt) => {
                        let lines: Vec<&str> = txt.lines().collect();
                        let start = lines.len().saturating_sub(30);
                        for ln in &lines[start..] {
                            println!("{}", ln);
                        }
                    }
                    Err(_) => println!("\x1b[33mยังไม่มีไฟล์ log\x1b[0m"),
                }
                pause();
            }
            _ => {}
        }
    }
}

// ----------------------------------------------------------------- 11. System Doctor

pub fn menu_doctor(cfg: &ConfigData, interactive: bool) {
    if interactive {
        banner(cfg);
    }
    let p = paths();
    let mut checks: Vec<(bool, String)> = Vec::new();
    checks.push((
        p.storage_ok,
        if p.storage_ok {
            "ที่เก็บข้อมูล /sdcard/Download/RejoinTool เขียนได้".into()
        } else {
            format!("ใช้โฟลเดอร์สำรอง: {}", p.base.display())
        },
    ));
    checks.push((
        is_root(),
        if is_root() {
            "โหมดรูท (uid=0 / su พร้อมใช้งาน)".into()
        } else {
            "โหมดไม่รูท (ใช้ได้แต่ force-stop / ดึงคุกกี้ / แคปจอไม่ได้)".into()
        },
    ));
    checks.push((
        !cfg.detected.is_empty(),
        format!("พบแพ็กเกจ Roblox {} ตัว", cfg.detected.len()),
    ));
    let links_ok = !cfg.detected.is_empty()
        && cfg.detected.iter().all(|pk| parse_link(&link_for(cfg, pk)).is_some());
    checks.push((
        links_ok,
        if links_ok {
            "ตั้งลิงก์เกมครบทุกแพ็กเกจ".into()
        } else {
            "ยังไม่ได้ตั้งลิงก์เกม (เมนู 3)".into()
        },
    ));
    let port_free = TcpListener::bind(("127.0.0.1", cfg.heartbeat.port)).is_ok();
    checks.push((
        port_free,
        if port_free {
            format!("พอร์ต heartbeat {} ว่างพร้อมใช้งาน", cfg.heartbeat.port)
        } else {
            format!("พอร์ต heartbeat {} ถูกใช้งานอยู่", cfg.heartbeat.port)
        },
    ));
    let nd = autoexec_targets(cfg)
        .iter()
        .filter(|(d, _)| Path::new(d).parent().map(|pr| pr.is_dir()).unwrap_or(false))
        .count();
    checks.push((nd > 0, format!("พบโฟลเดอร์ autoexec {} โฟลเดอร์", nd)));

    let net_ok = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(6))
        .build()
        .get("https://www.roblox.com/")
        .call()
        .is_ok();
    checks.push((
        net_ok,
        if net_ok { "เชื่อมต่ออินเทอร์เน็ต / Roblox ได้".into() } else { "ต่อ Roblox ไม่ได้".into() },
    ));

    println!("  ── ตรวจระบบ (System Doctor) ──");
    let mut pass = 0;
    for (ok, msg) in &checks {
        if *ok {
            pass += 1;
        }
        println!("  {}  {}", if *ok { "✅" } else { "⚠️" }, msg);
    }
    println!("\n  สรุป: ผ่าน {} | เตือน {}", pass, checks.len() - pass);
    if interactive {
        pause();
    }
}

// ----------------------------------------------------------------- Main Menu Loop

pub fn run_menu(cfg_arc: Arc<Mutex<ConfigData>>, hook: Hook) {
    loop {
        {
            let c = cfg_arc.lock().unwrap();
            banner(&c);
            let lang_lbl = if is_lang_en() { "English → ไทย" } else { "ไทย → English" };
            println!("  \x1b[1;35m── เริ่มใช้งาน ──\x1b[0m");
            println!("    [1] เริ่มรีจอยอัตโนมัติ (Teleport-Safe Engine)");
            println!("    [2] แสดงสถานะอินสแตนซ์");
            println!("    [3] ตั้งค่า (ลิงก์เกม / Multi-Map / ช่วงตรวจ)");
            println!("    [4] สแกนและเลือกแพ็กเกจ Roblox");
            println!("  \x1b[1;35m── บัญชี & อัตโนมัติ ──\x1b[0m");
            println!("    [5] คุกกี้ (ล็อกอิน / ดึงจากแอป / ล็อกเอาต์)");
            println!("    [6] ตั้งค่าอัตโนมัติ (เปลี่ยนแมพ / Heartbeat / RAM / Lite UI)");
            println!("    [7] Discord Webhook & แจ้งเตือน");
            println!("    [8] เปิด / ปิด Roblox ทั้งหมด");
            println!("  \x1b[1;35m── เครื่องมือเสริม ──\x1b[0m");
            println!("    [9] ฟีเจอร์เสริม (Telegram Bot / ตรวจแบน / สลับบัญชี)");
            println!("   [10] สำรอง/กู้ค่า + ดู Log");
            println!("   [11] ตรวจระบบ (Doctor)");
            println!("   [12] ภาษา / Language ({})", lang_lbl);
            println!("    [0] ออก\n");
        }
        match ask("เลือกเมนู:").as_str() {
            "1" => menu_start(&cfg_arc, &hook, false),
            "2" => {
                let c = cfg_arc.lock().unwrap().clone();
                menu_status(&c);
            }
            "3" => {
                let mut c = cfg_arc.lock().unwrap();
                menu_settings(&mut c);
            }
            "4" => {
                let mut c = cfg_arc.lock().unwrap();
                menu_scan(&mut c);
            }
            "5" => {
                let mut c = cfg_arc.lock().unwrap();
                menu_cookie_hub(&mut c);
            }
            "6" => {
                let mut c = cfg_arc.lock().unwrap();
                menu_auto(&mut c);
            }
            "7" => menu_webhook(&cfg_arc, &hook),
            "8" => {
                let mut c = cfg_arc.lock().unwrap();
                menu_open_all(&mut c);
            }
            "9" => {
                let mut c = cfg_arc.lock().unwrap();
                menu_extra(&mut c);
            }
            "10" => {
                let mut c = cfg_arc.lock().unwrap();
                menu_tools(&mut c);
            }
            "11" => {
                let c = cfg_arc.lock().unwrap().clone();
                menu_doctor(&c, true);
            }
            "12" | "l" | "lang" => {
                let mut c = cfg_arc.lock().unwrap();
                let en = !is_lang_en();
                set_lang_en(en);
                c.ui.lang = if en { "en".into() } else { "th".into() };
                let _ = c.save();
            }
            "0" | "q" => {
                println!("\x1b[36mลาก่อน!\x1b[0m");
                return;
            }
            _ => {}
        }
    }
}

pub fn run_watchdog() -> i32 {
    let cfg_arc = Arc::new(Mutex::new(ConfigData::load()));
    let hook = Hook::new(Arc::clone(&cfg_arc));
    println!("\x1b[36mWatchdog ทำงาน (Ctrl+C เพื่อหยุด) — เครื่องมือจะสตาร์ทเองถ้าถูก Android ฆ่า\x1b[0m");
    let exe = std::env::current_exe().unwrap_or_else(|_| "garnt-rejoin".into());
    let mut n = 0u64;
    loop {
        let t0 = std::time::Instant::now();
        let status = std::process::Command::new(&exe)
            .arg("--start")
            .env("GARNT_AUTOSTART", "1")
            .status();
        let rc = status.ok().and_then(|s| s.code()).unwrap_or(1);
        if rc == 0 {
            return 0;
        }
        let up = t0.elapsed().as_secs();
        n = if up >= 600 { 1 } else { n + 1 };
        hook.send(
            "crash",
            &format!("🛡️ Watchdog: เครื่องมือถูกปิด/ล่ม (รหัส {}) กำลังเริ่มใหม่", rc),
            &format!("หยุดหลังรันมา {}s สตาร์ทใหม่ครั้งที่ {}", up, n),
            Vec::new(),
            None,
            true,
        );
        thread::sleep(Duration::from_secs((5 * n).min(60)));
    }
}

pub fn print_help() {
    println!("GARNT TOOL REJOIN [RUST v{}]", VERSION);
    println!("Usage: garnt-rejoin [OPTIONS]");
    println!("  --start, --autostart   เริ่มรีจอยทันทีโดยไม่เข้าเมนู");
    println!("  --kill-old             ปิดตัวรีจอยเก่า (rejoin.py / garnt-rejoin) ที่ค้างอยู่ก่อนเริ่ม");
    println!("  --lite                 เปิดโหมดหน้าจอประหยัดสุดขีด (Lite UI)");
    println!("  --watchdog, watch      รันโหมด Watchdog (รีสตาร์ทเองถ้าถูก Android ฆ่า)");
    println!("  --doctor               ตรวจความพร้อมของระบบแล้วจบ");
    println!("  --gen-lua <path>       สร้างไฟล์ Heartbeat.lua ออกมาที่พาธที่ระบุ");
    println!("  --version, -v          แสดงเวอร์ชัน");
    println!("  --help, -h             แสดงวิธีใช้");
    let _ = scrub("");
}
