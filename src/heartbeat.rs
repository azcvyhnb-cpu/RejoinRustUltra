use crate::config::{add_user, paths, ConfigData, KNOWN_EXEC_DIRS};
use crate::sys_android::{peer_uid, uid_packages};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const HB_MARK: &str = "-- GARNT TOOL REJOIN heartbeat";
pub const CUSTOM_MARK: &str = "-- GARNT custom script";

pub fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

pub const LUA_TEMPLATE: &str = r#"-- GARNT TOOL REJOIN heartbeat (auto-generated)
-- ใช้กับบัญชีและเครื่องของตัวเองเท่านั้น ต้องรันผ่านเอ็กซิคิวเตอร์ที่รองรับ HTTP
local HOST     = "http://127.0.0.1:__PORT__"
local ID       = "__ID__"       -- ชื่อแพ็กเกจหรือเลขอินสแตนซ์ ต้องตรงกับในเครื่องมือ
local INTERVAL = __INTERVAL__   -- ส่งทุกกี่วินาที
local SHOW_FPS = __SHOWFPS__    -- true = แสดงตัวเลข FPS บนจอ (ลากย้ายได้)
local DEFAULT_CAP = __DEFCAP__  -- FPS cap ของบัญชีที่ไม่อยู่ในรายการ (0 = ไม่แตะ)
local GRAPHICS_LEVEL = __GFX__   -- ระดับกราฟิก 1-10 (0 = ไม่แตะ)
local VOLUME = __VOL__            -- ระดับเสียง 0-100 (-1 = ไม่แตะ)
local REDUCE_MOTION = __RMOTION__ -- true = เปิด Reduce Motion
local CAPS = {                  -- FPS cap ต่อบัญชี: [Roblox UserId] = FPS (ตั้งจากเมนูในเครื่องมือ)
__CAPS__
}

if getgenv then
    if getgenv().__GARNT_HB_GAME == game then return end
    getgenv().__GARNT_HB_GAME = game
else
    if _G.__GARNT_HB_GAME == game then return end
    _G.__GARNT_HB_GAME = game
end

local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local HttpService = game:GetService("HttpService")
local GuiService = game:GetService("GuiService")
local UserInputService = game:GetService("UserInputService")

local lp = Players.LocalPlayer
while not lp do task.wait(0.5); lp = Players.LocalPlayer end

local capInfo = "off"
local CAP_NAMES = { "setfpscap", "set_fps_cap", "setfpslimit", "set_fps_limit", "setrobloxfps", "setfps" }
local fps = 0
local capSetAt, capVal = 0, 0

local function scanEnvs()
    local envs = {}
    local function add(t) if type(t) == "table" then table.insert(envs, t) end end
    if getgenv then pcall(function() add(getgenv()) end) end
    add(_G)
    if getfenv then pcall(function() add(getfenv(0)) end); pcall(function() add(getfenv(1)) end) end
    local base = #envs
    for i = 1, base do
        for _, n in ipairs({ "syn", "fluxus", "krnl", "Krnl", "http" }) do
            local ok, t = pcall(function() return envs[i][n] end)
            if ok then add(t) end
        end
    end
    return envs
end

local function findFn(names)
    for _, n in ipairs(names) do
        local ok, f = pcall(function() return (getfenv and getfenv()[n]) or _G[n] end)
        if ok and type(f) == "function" then return f end
    end
    for _, env in ipairs(scanEnvs()) do
        for _, n in ipairs(names) do
            local ok, f = pcall(function() return env[n] end)
            if ok and type(f) == "function" then return f end
        end
    end
    return nil
end

local cachedCapFn = nil
local function findCapFn()
    if cachedCapFn then return cachedCapFn end
    cachedCapFn = findFn(CAP_NAMES)
    return cachedCapFn
end

