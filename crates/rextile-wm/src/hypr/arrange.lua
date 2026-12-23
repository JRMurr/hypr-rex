-- rextile's tiled layout for Rex tabs. The daemon loads this file with `hyprctl eval` and gives
-- each tab's workspace its split tree with rextile.set. A window goes where its class's block sits
-- in the tree. Changes made here go to the daemon as `custom>>rextile>>...` events; the daemon
-- applies them to Rex, and Rex's new tree comes back through rextile.set.
--
-- Trees are { dir = "h"|"v", ratio = <before's share>, before = <tree>, after = <tree> }, with
-- window classes as leaves.

local LAYOUT = "rextile"
local EVENT = "rextile>>"
local REFRESH = "refresh"
-- A resize never shrinks a side below this share.
local MIN_SHARE = 0.05
-- Box edges closer than this touch.
local TOUCH = 2
-- How often a drag follows the cursor: about once a frame.
local DRAG_INTERVAL_MS = 16
-- A pane carried less far than this was only clicked.
local CLICK = 10
-- A window that slips further than this under the cursor is not being carried.
local SLIP = 2
-- Dropped within this share of another pane's edge, a pane goes there; further in, they swap.
local EDGE = 0.25
-- Every Rex pane's window class starts with this.
local CLASS_PREFIX = "dev.rextile.b"
-- A leaf that no window has.
local NOWHERE = ""

local DIRECTION_NAME = { h = "horizontal", v = "vertical" }
-- For each side: the split direction it crosses, and the half the window grows from.
local SIDES = {
    l = { dir = "h", half = "after" },
    r = { dir = "h", half = "before" },
    u = { dir = "v", half = "after" },
    d = { dir = "v", half = "before" },
}

local first_load = rextile == nil
rextile = rextile or { trees = {}, boxes = {}, splits = {}, order = {}, ruled = {} }
-- What is known of each pane that Hyprland took out of its tab's layout.
rextile.lifted = {}
-- Where the pane being carried would go: the other panes leave a gap there.
rextile.gap = nil

local function emit(text)
    hl.dispatch(hl.dsp.event(EVENT .. text))
end

local function is_leaf(tree)
    return type(tree) == "string"
end

local function leaves(tree, out)
    out = out or {}
    if is_leaf(tree) then
        out[#out + 1] = tree
        return out
    end
    leaves(tree.before, out)
    leaves(tree.after, out)
    return out
end

local function contains(tree, class)
    for _, leaf in ipairs(leaves(tree)) do
        if leaf == class then return true end
    end
    return false
end

local function any_open(tree, targets)
    for _, leaf in ipairs(leaves(tree)) do
        if targets[leaf] then return true end
    end
    return false
end

-- Divide `box` among the open windows of `tree`. A side with no open window leaves its space to
-- the other. Records each window's box, and each split shown with the box it divides.
local function divide(ctx, tree, box, targets, out)
    if is_leaf(tree) then
        out.boxes[tree] = box
        return
    end

    local before, after = any_open(tree.before, targets), any_open(tree.after, targets)
    if not after then return divide(ctx, tree.before, box, targets, out) end
    if not before then return divide(ctx, tree.after, box, targets, out) end

    out.splits[tree] = box
    local first, second = "left", "right"
    if tree.dir == "v" then first, second = "top", "bottom" end
    divide(ctx, tree.before, ctx:split(box, first, tree.ratio), targets, out)
    divide(ctx, tree.after, ctx:split(box, second, 1 - tree.ratio), targets, out)
end

local function stack(column, i, n)
    return { x = column.x, y = column.y + column.h * (i - 1) / n, w = column.w, h = column.h / n }
end

-- Hyprland's own swap and move only reorder its list of windows. Two windows trading places in
-- it is a swap to make in Rex.
local function detect_swap(workspace, order, tree)
    local before = rextile.order[workspace]
    rextile.order[workspace] = order
    if not before or #before ~= #order then return end

    local moved = {}
    for i, class in ipairs(order) do
        if before[i] ~= class then moved[#moved + 1] = i end
    end
    if #moved ~= 2 then return end

    local a, b = order[moved[1]], order[moved[2]]
    if before[moved[1]] ~= b or before[moved[2]] ~= a then return end
    if not (contains(tree, a) and contains(tree, b)) then return end
    emit("swap " .. a .. " " .. b)
end

-- The line between two boxes is in the second only.
local function inside(box, point)
    return point.x >= box.x and point.x < box.x + box.w
        and point.y >= box.y and point.y < box.y + box.h
end

-- A pane left its tab's layout from under the cursor: the user may have picked it up, right here.
-- It has no focus yet.
local function note_lift(workspace, tree, targets)
    local cursor = hl.get_cursor_pos()
    for class, box in pairs(rextile.boxes[workspace] or {}) do
        if not targets[class] and contains(tree, class) and inside(box, cursor) then
            rextile.lifted[class] = { class = class, tree = tree, from = cursor }
        end
    end
end

-- The splits from the root down to `class`, each with the half the path takes.
local function path(tree, class)
    if is_leaf(tree) then
        if tree == class then return {} end
        return nil
    end
    for _, half in ipairs({ "before", "after" }) do
        local rest = path(tree[half], class)
        if rest then
            table.insert(rest, 1, { split = tree, half = half })
            return rest
        end
    end
    return nil
end

-- The split a pane dropped on `side` of another makes: its direction, and the pane's half.
local function split_at(side)
    return SIDES[side].dir, (side == "l" or side == "u") and "before" or "after"
end

-- Whether `class` has just `other` beside it, on the far side of `half`.
local function paired(tree, class, other, dir, half)
    local steps = path(tree, class)
    local last = steps[#steps]
    if not last or last.half ~= half or last.split.dir ~= dir then return false end
    return last.split[half == "before" and "after" or "before"] == other
end

-- `tree` with its leaves replaced by what `leaf` gives for them.
local function map(tree, leaf)
    if is_leaf(tree) then return leaf(tree) end
    return {
        dir = tree.dir,
        ratio = tree.ratio,
        before = map(tree.before, leaf),
        after = map(tree.after, leaf),
    }
end

-- `tree` as Rex would have it once the pane is dropped at `gap`.
local function with_gap(tree, gap)
    local class, on = gap.class, gap.on
    if not gap.side then
        -- Another tab's pane would leave this one: it stays until then.
        if not contains(tree, class) then return tree end
        return map(tree, function(leaf)
            if leaf == class then return on end
            return leaf == on and class or leaf
        end)
    end

    local dir, half = split_at(gap.side)
    if paired(tree, class, on, dir, half) then return tree end
    return map(tree, function(leaf)
        if leaf == class then return NOWHERE end
        if leaf ~= on then return leaf end
        local before, after = class, on
        if half == "after" then before, after = on, class end
        return { dir = dir, ratio = 0.5, before = before, after = after }
    end)
end

function rextile.recalculate(ctx)
    local targets, order, workspace = {}, {}, nil
    for _, target in ipairs(ctx.targets) do
        local window = target.window
        if window then
            targets[window.class] = target
            order[#order + 1] = window.class
            workspace = workspace or (window.workspace and window.workspace.name)
        end
    end

    local tree = workspace and rextile.trees[workspace]
    if tree then
        detect_swap(workspace, order, tree)
        note_lift(workspace, tree, targets)
    end
    for class, lifted in pairs(rextile.lifted) do
        if targets[class] then rextile.land(lifted) end
    end

    -- Windows outside the tree, such as one opened by hand, share a column on the right.
    local strays = {}
    for _, target in ipairs(ctx.targets) do
        local window = target.window
        if not (tree and window and contains(tree, window.class)) then
            strays[#strays + 1] = target
            if window then targets[window.class] = nil end
        end
    end

    local area = ctx.area
    if #strays > 0 then
        local share = #strays / #ctx.targets
        local column = ctx:split(ctx.area, "right", share)
        for i, target in ipairs(strays) do target:place(stack(column, i, #strays)) end
        area = ctx:split(ctx.area, "left", 1 - share)
    end
    if #strays == #ctx.targets then return end

    local out = { boxes = {}, splits = {} }
    divide(ctx, tree, area, targets, out)
    rextile.boxes[workspace] = out.boxes
    rextile.splits[workspace] = out.splits

    -- A drop counts by the boxes without the gap, so opening it doesn't move the goal.
    local gap = rextile.gap
    if gap and contains(tree, gap.on) then
        out = { boxes = {}, splits = {} }
        targets[gap.class] = true
        divide(ctx, with_gap(tree, gap), area, targets, out)
        out.boxes[gap.class] = nil
    end
    for class, box in pairs(out.boxes) do targets[class]:place(box) end
end

local function last_leaf(tree)
    local all = leaves(tree)
    return all[#all]
end

local function clamp_share(ratio)
    return math.max(MIN_SHARE, math.min(1 - MIN_SHARE, ratio))
end

local function report_ratio(split)
    emit(string.format("resize %s %s %s %.4f", DIRECTION_NAME[split.dir],
        last_leaf(split.before), leaves(split.after)[1], split.ratio))
end

-- Grow the window toward `side`: move the nearest border on that side.
local function resize(tree, class, side, amount)
    local want = SIDES[side]
    local steps = path(tree, class)
    for i = #steps, 1, -1 do
        local step = steps[i]
        local split = step.split
        if split.dir == want.dir and step.half == want.half then
            local delta = amount
            if want.half == "after" then delta = -amount end
            split.ratio = clamp_share(split.ratio + delta)
            report_ratio(split)
            return
        end
    end
end

-- The window next to `class` on `side`: the nearest one that faces it, then the one facing most
-- of it.
local function neighbour(workspace, class, side)
    local boxes = rextile.boxes[workspace] or {}
    local me = boxes[class]
    if not me then return nil end

    local best, best_gap, best_facing
    for other, box in pairs(boxes) do
        local gap, facing
        if side == "l" then gap = me.x - (box.x + box.w) end
        if side == "r" then gap = box.x - (me.x + me.w) end
        if side == "u" then gap = me.y - (box.y + box.h) end
        if side == "d" then gap = box.y - (me.y + me.h) end
        if side == "l" or side == "r" then
            facing = math.min(me.y + me.h, box.y + box.h) - math.max(me.y, box.y)
        else
            facing = math.min(me.x + me.w, box.x + box.w) - math.max(me.x, box.x)
        end
        local better = best == nil or gap < best_gap - TOUCH
            or (math.abs(gap - best_gap) <= TOUCH and (facing > best_facing
                or (facing == best_facing and other < best)))
        if other ~= class and gap > -TOUCH and facing > 0 and better then
            best, best_gap, best_facing = other, gap, facing
        end
    end
    return best
end

function rextile.layout_msg(ctx, msg)
    local verb, side, amount = msg:match("^(%a+)%s*(%a?)%s*([%d.]*)$")
    if verb == REFRESH then return true end

    local window = hl.get_active_window()
    local workspace = window and window.workspace and window.workspace.name
    local tree = workspace and rextile.trees[workspace]
    if not (tree and contains(tree, window.class)) then return true end
    if not SIDES[side] then return "rextile: expected resize, move or swap, then l, r, u or d" end

    if verb == "resize" then
        resize(tree, window.class, side, tonumber(amount) or 0.05)
        return true
    end

    local other = neighbour(workspace, window.class, side)
    if verb == "swap" then
        if other then emit("swap " .. window.class .. " " .. other) end
        return true
    end
    if verb == "move" then
        if not other then return true end
        local half = "before"
        if side == "l" or side == "u" then half = "after" end
        emit(string.format("move %s %s %s %s", window.class, other,
            DIRECTION_NAME[SIDES[side].dir], half))
        return true
    end
    return "rextile: unknown message " .. msg
end

-- Where the cursor sits along the split's direction, as a share of its box.
local function cursor_share(split, box)
    local cursor = hl.get_cursor_pos()
    if split.dir == "h" then return clamp_share((cursor.x - box.x) / box.w) end
    return clamp_share((cursor.y - box.y) / box.h)
end

-- Whether a floating window is under the cursor.
local function over_float(workspace, cursor)
    for _, window in ipairs(hl.get_windows()) do
        local home = window.workspace and window.workspace.name
        local box = { x = window.at.x, y = window.at.y, w = window.size.x, h = window.size.y }
        if window.floating and home == workspace and inside(box, cursor) then return true end
    end
    return false
end

-- Whether the user drags `window`: Hyprland floats it, focuses it and keeps it under the cursor.
local function dragged(window)
    local active = hl.get_active_window()
    if not (window.floating and active and active.class == window.class) then return false end
    local box = { x = window.at.x, y = window.at.y, w = window.size.x, h = window.size.y }
    return inside(box, hl.get_cursor_pos())
end

-- Where on `window` the cursor is.
local function grip(window)
    local cursor = hl.get_cursor_pos()
    return { x = cursor.x - window.at.x, y = cursor.y - window.at.y }
end

local function apart(a, b)
    return math.max(math.abs(a.x - b.x), math.abs(a.y - b.y))
end

-- Run rextile.drag_step until the timer is stopped.
local function follow_cursor()
    if rextile.timer then return rextile.timer:set_enabled(true) end
    rextile.timer = hl.timer(function() rextile.drag_step() end,
        { timeout = DRAG_INTERVAL_MS, type = "repeat" })
end

-- Hyprland floats a tiled pane while the user drags it. It tells so once it has gone through the
-- input that waits, so the cursor can be anywhere by then.
function rextile.state_changed(window, change)
    if not (change.float and dragged(window)) then return end
    local workspace = window.workspace and window.workspace.name
    local tree = workspace and rextile.trees[workspace]
    if not (tree and contains(tree, window.class)) then return end

    local lifted = rextile.lifted[window.class]
    if not lifted or lifted.landed then
        -- It was alone, and Hyprland lays out no empty workspace.
        lifted = { class = window.class, tree = tree }
        rextile.lifted[window.class] = lifted
    end
    lifted.grip = grip(window)
    follow_cursor()
    emit("hold " .. window.class)
end

-- Dragged over another monitor, a window goes to the workspace there.
function rextile.moved(window)
    if window.class:sub(1, #CLASS_PREFIX) ~= CLASS_PREFIX then return end
    emit(dragged(window) and "hold " .. window.class or "moved " .. window.address)
end

-- The tiled pane under the cursor on any monitor, other than `class`, its box and its workspace.
local function pane_under(cursor, class)
    for _, monitor in ipairs(hl.get_monitors()) do
        local shown = monitor.active_special_workspace
        local workspace = shown and rextile.trees[shown.name] and shown.name
        for other, box in pairs(workspace and rextile.boxes[workspace] or {}) do
            if other ~= class and inside(box, cursor) then return other, box, workspace end
        end
    end
    return nil
end

-- The side of `box` whose edge is near the cursor, if any.
local function edge_near(box, cursor)
    local across, down = (cursor.x - box.x) / box.w, (cursor.y - box.y) / box.h
    local depth = { l = across, r = 1 - across, u = down, d = 1 - down }
    local nearest = "l"
    for _, side in ipairs({ "r", "u", "d" }) do
        if depth[side] < depth[nearest] then nearest = side end
    end
    if depth[nearest] < EDGE then return nearest end
    return nil
end

-- The pane the lifted one would go to if dropped now, the side of it, if not in its place, and
-- the workspace.
local function aim(lifted)
    local cursor = hl.get_cursor_pos()
    if lifted.from and apart(cursor, lifted.from) < CLICK then return nil end
    local other, box, workspace = pane_under(cursor, lifted.class)
    if other then return other, edge_near(box, cursor), workspace end
    return nil
end

-- A lifted pane is tiled again: note what it was dropped on. The layout makes room for the pane
-- after this.
function rextile.land(lifted)
    if lifted.landed then return end
    lifted.landed = true
    rextile.gap = nil
    lifted.on, lifted.side = aim(lifted)
end

-- Tell Rex where the lifted pane goes, or the daemon that it stays where it was.
local function drop(lifted)
    local class, other = lifted.class, lifted.on
    if not other then return emit("drop " .. class) end
    if not lifted.side then return emit("swap " .. class .. " " .. other) end

    local dir, half = split_at(lifted.side)
    if paired(lifted.tree, class, other, dir, half) then return emit("drop " .. class) end
    emit(string.format("move %s %s %s %s", class, other, DIRECTION_NAME[dir], half))
end

-- Bound to a mouse button: start moving the border nearest the cursor, among those around the
-- tiled window under it. A floating one is for Hyprland's own drag.
function rextile.drag_start()
    rextile.lifted = {}
    local shown = hl.get_active_special_workspace()
    local workspace = shown and shown.name
    local tree = workspace and rextile.trees[workspace]
    if not tree then return end

    local cursor = hl.get_cursor_pos()
    if over_float(workspace, cursor) then return end

    local under
    for class, box in pairs(rextile.boxes[workspace] or {}) do
        if inside(box, cursor) then under = class end
    end
    if not under then return end

    local splits = rextile.splits[workspace]
    local best, best_box, best_distance
    for _, step in ipairs(path(tree, under)) do
        local box = splits[step.split]
        if box then
            local split = step.split
            local distance
            if split.dir == "h" then
                distance = math.abs(cursor.x - (box.x + box.w * split.ratio))
            else
                distance = math.abs(cursor.y - (box.y + box.h * split.ratio))
            end
            if best == nil or distance < best_distance then
                best, best_box, best_distance = split, box, distance
            end
        end
    end
    if not best then return end

    rextile.dragging = { split = best, box = best_box, from = best.ratio }
    follow_cursor()
end

-- Use this layout on `workspace`. Also lays out every monitor, after this call.
local function rule(workspace)
    hl.workspace_rule({ workspace = workspace, layout = "lua:" .. LAYOUT })
end

local function on_a_monitor(workspace)
    for _, monitor in ipairs(hl.get_monitors()) do
        local shown = monitor.active_special_workspace
        if shown and shown.name == workspace then return true end
    end
    return false
end

-- Lay `workspace` out again if it is on a monitor.
local function refresh(workspace)
    local shown = hl.get_active_special_workspace()
    if shown and shown.name == workspace then
        hl.dispatch(hl.dsp.layout(REFRESH))
    elseif rextile.trees[workspace] and on_a_monitor(workspace) then
        -- Layout messages reach the focused monitor only.
        rule(workspace)
    end
end

-- The lifted pane that the user carries.
local function carried()
    local window = hl.get_active_window()
    local lifted = window and window.floating and rextile.lifted[window.class]
    if not (lifted and lifted.grip) or lifted.landed then return nil end
    if apart(grip(window), lifted.grip) > SLIP then return nil end
    return lifted
end

local function open_gap(gap)
    local was = rextile.gap
    if was == gap then return end
    if was and gap and was.on == gap.on and was.side == gap.side then return end

    rextile.gap = gap
    if was then refresh(was.workspace) end
    if gap and not (was and was.workspace == gap.workspace) then refresh(gap.workspace) end
end

-- Whether Rex can move the pane to `workspace`: only within its session, which the name
-- `rex-<session>-<window>` tells.
local function in_reach(class, workspace)
    local session = "^(.*)-"
    for home, tree in pairs(rextile.trees) do
        if contains(tree, class) then return home:match(session) == workspace:match(session) end
    end
    return false
end

-- Open the gap where the carried pane would go.
local function carry_step()
    local lifted = carried()
    if not lifted then
        rextile.timer:set_enabled(false)
        return open_gap(nil)
    end

    local on, side, workspace = aim(lifted)
    if not on or not in_reach(lifted.class, workspace) then return open_gap(nil) end
    open_gap({ class = lifted.class, on = on, side = side, workspace = workspace })
end

function rextile.drag_step()
    local drag = rextile.dragging
    if not drag then return carry_step() end
    local ratio = cursor_share(drag.split, drag.box)
    if ratio == drag.split.ratio then return end
    drag.split.ratio = ratio
    hl.dispatch(hl.dsp.layout(REFRESH))
end

-- Bound to the button's release: tell Rex where the border ended up, or the window that
-- Hyprland's own drag moved. That one has the focus, and is tiled again by now if it was.
function rextile.drag_end()
    local drag = rextile.dragging
    rextile.dragging = nil
    if rextile.timer then rextile.timer:set_enabled(false) end
    open_gap(nil)
    if drag then
        if drag.split.ratio ~= drag.from then report_ratio(drag.split) end
        return
    end

    local window = hl.get_active_window()
    if not window then return end
    if window.floating then return emit("float " .. window.class) end

    local lifted = rextile.lifted[window.class]
    rextile.lifted = {}
    if not lifted then return end
    rextile.land(lifted)
    drop(lifted)
end

-- Give `workspace` its tree, or forget it with nil.
function rextile.set(workspace, tree)
    for class, lifted in pairs(rextile.lifted) do
        if lifted.tree == rextile.trees[workspace] then
            lifted.tree = tree
            if not (tree and contains(tree, class)) then rextile.lifted[class] = nil end
        end
    end
    rextile.trees[workspace] = tree
    if tree and not rextile.ruled[workspace] then
        -- A refresh now would reach the old layout.
        rule(workspace)
        rextile.ruled[workspace] = true
        return
    end

    refresh(workspace)
end

-- Registered once per Lua state; loading again replaces the functions it calls.
if first_load then
    hl.layout.register(LAYOUT, {
        recalculate = function(ctx) return rextile.recalculate(ctx) end,
        layout_msg = function(ctx, msg) return rextile.layout_msg(ctx, msg) end,
    })
end
if not rextile.listening then
    rextile.listening = true
    hl.on("window.update_state", function(window, change) rextile.state_changed(window, change) end)
    hl.on("window.move_to_workspace", function(window) rextile.moved(window) end)
end
