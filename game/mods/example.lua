-- A tour of the mod API. Everything below is live: edit this file while the
-- game is running and the server reloads it (new blocks still need a restart,
-- because block ids are fixed when the world loads).

lympha.log(lympha.mod_name .. " loading against engine " .. lympha.version)

-- The simplest block: one texture on every face. `category` picks the
-- inventory tab; anything unnamed (or unrecognised) lands under "Mods".
lympha.register_block {
    name = "glow_brick",
    tile = "bricks",
    light = 1.0,
    category = "light",
}

-- Faces can be named individually. Anything left out falls back to something
-- more general: a missing "bottom" uses "top", a missing side uses "all".
lympha.register_block {
    name = "mossy_pillar",
    tiles = {
        top = "log_top",
        bottom = "log_top",
        side = "mossy_cobblestone",
    },
    category = "stone",
}

-- Shaped blocks. "slab" and "cross" are shorthands; "boxes" is the general form
-- and takes any number of boxes in block-local coordinates, 0..1 on each axis.
lympha.register_block {
    name = "iron_grate",
    tile = "iron_ore",
    model = "boxes",
    solid = true,
    boxes = {
        { from = { 0.0, 0.0, 0.44 }, to = { 1.0, 1.0, 0.56 } },
    },
}

-- A lamp post: a thin stem with a glowing head, built from two boxes with
-- different textures.
lympha.register_block {
    name = "lamp_post",
    tile = "basalt",
    model = "boxes",
    light = 0.9,
    boxes = {
        { from = { 0.42, 0.0, 0.42 }, to = { 0.58, 0.75, 0.58 }, tile = "basalt" },
        { from = { 0.28, 0.75, 0.28 }, to = { 0.72, 1.0, 0.72 }, tile = "glowstone" },
    },
}

-- Handlers can be attached to any block, including ones the engine ships.
-- Breaking grass leaves the dirt behind rather than a hole.
lympha.on_break("grass", function(pos)
    lympha.set_block(pos, "dirt")
end)

-- Placing a torch on sand scorches it into glass, just to show that a handler
-- can read the world around the event.
lympha.on_place("torch", function(pos)
    local below = lympha.vec(pos.x, pos.y - 1, pos.z)
    if lympha.get_block(below) == "sand" then
        lympha.set_block(below, "glass")
    end
end)

-- Timers instead of counting ticks by hand.
lympha.every(200, function(tick)
    lympha.log("still here at tick " .. tick)
end)

lympha.after(20, function()
    lympha.log("world is up; " .. #lympha.tiles() .. " textures available to mods")
end)