local function applyCap()
    local cap = CAPS[lp.UserId] or DEFAULT_CAP
    if type(cap) ~= "number" or cap <= 0 then capInfo = "off"; return end
    local fn = findCapFn()
    if not fn then capInfo = "nofn"; return end
    if not pcall(fn, cap) then capInfo = "err"; return end
    if capVal ~= cap then capVal, capSetAt = cap, os.clock() end
    if fps > 0 and os.clock() - capSetAt >= 5 and fps > cap * 1.5 + 2 then
        capInfo = "noeff" .. tostring(fps)
    else
        capInfo = "set" .. tostring(cap)
    end
end
pcall(applyCap)

local cachedUgs = nil
local function applyLite()
    if not cachedUgs then
        local ok, u = pcall(function() return UserSettings():GetService("UserGameSettings") end)
        if ok and u then cachedUgs = u else return end
    end
    local ugs = cachedUgs
    if GRAPHICS_LEVEL > 0 then
        pcall(function() ugs.SavedQualityLevel = Enum.SavedQualityLevel["QualityLevel" .. GRAPHICS_LEVEL] end)
        pcall(function() settings().Rendering.QualityLevel = GRAPHICS_LEVEL end)
    end
    if VOLUME >= 0 then
        pcall(function() ugs.MasterVolume = VOLUME / 100 end)
    end
    if REDUCE_MOTION then
        for _, n in ipairs({ "ReducedMotion", "ReducedMotionEnabled", "ReduceMotion" }) do
            pcall(function() ugs[n] = true end)
        end
    end
end
pcall(applyLite)

local lastFrame = os.clock()
local frames, winStart = 0, os.clock()
RunService.Heartbeat:Connect(function()
    local now = os.clock()
    lastFrame = now
    frames = frames + 1
    if now - winStart >= 1 then
        fps = math.floor(frames / (now - winStart) + 0.5)
        frames, winStart = 0, now
    end
end)

local function httpGet(url)
    local req = (syn and syn.request) or http_request or request or (http and http.request)
    if req then
        local ok, res = pcall(req, { Url = url, Method = "GET" })
        if ok then
            if type(res) ~= "table" then return true end
            local sc = res.StatusCode or res.status_code
            if res.Success == true or (type(sc) == "number" and sc >= 200 and sc < 300) then
                return true
            end
        end
    end
    return (pcall(function() return game:HttpGet(url) end))
end

local function errorInfo()
    local ok, msg = pcall(function() return GuiService:GetErrorMessage() end)
    if not (ok and type(msg) == "string" and msg ~= "") then return nil, 0 end
    local ok2, code = pcall(function() return GuiService:GetErrorCode().Value end)
    if not (ok2 and type(code) == "number") then code = 0 end
    return msg, code
end

local ENC_ID = HttpService:UrlEncode(ID)
local ENC_USER = HttpService:UrlEncode(lp.Name)
local LP_UID = lp.UserId

local function beat(isTp)
    local err, errcode = errorInfo()
    if not isTp and not err and game:IsLoaded() and os.clock() - lastFrame > 10 then return end
    local url = string.format("%s/hb?id=%s&user=%s&uid=%d&place=%d&job=%s&fps=%d", HOST,
        ENC_ID, ENC_USER, LP_UID, game.PlaceId or 0,
        HttpService:UrlEncode(game.JobId or ""), fps)
    if err then
        url = url .. "&err=" .. HttpService:UrlEncode(string.sub(err, 1, 120))
        if errcode > 0 then url = url .. "&errcode=" .. tostring(errcode) end
    end
    if isTp then url = url .. "&tp=1" end
    if not game:IsLoaded() then url = url .. "&loading=1" end
    url = url .. "&cap=" .. capInfo
    httpGet(url)
end

pcall(function()
    lp.OnTeleport:Connect(function(state)
        if state == Enum.TeleportState.RequestedFromServer
            or state == Enum.TeleportState.Started
            or state == Enum.TeleportState.WaitingForServer
            or state == Enum.TeleportState.InProgress then
            pcall(beat, true)
        elseif state == Enum.TeleportState.Failed then
            pcall(beat, false)
        end
    end)
end)

