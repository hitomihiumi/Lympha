-- Lympha example mod
-- Р—Р°РіСЂСѓР¶Р°РµС‚СЃСЏ РґРІРёР¶РєРѕРј РїСЂРё СЃС‚Р°СЂС‚Рµ; РїСЂР°РІРєРё РїРѕРґС…РІР°С‚С‹РІР°СЋС‚СЃСЏ РЅР° Р»РµС‚Сѓ (~1 c).

lympha.log("example mod loaded")

-- РќРѕРІС‹Р№ Р±Р»РѕРє РёР· РјРѕРґР°: С‚РµРєСЃС‚СѓСЂР° РїРµСЂРµРёСЃРїРѕР»СЊР·СѓРµС‚ Р°С‚Р»Р°СЃ (СЃРІРѕРё С‚РµРєСЃС‚СѓСЂС‹ вЂ” M4).
-- Р§С‚РѕР±С‹ Р±Р»РѕРє РїРѕСЏРІРёР»СЃСЏ РІ РјРёСЂРµ, РїРѕСЃР»Рµ РїСЂР°РІРєРё register_block РЅСѓР¶РµРЅ РїРµСЂРµР·Р°РїСѓСЃРє.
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

-- РџСЂРё СЂР°Р·СЂСѓС€РµРЅРёРё Р»СЋР±РѕРіРѕ РїРѕРІРµСЂС…РЅРѕСЃС‚РЅРѕРіРѕ Р±Р»РѕРєР° СЃРІРµСЂС…Сѓ РїРѕСЏРІР»СЏРµС‚СЃСЏ РїРѕРґР°СЂРѕРє.
for _, name in ipairs({ "grass", "snow", "sand", "dirt", "stone" }) do
    lympha.register_block {
        name = name,
        on_break = function(pos)
            lympha.set_block({ x = pos.x, y = pos.y + 1, z = pos.z }, "snow")
            lympha.log("the " .. name .. " left a snow gift")
        end,
    }
end

-- РџСѓР»СЊСЃ РєР°Р¶РґС‹Рµ 5 СЃРµРєСѓРЅРґ.
lympha.on_tick(function(tick)
    if tick % 100 == 0 then
        lympha.log("example mod alive, tick " .. tick)
    end
end)