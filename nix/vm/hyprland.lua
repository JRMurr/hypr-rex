-- Hyprland config for VM tests: one fixed-size virtual monitor, no animations.
hl.monitor({ output = "", mode = "1280x800", position = "auto", scale = 1 })
hl.config({
    general = { layout = "dwindle", gaps_in = 0, gaps_out = 0 },
    animations = { enabled = false },
    misc = { disable_hyprland_logo = true },
})
