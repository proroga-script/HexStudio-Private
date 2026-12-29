-- This Script runs only on the Play client. Lofted shells approximate a
-- plume, expanding eddies or a vortex. All triangles are allocated once.
local assets = game:GetService("AssetService")
local player = game:GetService("Players").LocalPlayer
local fire, vortex = kind == "fire", kind == "vortex"
local sin, cos, tau = math.sin, math.cos, 2 * math.pi
local parts = {}
local clock, elapsed, average, slow = 0, 0, 1000/60, false
local connection
local function release()
    if connection then connection:Disconnect() end
    for _, layer in parts do
        if layer.mesh then layer.mesh:Destroy() end
    end
end
script.Destroying:Connect(release)

-- h is height in [0,1] for a plume or angle around the tube for a vortex.
local function point(h, theta, t, f)
    local wave = sin(theta*3 - t*5 + h*6 + f)
    local radius, y, dx, dz
    if vortex then
        local tube = 0.13 + 0.04 * turbulence * wave
        radius = 0.65 + 0.58*f + tube*cos(h)
        y = tube*sin(h) + 0.28*turbulence*sin(2*theta + t*4 + 3*f)
        dx, dz = 0, 0
    elseif fire then
        local bend = turbulence*h*h
        radius = (0.25 + f*0.28) * (1 - h)^0.7 * (1 + 0.65*sin(h*5))
        radius *= 1 + 0.22*turbulence*wave
        y = h * (1.4 + 1.45*f) * (1 + 0.1*turbulence*sin(t*8 + f*2))
        dx, dz = bend*sin(7*h - t*6 + f)*0.64, bend*cos(4*h - t*5)*0.52
    else
        radius = sin(h*math.pi) * (1 + 0.27*turbulence*wave)
        y = 2*h - 1
        dx, dz = 0, 0
    end
    if not vortex and (h == 0 or h == 1) then radius = 0 end
    return Vector3.new(dx + radius*cos(theta), y, dz + radius*sin(theta)) * scale
end

local function build(layer)
    local mesh = assert(assets:CreateEditableMesh(), "editable mesh budget exhausted")
    layer.mesh = mesh
    local vertices = layer.vertices
    local function vertex(h, theta)
        local id = mesh:AddVertex(point(h, theta, 0, layer.f))
        table.insert(vertices, { id = id, h = h, theta = theta })
        return id
    end
    local sides, rows = vortex and 10 or 7, vortex and 3 or 4
    for i = 0, rows-1 do
        local h = vortex and i*tau/rows or (i + 0.5)/rows
        for j = 0, sides-1 do vertex(h, j*tau/sides) end
    end
    local function id(i, j)
        return vertices[(i % rows)*sides + (j % sides) + 1].id
    end
    for i = 0, (vortex and rows-1 or rows-2) do
        for j = 0, sides-1 do
            local a, b = id(i,j), id(i+1,j)
            local c, d = id(i,j+1), id(i+1,j+1)
            mesh:AddTriangle(a, b, d)
            mesh:AddTriangle(a, d, c)
        end
    end
    if not vortex then
        local bottom, top = vertex(0,0), vertex(1,0)
        for j = 0, sides-1 do
            mesh:AddTriangle(bottom, id(0,j), id(0,j+1))
            mesh:AddTriangle(top, id(rows-1,j+1), id(rows-1,j))
        end
    end
    -- A resizable EditableMesh reserves about 10 MiB of editable budget
    -- even for 30 vertices. Freeze the topology and release that charge
    -- immediately. The fixed copy retains the same stable vertex IDs.
    local fixed = assert(assets:CreateEditableMeshAsync(Content.fromObject(mesh), {FixedSize = true}))
    mesh:Destroy()
    layer.mesh = fixed
    return assets:CreateMeshPartAsync(Content.fromObject(fixed), {CollisionFidelity = Enum.CollisionFidelity.Box})
end

