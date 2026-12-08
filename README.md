# RejoinRustUltra — GARNT TOOL REJOIN Rust ARM64 Edition (`v3.0.0`)

เครื่องมือรีจอย Roblox อัตโนมัติแบบ **Native Rust ARM64** สำหรับ Android / UG Phone / Termux — ออกแบบมาเฉพาะสำหรับ **เปิดหลายจอลงตี้ในแมพแนว ล็อบบี้ ↔ เข้าด่าน (เปลี่ยนแมพ/เซิร์ฟเวอร์ทุก 10–20 นาทีทั้งคืน)** โดยไม่เตะจอปกติออกกลางด่าน

## ติดตั้งในคำสั่งเดียว (UG Phone / Termux)
```bash
curl -fsSL https://raw.githubusercontent.com/azcvyhnb-cpu/RejoinRustUltra/main/setup.sh | bash
```
จากนั้นรัน (โหมดรูท / UG Phone):
```bash
su -c "export TERM=xterm-256color && ~/garnt-rejoin"
```
หรือโหมดเริ่มทันที + หน้าจอประหยัด CPU สุดขีด (`Lite UI` สำหรับเปิดค้างทั้งคืน):
```bash
su -c "export TERM=xterm-256color && ~/garnt-rejoin --start --lite"
```

## จุดเด่นของเวอร์ชัน Rust (`v3.0.0`)
- **เบาและเสถียรสุดขีด:** ไบนารีไฟล์เดียว ไม่ต้องลง Python / pip / OpenSSL / Java กิน RAM เพียง **~5–10 MB** และ CPU แทบเป็น **0%** ลดโอกาสโดน Android LMK ฆ่าจอเกมตอนเปิดหลายจอพร้อมกัน
- **กันรีจอยกลางด่านครบวงจร (Teleport & Party Safe):**
  - `Heartbeat.lua` ดัก `LocalPlayer.OnTeleport` ส่งสัญญาณ `tp=1` ทันทีตอนเริ่มเปลี่ยนแมพ และใช้ `queue_on_teleport` ดึงสคริปต์ซ้ำจาก `127.0.0.1:<port>/hb.lua` อัตโนมัติ กันเอ็กซิคิวเตอร์ไม่รัน `autoexec` ซ้ำตอนเข้าด่าน
  - ช่วงรอเปลี่ยนแมพ `teleport_grace` (ค่าเริ่มต้น `120 วินาที`) ไม่รีจอยทันทีเมื่อ Roblox API ขึ้น `Online`/`Offline` ชั่วคราวตอนโหลดด่าน และไม่แคชผล `False` ค้างไว้ 60 วิ
  - เชื่อผล Roblox API แบบสด (`trust_api`) ก่อนสั่งรีจอยเมื่อ heartbeat หาย (ไม่เตะจอที่เข้าด่านปกติแล้วแต่ตัวรันสคริปต์ไม่ทำงานซ้ำ) และรองรับตั้ง `seq_wait = 0`
  - เช็กซ้ำนาทีสุดท้ายก่อน `am force-stop` ทั้งหลังรอ backoff และหลังรอคิวเปิด ถ้าจอโหลดเข้าด่านเสร็จพอดีจะ **ยกเลิกการรีจอยทันที**
  - ยืนยันหน้าต่าง Error (`err_confirm = 20s` / Teleport Error `45s`) กันข้อความแจ้งเตือนชั่วคราว แต่ยังจับ Error 277 และแอปเด้งปิด (`proc_alive = false`) ได้ไวเหมือนเดิม
