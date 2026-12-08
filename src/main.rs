mod config;
mod engine;
mod heartbeat;
mod menu;
mod notify;
mod roblox_api;
mod sys_android;

use crate::config::{log_info, paths, prune_old_logs, ConfigData, VERSION};
use crate::heartbeat::{install_autoexec, render_lua};
use crate::menu::{menu_doctor, menu_start, print_help, refresh_packages, report_autoexec, run_menu, run_watchdog};
use crate::notify::Hook;
use crate::sys_android::{apply_perf, detect_root, is_root, kill_other_rejoiners, link_for, parse_link};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut auto_start = std::env::var("GARNT_AUTOSTART").ok().as_deref() == Some("1");
    let mut force_lite = false;
    let mut kill_old = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" | "help" => {
                print_help();
                return;
            }
            "-v" | "--version" | "version" => {
                println!("garnt-rejoin v{} (Rust {})", VERSION, std::env::consts::ARCH);
                return;
            }
            "watch" | "--watch" | "watchdog" | "--watchdog" => {
                detect_root();
                std::process::exit(run_watchdog());
            }
            "--doctor" | "doctor" => {
                detect_root();
                let mut cfg = ConfigData::load();
                refresh_packages(&mut cfg);
                menu_doctor(&cfg, false);
                return;
            }
            "--gen-lua" => {
                let out = args.get(i + 1).map(String::as_str).unwrap_or("Heartbeat.lua");
                let cfg = ConfigData::load();
                let lua = render_lua(&cfg, "auto");
                if let Err(e) = std::fs::write(out, lua) {
                    eprintln!("write error: {}", e);
                    std::process::exit(1);
                }
                println!("wrote {}", out);
                return;
            }
            "--start" | "--autostart" | "start" => {
                auto_start = true;
            }
            "--lite" | "lite" => {
                force_lite = true;
            }
            "--kill-old" => {
                kill_old = true;
            }
            _ => {}
        }
        i += 1;
    }

    detect_root();
    if kill_old {
        let n = kill_other_rejoiners();
        if n > 0 {
            println!("\x1b[32mปิดตัวรีจอยเก่าแล้ว {} โปรเซส\x1b[0m", n);
        }
    }
    let mut cfg = ConfigData::load();
    prune_old_logs(7);
    apply_perf(&cfg);

    let p = paths();
    log_info(&format!(
        "เริ่มโปรแกรม GARNT Rust v{} โหมด={} โฟลเดอร์={}",
        VERSION,
        if is_root() { "root" } else { "non-root" },
        p.base.display()
    ));
    if !p.storage_ok {
        println!(
            "\x1b[33mเขียน /sdcard/Download ไม่ได้ ใช้โฟลเดอร์สำรอง: {}\x1b[0m",
            p.base.display()
        );
    }

    println!("\x1b[2mกำลังสแกนแพ็กเกจ...\x1b[0m");
    refresh_packages(&mut cfg);
    if cfg.autoexec.auto_create {
        let res = install_autoexec(&cfg);
        report_autoexec(&mut cfg, &res, true);
    }

    let should_auto = (auto_start || cfg.auto.start_on_launch)
        && !cfg.detected.is_empty()
        && cfg
            .selected_packages()
            .iter()
            .all(|pk| parse_link(&link_for(&cfg, pk)).is_some());

    let cfg_arc = Arc::new(Mutex::new(cfg));
    let hook = Hook::new(Arc::clone(&cfg_arc));

    if should_auto {
        println!("\x1b[33mเริ่มอัตโนมัติใน 3 วินาที (Ctrl+C เพื่อยกเลิก)...\x1b[0m");
        thread::sleep(Duration::from_secs(3));
        menu_start(&cfg_arc, &hook, force_lite);
        if auto_start {
            return;
        }
    }

    run_menu(cfg_arc, hook);
}
