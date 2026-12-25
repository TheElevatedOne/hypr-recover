-- Hyprland that came back from safe mode does not send `hyprland.start`, only `config.reloaded`. This runs your
-- autostart after a normal start and once after every recovery, but not each time you change the config.
-- Copy it into your config and put your own programs into `autostart`.

local function autostart()
	hl.exec_cmd("uwsm-app -- kitty", { workspace = "1 silent" })
	hl.exec_cmd("uwsm-app -- firefox", { workspace = "2 silent" })
end

-- True once in a Hyprland that came back from safe mode: a file in its runtime directory remembers it.
local function recovered_from_safe_mode()
	local dir = (os.getenv("XDG_RUNTIME_DIR") or "") .. "/hypr/" .. (os.getenv("HYPRLAND_INSTANCE_SIGNATURE") or "")
	local safe = io.open(dir .. "/recoverycfg.lua")
	if not safe then
		return false
	end
	safe:close()
	local done = io.open(dir .. "/recovered")
	if done then
		done:close()
		return false
	end
	done = io.open(dir .. "/recovered", "w")
	if done then
		done:close()
	end
	return true
end

hl.on("hyprland.start", autostart)

hl.on("config.reloaded", function()
	if recovered_from_safe_mode() then
		autostart()
	end
end)
