-- Hyprland config for `dev nest`, after generated `local rextile = "<binary>"` and
-- `local binds = "<share/binds.lua>"` and `local sidebar = "<command that calls the sidebar>"`.
-- No systemd or D-Bus environment import: the nest must not touch the host session.
-- ALT, not SUPER: the host compositor takes SUPER first. Otherwise the README's binds.
-- Scale 1: left to itself, Hyprland picks 2 for the nest's window.
hl.monitor({ output = "", mode = "preferred", position = "auto", scale = 1 })
hl.config({
    general = { layout = "dwindle" },
    animations = { enabled = false },
    misc = { disable_hyprland_logo = true },
})

local rex = dofile(binds)
rex.bin = rextile

hl.bind("ALT + RETURN", rex.either(rex.split("right"), hl.dsp.exec_cmd("ghostty")))
hl.bind("ALT + SHIFT + RETURN", rex.either(rex.split("down"), hl.dsp.exec_cmd("ghostty")))
hl.bind("ALT + SHIFT + Q", rex.either(rex.close(), hl.dsp.window.close()))
hl.bind("ALT + R", hl.dsp.exec_cmd(rextile .. " menu"))
hl.bind("ALT + B", hl.dsp.exec_cmd(sidebar .. " toggle"))
hl.bind("ALT + grave", hl.dsp.exec_cmd(rextile .. " toggle"))

for key, side in pairs({ left = "l", right = "r", up = "u", down = "d" }) do
    hl.bind("ALT + " .. key, hl.dsp.focus({ direction = side }))
    hl.bind("ALT + SHIFT + " .. key, rex.either(rex.move(side), hl.dsp.window.move({ direction = side })))
end
hl.bind("ALT + mouse:273", hl.dsp.window.resize(), { mouse = true })
hl.bind("ALT + mouse:273", rex.drag_start)
hl.bind("ALT + mouse:273", rex.drag_end, { release = true })
