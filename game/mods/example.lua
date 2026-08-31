lympha.log("example mod loaded")

lympha.register_block {
    name = "glow_brick",
    tile = "sand",
    solid = true,
    opaque = true,
    emissive = 1.0,
    on_place = function(pos)
        lympha.log("glow_brick placed at " .. pos.x .. ", " .. pos.y .. ", " .. pos.z)
    end,
}

for _, name in ipairs({ "grass", "snow", "sand", "dirt", "stone" }) do
    lympha.register_block {
        name = name,
        on_break = function(pos)
            lympha.log("broke " .. name)
            
        end,
    }
end

lympha.on_tick(function(tick)
    if tick % 100 == 0 then
        lympha.log("example mod alive, tick " .. tick)
    end
end)