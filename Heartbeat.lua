-- GARNT TOOL REJOIN heartbeat (auto-generated)
-- ใช้กับบัญชีและเครื่องของตัวเองเท่านั้น ต้องรันผ่านเอ็กซิคิวเตอร์ที่รองรับ HTTP
local HOST     = "http://127.0.0.1:8765"
local ID       = "auto"       -- ชื่อแพ็กเกจหรือเลขอินสแตนซ์ ต้องตรงกับในเครื่องมือ
local INTERVAL = 15   -- ส่งทุกกี่วินาที
local SHOW_FPS = true    -- true = แสดงตัวเลข FPS บนจอ (ลากย้ายได้)
local DEFAULT_CAP = 0  -- FPS cap ของบัญชีที่ไม่อยู่ในรายการ (0 = ไม่แตะ)
local GRAPHICS_LEVEL = 1   -- ระดับกราฟิก 1-10 (0 = ไม่แตะ)
local VOLUME = 0            -- ระดับเสียง 0-100 (-1 = ไม่แตะ)
local REDUCE_MOTION = true -- true = เปิด Reduce Motion
local CAPS = {                  -- FPS cap ต่อบัญชี: [Roblox UserId] = FPS (ตั้งจากเมนูในเครื่องมือ)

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