- **Optimize ระดับระบบ:**
  - สแกนโปรเซสตรงจาก `/proc/<pid>/cmdline` (Zero-Fork ไม่ต้องเรียก `ps` ซ้ำ ๆ)
  - รวมเช็ก Roblox Presence API หลายบัญชีใน **1 HTTPS POST เดียว** (`in_game_batch`, สูงสุด 50 บัญชี/รอบ)
  - แนบดูแลจอที่เปิดและอยู่ในเกมอยู่แล้วอัตโนมัติตอนเริ่ม (`attach_running`) ไม่ `force-stop` ซ้ำ
  - ใช้ `config.json` และ `cookie.txt` เดิมใน `/sdcard/Download/RejoinTool/` ร่วมกับเวอร์ชัน Python ได้ 100%
  - มีครบ: Multi-Map, ดึง/ใส่คุกกี้ SQLite (bundled ไม่พึ่ง `libsqlite3.so`), ตรวจแบน, หยุดเมื่อเจอ Captcha, สลับบัญชีสำรอง, Discord Webhook (+ แนบภาพหน้าจอ), Console Webhook, Telegram Bot, ล้างแรมปลอดภัย, Lite UI และ Watchdog

---

## วิธีติดตั้งและรันบน UG Phone / Termux

> **หมายเหตุสำคัญ:** Android ไม่อนุญาตให้รันไฟล์ไบนารีจาก `/sdcard/Download` โดยตรง (พาร์ติชัน `noexec`) จึงต้องคัดลอกไบนารีมาไว้ใน `$HOME` (ใน Termux) แล้ว `chmod +x` ก่อนรัน

### วิธีที่ 1: รันสคริปต์ติดตั้งอัตโนมัติ
```bash
chmod +x setup.sh && ./setup.sh
```

### วิธีที่ 2: คัดลอกไบนารีเอง (เร็วสุด 5 วินาที)
```bash
cp /sdcard/Download/garnt-rejoin-aarch64 ~/garnt-rejoin
chmod +x ~/garnt-rejoin
```

### คำสั่งรัน
- **โหมดรูท (UG Phone — แนะนำ):**
  ```bash
  su -c "export TERM=xterm-256color && ~/garnt-rejoin"
  ```
- **โหมดไม่รูท:**
  ```bash
  ~/garnt-rejoin
  ```
- **รันโหมดเริ่มทันที + หน้าจอ Lite UI (ประหยัด CPU สุดขีดสำหรับเปิดค้างทั้งคืน):**
  ```bash
  su -c "export TERM=xterm-256color && ~/garnt-rejoin --start --lite"
  ```
- **รันผ่าน Watchdog (รีสตาร์ทเองถ้าถูกระบบปิด):**
  ```bash
  su -c "export TERM=xterm-256color && ~/garnt-rejoin --watchdog"
  ```

---

## ค่าแนะนำสำหรับเปิดหลายจอลงตี้ทั้งคืน (ล็อบบี้ ↔ ด่าน)
- **เมนู 6 → ข้อ 4 (`foreground_check`)**: **OFF** (จำเป็นเมื่อเปิดหลายจอ)
- **เมนู 6 → ข้อ 9 (`kill_all_on_drop`)**: **OFF** (กันหลุด 1 จอแล้วเตะทั้งตี้)
- **เมนู 6 → ข้อ 13 (`attach_running`)**: **ON** (ไม่รีสตาร์ทจอที่อยู่ในด่านแล้ว)
- **เมนู 6 → ข้อ 14 (`timed_rejoin_min`)**: **`0`**
- **เมนู 6 → ข้อ 16 (`teleport_grace`)**: **`120`** (หรือ `150–180` ถ้าเครื่องโหลดด่านช้ามาก)
- **เมนู 5 → ข้อ 2**: ดึงคุกกี้เก็บไว้ใน `cookie.txt` เพื่อเปิดใช้ `trust_api` ยืนยันกับ Roblox API (ถ้าไม่ใช้คุกกี้ ให้ตั้ง **เมนู 6 → 17 (Heartbeat) → ข้อ 13 (`seq_wait`) = `0`**)
- **เมนู 6 → 18 (ประสิทธิภาพ) → ข้อ 8 (`Lite UI`)**: **ON** (หรือพิมพ์ `lite` ในหน้าจอรันสดได้เลย)

## คำสั่งในคอนโซลขณะรันสด
`rejoin <เลข|all>` | `pause <เลข|all>` | `resume <เลข|all>` | `status` | `ram` | `shot` | `streamer` | `lite` | `help` | `quit`

## คอมไพล์เองจากซอร์ส
```bash
cargo build --release
cargo test
```