local qotQueued = false
local function armQueueOnTeleport()
    if qotQueued then return end
    local qot = findFn({ "queue_on_teleport", "queueonteleport", "queue_teleport" })
    if not qot then return end
    local src = string.format(
        'task.spawn(function() local u="%s/hb.lua?id=%s" local r=(syn and syn.request) or http_request or request or (http and http.request) local b=nil if r then local ok,res=pcall(r,{Url=u,Method="GET"}) if ok and type(res)=="table" then local bd=res.Body or res.body if type(bd)=="string" and #bd>50 then b=bd end end end if not b then local ok,res=pcall(function() return game:HttpGet(u) end) if ok and type(res)=="string" and #res>50 then b=res end end if b and loadstring then local fn=loadstring(b) if fn then pcall(fn) end end end)',
        HOST, ENC_ID)
    if pcall(qot, src) then qotQueued = true end
end
pcall(armQueueOnTeleport)

pcall(function() GuiService.ErrorMessageChanged:Connect(function() pcall(beat, false) end) end)
if not game:IsLoaded() then
    pcall(function() game.Loaded:Connect(function() pcall(beat, false) end) end)
end

task.spawn(function()
    local tickN = 0
    while true do
        pcall(beat, false)
        if not qotQueued then pcall(armQueueOnTeleport) end
        pcall(applyCap)
        if tickN % 4 == 0 then pcall(applyLite) end
        tickN = tickN + 1
        task.wait(INTERVAL)
    end
end)

local POS_FILE = "garnt_fps_pos.txt"

local function parentGui(gui)
    local ok = false
    if gethui then ok = pcall(function() gui.Parent = gethui() end) end
    if not ok or not gui.Parent then
        ok = pcall(function() gui.Parent = game:GetService("CoreGui") end)
    end
    if not ok or not gui.Parent then
        local pg = lp:FindFirstChildOfClass("PlayerGui") or lp:WaitForChild("PlayerGui", 10)
        if pg then gui.Parent = pg end
    end
    return gui.Parent ~= nil
end

local function loadPos()
    if not (isfile and readfile) then return nil end
    local ok, data = pcall(function() if isfile(POS_FILE) then return readfile(POS_FILE) end end)
    if ok and type(data) == "string" then
        local x, y = string.match(data, "^(%-?%d+),(%-?%d+)$")
        if x then return tonumber(x), tonumber(y) end
    end
    return nil
end

local function savePos(x, y)
    if writefile then pcall(writefile, POS_FILE, string.format("%d,%d", x, y)) end
end

local function roundFont()
    for _, name in ipairs({ "FredokaOne", "Nunito", "GothamBold" }) do
        local ok, f = pcall(function() return Enum.Font[name] end)
        if ok and f then return f end
    end
    return Enum.Font.SourceSansBold
end

