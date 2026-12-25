-- Runs inside Hyprland, through the socket's `repl` request. Finds the config the way Hyprland does and checks the
-- syntax of it and of the modules it requires, without running any of it: a config with side effects must not have them
-- twice. Answers "ok <path>" or "broken <what is wrong>". `explicit` is Hyprland's --config argument, or nil.

local function exists(path)
	local file = io.open(path)
	if file then
		file:close()
	end
	return file ~= nil
end

local function find()
	local given = explicit or os.getenv("HYPRLAND_CONFIG")
	if given then
		return given
	end
	local dirs = { os.getenv("XDG_CONFIG_HOME") or "", (os.getenv("HOME") or "") .. "/.config" }
	for dir in (os.getenv("XDG_CONFIG_DIRS") or ""):gmatch("[^:]+") do
		dirs[#dirs + 1] = dir
	end
	dirs[#dirs + 1] = "/etc/xdg"
	for _, dir in ipairs(dirs) do
		local path = dir .. "/hypr/hyprland.lua"
		if dir:sub(1, 1) == "/" and exists(path) then
			return path
		end
	end
end

local main = find()
if not main then
	return "broken there is no hyprland.lua"
end

local dir = main:match("^(.*)/[^/]*$") or "."
local modules = dir .. "/?.lua;" .. dir .. "/?/init.lua"
local seen, problems = {}, {}

local function check(path)
	if seen[path] then
		return
	end
	seen[path] = true
	local chunk, problem = loadfile(path)
	if not chunk then
		problems[#problems + 1] = problem
		return
	end
	local file = io.open(path)
	local text = file and file:read("a") or ""
	if file then
		file:close()
	end
	text = text:gsub("%-%-[^\n]*", "")
	for name in text:gmatch("require%s*%(?%s*[\"']([^\"'\n]+)[\"']") do
		local module = package.searchpath(name, modules)
		if module then
			check(module)
		end
	end
end

check(main)
if #problems > 0 then
	return "broken " .. table.concat(problems, "\n")
end
return "ok " .. main
