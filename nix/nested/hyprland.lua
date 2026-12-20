-- Hyprland config for `dev nest`, after a generated `local hypr_rex = "<binary>"`.
-- No systemd or D-Bus environment import: the nest must not touch the host session.
-- ALT, not SUPER: the host compositor takes SUPER first.
-- Scale 1: left to itself, Hyprland picks 2 for the nest's window.
hl.monitor({ output = "", mode = "preferred", position = "auto", scale = 1 })
hl.config({
    general = { layout = "dwindle" },
    animations = { enabled = false },
    misc = { disable_hyprland_logo = true },
})

hl.bind("ALT + RETURN", hl.dsp.exec_cmd("ghostty"))
hl.bind("ALT + SHIFT + Q", hl.dsp.window.close())
hl.bind("ALT + R", hl.dsp.exec_cmd(hypr_rex .. " menu"))
hl.bind("ALT + grave", hl.dsp.exec_cmd(hypr_rex .. " toggle"))
hl.bind("ALT + backslash", hl.dsp.exec_cmd(hypr_rex .. " split right"))
hl.bind("ALT + minus", hl.dsp.exec_cmd(hypr_rex .. " split down"))

for key, side in pairs({ left = "l", right = "r", up = "u", down = "d" }) do
    hl.bind("ALT + " .. key, hl.dsp.focus({ direction = side }))
    hl.bind("ALT + CTRL + " .. key, hl.dsp.layout("resize " .. side .. " 0.05"))
    hl.bind("ALT + SHIFT + " .. key, hl.dsp.layout("move " .. side))
    hl.bind("ALT + SUPER + " .. key, hl.dsp.layout("swap " .. side))
end
hl.bind("ALT + mouse:273", function() if hyprrex then hyprrex.drag_start() end end)
hl.bind("ALT + mouse:273", function() if hyprrex then hyprrex.drag_end() end end, { release = true })