local function buildFpsBox()
    local gui = Instance.new("ScreenGui")
    gui.Name = "GARNT_FPS"
    gui.ResetOnSpawn = false
    gui.IgnoreGuiInset = true
    gui.DisplayOrder = 999999
    if not parentGui(gui) then return end

    local box = Instance.new("Frame")
    box.Name = "Box"
    box.BackgroundColor3 = Color3.fromRGB(0, 0, 0)
    box.BackgroundTransparency = 0.25
    box.BorderSizePixel = 0
    box.Active = true
    box.Parent = gui

    local corner = Instance.new("UICorner")
    corner.CornerRadius = UDim.new(1, 0)
    corner.Parent = box

    local label = Instance.new("TextLabel")
    label.BackgroundTransparency = 1
    label.Size = UDim2.new(1, 0, 1, 0)
    label.Font = roundFont()
    label.TextScaled = true
    label.TextColor3 = Color3.fromRGB(255, 255, 255)
    label.Text = "FPS --"
    label.Parent = box

    local pad = Instance.new("UIPadding")
    pad.PaddingLeft = UDim.new(0.12, 0)
    pad.PaddingRight = UDim.new(0.12, 0)
    pad.PaddingTop = UDim.new(0.14, 0)
    pad.PaddingBottom = UDim.new(0.14, 0)
    pad.Parent = label

    local W, H = 72, 28
    local function viewport()
        local cam = workspace.CurrentCamera
        return (cam and cam.ViewportSize) or Vector2.new(800, 600)
    end

    local function clamp(x, y)
        local vp = viewport()
        return math.clamp(x, 0, math.max(0, vp.X - W)), math.clamp(y, 0, math.max(0, vp.Y - H))
    end

    local function layout()
        local vp = viewport()
        W = math.clamp(math.floor(vp.X * 0.055), 56, 110)
        H = math.floor(W * 0.4)
        box.Size = UDim2.fromOffset(W, H)
        local x, y = clamp(box.Position.X.Offset, box.Position.Y.Offset)
        box.Position = UDim2.fromOffset(x, y)
    end

    local sx, sy = loadPos()
    if not sx then sx, sy = 12, 64 end
    box.Position = UDim2.fromOffset(sx, sy)
    layout()

    local cam = workspace.CurrentCamera
    if cam then
        cam:GetPropertyChangedSignal("ViewportSize"):Connect(function() pcall(layout) end)
    end

    local dragging, dragStart, startX, startY = false, nil, 0, 0
    box.InputBegan:Connect(function(input)
        local t = input.UserInputType
        if t == Enum.UserInputType.MouseButton1 or t == Enum.UserInputType.Touch then
            dragging = true
            dragStart = input.Position
            startX, startY = box.Position.X.Offset, box.Position.Y.Offset
            input.Changed:Connect(function()
                if input.UserInputState == Enum.UserInputState.End then
                    dragging = false
                    savePos(box.Position.X.Offset, box.Position.Y.Offset)
                end
            end)
        end
    end)
    UserInputService.InputChanged:Connect(function(input)
        if not dragging then return end
        local t = input.UserInputType
        if t == Enum.UserInputType.MouseMovement or t == Enum.UserInputType.Touch then
            local x, y = clamp(startX + (input.Position.X - dragStart.X), startY + (input.Position.Y - dragStart.Y))
            box.Position = UDim2.fromOffset(x, y)
        end
    end)

    while gui.Parent do
        label.Text = (fps > 0) and ("FPS " .. tostring(fps)) or "FPS --"
        task.wait(0.5)
    end
end

if SHOW_FPS then
    task.spawn(function()
        if not game:IsLoaded() then pcall(function() game.Loaded:Wait() end) end
        pcall(buildFpsBox)
    end)
end
"#;

pub fn sanitize_id(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.' || *c == '-')
        .take(64)
        .collect()
}

pub fn render_lua(cfg: &ConfigData, inst_id: &str) -> String {
    let h = &cfg.heartbeat;
    let caps: BTreeMap<u64, u32> = h.fps_cap.parsed_accounts();
    let rows = caps
        .iter()
        .map(|(u, c)| format!("    [{}] = {}", u, c))
        .collect::<Vec<_>>()
        .join(",\n");
    let caps_str = if rows.is_empty() {
        String::new()
    } else {
        format!("{},", rows)
    };
    LUA_TEMPLATE
        .replace("__PORT__", &h.port.to_string())
        .replace("__INTERVAL__", &h.interval.clamp(5, 120).to_string())
        .replace("__SHOWFPS__", if h.show_fps { "true" } else { "false" })
        .replace("__DEFCAP__", &h.fps_cap.default.min(240).to_string())
        .replace("__GFX__", &h.graphics.min(10).to_string())
        .replace("__VOL__", &h.volume.clamp(-1, 100).to_string())
        .replace("__RMOTION__", if h.reduce_motion { "true" } else { "false" })
        .replace("__CAPS__", &caps_str)
        .replace("__ID__", &sanitize_id(inst_id))
}