local fallback
for i = 1, layers do
    local f = (i-1)/(layers-1)
    local layer = { f = f, vertices = {}, pose = CFrame.identity }
    parts[i] = layer
    local ok, part
    if not fallback then ok, part = pcall(build, layer) end
    if not ok or not part then
        if layer.mesh then layer.mesh:Destroy() end
        if not fallback then warn("VFX using SpecialMesh fallback:", part) end
        fallback = true
        layer.mesh, layer.vertices = nil, nil
        part = Instance.new("Part")
        local shape = Instance.new("SpecialMesh")
        shape.MeshType = Enum.MeshType.Sphere
        shape.Parent = part
        part.Size = Vector3.one * scale
    end
    part.Name = kind .. i
    part.Anchored, part.CanCollide, part.CanTouch, part.CanQuery = true, false, false, false
    part.CastShadow, part.Transparency = false, 1
    if fire then
        part.Material = Enum.Material.Neon
        part.Color = Color3.fromRGB(255, 220 - f*175, 70 - f*65)
    elseif vortex then
        part.Material = Enum.Material.Neon
        part.Color = Color3.fromRGB(55 + f*80, 215 - f*150, 255)
    else
        part.Color = Color3.fromRGB(102, 108, 121)
    end
    part.Parent = script
    layer.part = part
end

local function deform(layer, i)
    local part, f = layer.part, layer.f
    local t = clock*speed
    if layer.mesh then
        for _, v in layer.vertices do
            layer.mesh:SetPosition(v.id, point(v.h, v.theta, t, f))
        end
    end
    if fire then
        part.Transparency = 0.06 + 0.62*f
        if not layer.mesh then
            local height = 1.3 + f + 0.26*turbulence*sin(t*8 + f*3)
            part.Size = Vector3.new(0.55 + f*0.65, height, 0.55 + f*0.65) * scale
            layer.pose = CFrame.new(Vector3.new(turbulence*0.18*sin(t*7 + f), height/2, 0)*scale)
        end
    elseif vortex then
        part.Transparency = 0.1 + 0.25*f
        layer.pose = CFrame.Angles(0, t*2 + f, 0)
        if not layer.mesh then
            part.Size = Vector3.new(1.2 + f, 0.18, 0.35) * scale
            layer.pose *= CFrame.new(0, scale*0.28*turbulence*sin(t*4+f), scale*0.65)
        end
    else
        local age = (t*0.37 + (i-1)/layers) % 1
        local drift = turbulence*age
        layer.pose = CFrame.new(Vector3.new(drift*sin(5*age), age*2.65, drift*cos(7*age))*scale)
            * CFrame.Angles(age, t+f, 0)
        part.Size = Vector3.one * (0.8 + age*1.55)*scale
        part.Transparency = 1 - 0.57*sin(age*math.pi)
    end
end

local function hostFrame()
    if bodyPart then
        local character = player and player.Character
        local limb = character and character:FindFirstChild(bodyPart)
        if limb and limb:IsA("BasePart") then return limb.CFrame * offset end
    else
        local host = script.Parent
        if host and host:IsA("Attachment") then return host.WorldCFrame * offset end
        if host and host:IsA("BasePart") then return host.CFrame * offset end
    end
end

connection = game:GetService("RunService").Heartbeat:Connect(function(dt)
    clock += dt
    elapsed += dt
    average += 0.08 * (math.min(dt, 0.1)*1000 - average)
    if average > reduceMs then slow = true elseif average < recoverMs then slow = false end
    local frame = hostFrame()
    local camera = workspace.CurrentCamera
    local distance = frame and camera and (camera.CFrame.Position - frame.Position).Magnitude or 0
    local low = slow or distance > distant
    local count = if not frame or distance > cull then 0 elseif low then 2 else layers
    local due = elapsed >= 1/(if low then economyHz else normalHz)
    if due then elapsed = 0 end
    for i, layer in parts do
        if i <= count then
            if due or not layer.visible then deform(layer, i) end
            -- Follow a moving limb even between geometry updates.
            layer.part.CFrame = frame * layer.pose
            layer.visible = true
        elseif layer.visible then
            layer.part.Transparency = 1
            layer.visible = false
        end
    end
end)
