-- Hyprland config for the mouse tests, closer to a real desk than hyprland.lua: gaps, borders,
-- animations and a second monitor of another scale.
hl.monitor({ output = "", mode = "1280x800", position = "0x0", scale = 1 })
hl.monitor({ output = "side", mode = "1600x1000", position = "1280x0", scale = 1.25 })
hl.config({
    general = { layout = "dwindle", gaps_in = 5, gaps_out = 10, border_size = 1 },
    animations = { enabled = true },
    dwindle = { preserve_split = true },
    input = { follow_mouse = 1 },
    misc = { disable_hyprland_logo = true },
})

local function rex(name)
    return function()
        if rextile then rextile[name]() end
    end
end
hl.bind("SUPER + mouse:272", hl.dsp.window.drag(), { mouse = true })
hl.bind("SUPER + mouse:272", rex("drag_end"), { release = true })
hl.bind("SUPER + mouse:273", hl.dsp.window.resize(), { mouse = true })
hl.bind("SUPER + mouse:273", rex("drag_start"))
hl.bind("SUPER + mouse:273", rex("drag_end"), { release = true })