pub fn autoexec_targets(cfg: &ConfigData) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for d in &cfg.autoexec.dirs {
        if d.contains("{pkg}") {
            for p in &cfg.detected {
                out.push((d.replace("{pkg}", p), p.clone()));
            }
        } else {
            out.push((d.clone(), "auto".to_string()));
        }
    }
    out
}

pub fn install_autoexec(cfg: &ConfigData) -> Vec<(String, String)> {
    let mut res = Vec::new();
    for (dir, ident) in autoexec_targets(cfg) {
        if KNOWN_EXEC_DIRS.contains(&dir.as_str()) {
            let parent = Path::new(&dir).parent().unwrap_or_else(|| Path::new("/"));
            if !parent.is_dir() {
                continue;
            }
        }
        let fp = Path::new(&dir).join(&cfg.autoexec.filename);
        let fp_s = fp.to_string_lossy().into_owned();
        let src = render_lua(cfg, &ident);
        if fp.exists() {
            match fs::read_to_string(&fp) {
                Ok(old) => {
                    if !old.starts_with(HB_MARK) {
                        res.push((fp_s, "skipped".into()));
                        continue;
                    }
                    if old == src {
                        res.push((fp_s, "ok".into()));
                        continue;
                    }
                }
                Err(e) => {
                    res.push((fp_s, format!("error: {}", e)));
                    continue;
                }
            }
            match fs::write(&fp, src) {
                Ok(_) => res.push((fp_s, "updated".into())),
                Err(e) => res.push((fp_s, format!("error: {}", e))),
            }
        } else {
            if let Err(e) = fs::create_dir_all(&dir) {
                res.push((fp_s, format!("error: {}", e)));
                continue;
            }
            match fs::write(&fp, src) {
                Ok(_) => res.push((fp_s, "created".into())),
                Err(e) => res.push((fp_s, format!("error: {}", e))),
            }
        }
    }
    res
}

pub fn write_heartbeat_files(cfg: &ConfigData) -> Vec<PathBuf> {
    let dir = paths().base.join("heartbeat");
    let _ = fs::create_dir_all(&dir);
    let det: Vec<String> = if cfg.detected.is_empty() {
        vec!["1".into()]
    } else {
        cfg.detected.clone()
    };
    let mut out = Vec::new();
    for (i, pkg) in det.iter().enumerate() {
        let suf = pkg.rsplit('.').next().unwrap_or("app");
        let fp = dir.join(format!("heartbeat_{}_{}.lua", i + 1, suf));
        let _ = fs::write(&fp, render_lua(cfg, pkg));
        out.push(fp);
    }
    out
}

pub fn install_custom_script(cfg: &ConfigData, name: &str, code: &str) -> Vec<(String, String)> {
    let clean_name: String = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("custom.lua")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.' || *c == '-')
        .collect();
    let body = format!("{}\n{}", CUSTOM_MARK, code);
    let mut res = Vec::new();
    for (dir, _) in autoexec_targets(cfg) {
        if KNOWN_EXEC_DIRS.contains(&dir.as_str()) {
            let parent = Path::new(&dir).parent().unwrap_or_else(|| Path::new("/"));
            if !parent.is_dir() {
                continue;
            }
        }
        let fp = Path::new(&dir).join(&clean_name);
        let fp_s = fp.to_string_lossy().into_owned();
        if fp.exists() {
            if let Ok(old) = fs::read_to_string(&fp) {
                if !old.starts_with(CUSTOM_MARK) {
                    res.push((fp_s, "skipped".into()));
                    continue;
                }
            }
        }
        let _ = fs::create_dir_all(&dir);
        let existed = fp.exists();
        match fs::write(&fp, &body) {
            Ok(_) => res.push((fp_s, if existed { "updated" } else { "created" }.into())),
            Err(e) => res.push((fp_s, format!("error: {}", e))),
        }
    }
    res
}

