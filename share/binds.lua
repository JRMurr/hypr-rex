-- Hyprland helpers for hypr-rex: keys that act on Rex when a Rex pane has focus, and as
-- before elsewhere. Load it with dofile and wrap your binds:
--
--   local rex = dofile("<hypr-rex>/share/hypr-rex/binds.lua")
--   hl.bind("SUPER + RETURN", rex.either(rex.split("right"), hl.dsp.exec_cmd("kitty")))
local M = {}

-- The hypr-rex command the helpers run.
M.bin = "hypr-rex"

-- Every Rex pane's window class starts with this.
local CLASS_PREFIX = "dev.hyprrex.b"

-- Whether a Rex pane has focus.
function M.focused()
    local window = hl.get_active_window()
    return window ~= nil and window.class:sub(1, #CLASS_PREFIX) == CLASS_PREFIX
end

-- A bind that runs `rex` when a Rex pane has focus, and `other` otherwise.
function M.either(rex, other)
    return function()
        hl.dispatch(M.focused() and rex or other)
    end
end

-- A shell beside the focused pane: side is left, right, up or down.
function M.split(side)
    return hl.dsp.exec_cmd(M.bin .. " split " .. side)
end

-- Close the focused pane's block, ending its program.
function M.close()
    return hl.dsp.exec_cmd(M.bin .. " close")
end

-- Move the focused pane beside its neighbour in Rex: side is l, r, u or d.
function M.move(side)
    return hl.dsp.layout("move " .. side)
end

-- Press and release binds for a mouse button that drags Rex's split borders. Bind both beside
-- your own mouse resize bind: outside a Rex tab they do nothing, and in one Hyprland's resize
-- does nothing.
function M.drag_start()
    if hyprrex then hyprrex.drag_start() end
end

function M.drag_end()
    if hyprrex then hyprrex.drag_end() end
end

return M