pub fn remove_custom_script(cfg: &ConfigData, name: &str) -> Vec<(String, String)> {
    let clean_name = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("custom.lua");
    let mut res = Vec::new();
    for (dir, _) in autoexec_targets(cfg) {
        let fp = Path::new(&dir).join(clean_name);
        if !fp.exists() {
            continue;
        }
        if let Ok(old) = fs::read_to_string(&fp) {
            if old.starts_with(CUSTOM_MARK) {
                let fp_s = fp.to_string_lossy().into_owned();
                match fs::remove_file(&fp) {
                    Ok(_) => res.push((fp_s, "removed".into())),
                    Err(e) => res.push((fp_s, format!("error: {}", e))),
                }
            }
        }
    }
    res
}

// ----------------------------------------------------------------- Heartbeats Store

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct HbRec {
    pub ts: f64,
    pub user: String,
    pub uid: String,
    pub place: String,
    pub job: String,
    pub err: String,
    pub errcode: String,
    pub tp: bool,
    pub tp_ts: f64,
    pub tp_from: Option<(String, String)>,
    pub arrived_ts: f64,
    pub loading: bool,
    pub fps: String,
    pub cap: String,
}

pub fn cap_txt(rec: &HbRec) -> String {
    let c = rec.cap.as_str();
    if c.is_empty() {
        return String::new();
    }
    let num: String = c.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if c == "off" {
        return String::new();
    }
    if c == "nofn" {
        return " | cap: nofn".into();
    }
    if c == "err" {
        return " | cap: err".into();
    }
    if c.starts_with("noeff") {
        return format!(" | cap: ไม่ติด ({})", num);
    }
    if c.starts_with("set") {
        return format!(" | cap {} ✓", num);
    }
    String::new()
}

struct HbInner {
    d: HashMap<String, HbRec>,
    by_user: HashMap<String, HbRec>,
    by_uid: HashMap<String, HbRec>,
    uid_to_pkg: HashMap<String, String>,
    user_to_pkg: HashMap<String, String>,
    single: bool,
}

#[derive(Clone)]
pub struct Heartbeats {
    inner: Arc<Mutex<HbInner>>,
}

impl Heartbeats {
    pub fn new(single: bool) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HbInner {
                d: HashMap::new(),
                by_user: HashMap::new(),
                by_uid: HashMap::new(),
                uid_to_pkg: HashMap::new(),
                user_to_pkg: HashMap::new(),
                single,
            })),
        }
    }

    pub fn lookup_mapped_pkg(&self, uid: &str) -> Option<String> {
        if uid.is_empty() {
            return None;
        }
        self.inner.lock().unwrap().uid_to_pkg.get(uid).cloned()
    }

    pub fn put(&self, q: &HashMap<String, String>, peer_pkg: Option<String>) -> bool {
        let user: String = q
            .get("user")
            .map(|s| {
                s.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || " _.-".contains(*c))
                    .take(30)
                    .collect()
            })
            .unwrap_or_default();
        let uid: String = q
            .get("uid")
            .map(|s| s.chars().filter(|c| c.is_ascii_digit()).take(20).collect())
            .unwrap_or_default();
        let raw_id = q.get("id").map(|s| sanitize_id(s)).unwrap_or_default();
        let tp = matches!(
            q.get("tp").map(|s| s.as_str()),
            Some("1") | Some("true") | Some("yes")
        );
        let loading = matches!(
            q.get("loading").map(|s| s.as_str()),
            Some("1") | Some("true") | Some("yes")
        );
        let place: String = q
            .get("place")
            .map(|s| s.chars().filter(|c| c.is_ascii_digit()).take(20).collect())
            .unwrap_or_default();
        let job: String = q
            .get("job")
            .map(|s| {
                s.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                    .take(64)
                    .collect()
            })
            .unwrap_or_default();
        let err: String = q
            .get("err")
            .map(|s| {
                s.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || " _.:()-".contains(*c))
                    .take(120)
                    .collect()
            })
            .unwrap_or_default();
        let errcode: String = q
            .get("errcode")
            .map(|s| s.chars().filter(|c| c.is_ascii_digit()).take(6).collect())
            .unwrap_or_default();
        let fps: String = q
            .get("fps")
            .map(|s| s.chars().filter(|c| c.is_ascii_digit()).take(4).collect())
            .unwrap_or_default();
        let cap: String = q
            .get("cap")
            .map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect())
            .unwrap_or_default();

        let now = now_f64();
        let mut g = self.inner.lock().unwrap();
        let resolved_pkg = if let Some(p) = peer_pkg {
            if !uid.is_empty() {
                g.uid_to_pkg.insert(uid.clone(), p.clone());
            }
            if !user.is_empty() {
                g.user_to_pkg.insert(user.clone(), p.clone());
            }
            Some(p)
        } else {
            (!uid.is_empty())
                .then(|| g.uid_to_pkg.get(&uid).cloned())
                .flatten()
                .or_else(|| (!user.is_empty()).then(|| g.user_to_pkg.get(&user).cloned()).flatten())
        };

        let key = resolved_pkg.unwrap_or(raw_id);
        if key.is_empty() {
            return false;
        }

        let prev = g
            .d
            .get(&key)
            .or_else(|| if !uid.is_empty() { g.by_uid.get(&uid) } else { None })
            .or_else(|| if !user.is_empty() { g.by_user.get(&user) } else { None })
            .cloned();

        let (mut tp_ts, mut tp_from, mut arrived_ts) = (
            0.0,
            None,
            prev.as_ref().map(|r| r.arrived_ts).unwrap_or(0.0),
        );
        if tp {
            tp_ts = now;
            tp_from = Some((place.clone(), job.clone()));
        } else if let Some(ref pr) = prev {
            if pr.tp_ts > 0.0 {
                if let Some(ref pf) = pr.tp_from {
                    if (&place, &job) != (&pf.0, &pf.1) && (!place.is_empty() || !job.is_empty()) {
                        tp_ts = 0.0;
                        arrived_ts = now;
                    } else if now - pr.tp_ts < 45.0 {
                        tp_ts = pr.tp_ts;
                        tp_from = pr.tp_from.clone();
                    }
                }
            }
        }

        let rec = HbRec {
            ts: now,
            user: user.clone(),
            uid: uid.clone(),
            place,
            job,
            err,
            errcode,
            tp,
            tp_ts,
            tp_from,
            arrived_ts,
            loading,
            fps,
            cap,
        };
        g.d.insert(key, rec.clone());
        if !uid.is_empty() {
            g.by_uid.insert(uid, rec.clone());
        }
        if !user.is_empty() {
            add_user(&user);
            g.by_user.insert(user, rec);
        }
        true
    }

    pub fn latest(
        &self,
        pkg: &str,
        idx: usize,
        uid: Option<u64>,
        user: &str,
        launched_at: f64,
    ) -> Option<HbRec> {
        let g = self.inner.lock().unwrap();
        let mut recs: Vec<&HbRec> = Vec::with_capacity(5);
        if let Some(r) = g.d.get(pkg) {
            recs.push(r);
        }
        if let Some(r) = g.d.get(&idx.to_string()) {
            recs.push(r);
        }
        if let Some(u) = uid {
            if let Some(r) = g.by_uid.get(&u.to_string()) {
                recs.push(r);
            }
        }
        if !user.is_empty() {
            if let Some(r) = g.by_user.get(user) {
                recs.push(r);
            }
        }
        if g.single {
            if let Some(r) = g.d.get("auto") {
                recs.push(r);
            }
        }
        if recs.is_empty() {
            return None;
        }
        let fresh_best = recs
            .iter()
            .filter(|r| r.ts >= launched_at)
            .max_by(|a, b| a.ts.total_cmp(&b.ts));
        if let Some(r) = fresh_best {
            return Some((*r).clone());
        }
        recs.iter()
            .max_by(|a, b| a.ts.total_cmp(&b.ts))
            .map(|r| (*r).clone())
    }

    /// Test helper to adjust timestamps on stored records.
    #[cfg(test)]
    pub fn shift_all_ts(&self, delta_sec: f64) {
        let mut guard = self.inner.lock().unwrap();
        let g = &mut *guard;
        for map in [&mut g.d, &mut g.by_user, &mut g.by_uid] {
            for r in map.values_mut() {
                r.ts += delta_sec;
                if r.tp_ts > 0.0 {
                    r.tp_ts += delta_sec;
                }
            }
        }
    }
}

// ----------------------------------------------------------------- Zero-dep HTTP Receiver (127.0.0.1:<port>)

pub struct HbServer {
    pub port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl HbServer {
    pub fn start(
        store: Heartbeats,
        port: u16,
        prefixes: Vec<String>,
        allowed_pkgs: HashSet<String>,
        cfg_for_lua: Arc<Mutex<ConfigData>>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let actual_port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, addr)) => {
                        let st = store.clone();
                        let prefs = prefixes.clone();
                        let allow = allowed_pkgs.clone();
                        let cfg_l = cfg_for_lua.clone();
                        let client_port = addr.port();
                        thread::spawn(move || {
                            handle_http_conn(stream, client_port, actual_port, st, prefs, allow, cfg_l);
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });

        Ok(Self {
            port: actual_port,
            stop,
            handle: Some(handle),
        })
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_http_conn(
    mut stream: TcpStream,
    client_port: u16,
    server_port: u16,
    store: Heartbeats,
    prefixes: Vec<String>,
    allowed_pkgs: HashSet<String>,
    cfg_for_lua: Arc<Mutex<ConfigData>>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(4)));

    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let target = first_line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query_str) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };

    let (status, body) = if path == "/ping" {
        ("200 OK", b"pong".to_vec())
    } else if path == "/hb" || path == "/hb.lua" {
        let q = parse_query(query_str);
        let raw_id = q.get("id").map(|s| sanitize_id(s)).unwrap_or_default();
        let q_uid: String = q
            .get("uid")
            .map(|s| s.chars().filter(|c| c.is_ascii_digit()).take(20).collect())
            .unwrap_or_default();

        // Skip scanning /proc/net/tcp whenever pkg is already explicit or uid is already mapped!
        let pkg = if !raw_id.is_empty()
            && raw_id != "auto"
            && (allowed_pkgs.contains(&raw_id)
                || prefixes.iter().any(|p| raw_id.starts_with(p.as_str())))
        {
            Some(raw_id.clone())
        } else if let Some(mapped) = store.lookup_mapped_pkg(&q_uid) {
            Some(mapped)
        } else {
            peer_uid(client_port, server_port).and_then(|u| {
                uid_packages().get(&u).and_then(|p| {
                    if allowed_pkgs.contains(p) || prefixes.iter().any(|pr| p.starts_with(pr.as_str())) {
                        Some(p.clone())
                    } else {
                        None
                    }
                })
            })
        };

        if path == "/hb" {
            if store.put(&q, pkg) {
                ("200 OK", b"ok".to_vec())
            } else {
                ("400 Bad Request", b"missing id".to_vec())
            }
        } else {
            let ident = pkg
                .or_else(|| if raw_id.is_empty() { None } else { Some(raw_id) })
                .unwrap_or_else(|| "auto".to_string());
            let lua = {
                let cfg = cfg_for_lua.lock().unwrap();
                render_lua(&cfg, &ident)
            };
            ("200 OK", lua.into_bytes())
        }
    } else {
        ("404 Not Found", b"not found".to_vec())
    };

    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn parse_query(q: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let dk = url_decode(k);
        let dv: String = url_decode(v).chars().take(120).collect();
        if !dk.is_empty() {
            map.insert(dk, dv);
        }
    }
    map
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
