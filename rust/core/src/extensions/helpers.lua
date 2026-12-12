-- Keep the host functions private. In particular, the native error function
-- can otherwise turn a table or a function into a raw address in diagnostics.
local fail, scalar, parse = error, tostring, tonumber
local type_of, subtype, select = type, math.type, select

function error(value, level)
    if level == nil then level = 1 end
    if subtype(level) ~= "integer" or level < 0 or level > 256 then
        fail("invalid error level", 2)
    end
    fail(scalar(value), level == 0 and 0 or level + 1)
end

function assert(value, ...)
    if value then return value, ... end
    local message = ...
    if message == nil then message = "assertion failed!" end
    fail(scalar(message), 2)
end

function tonumber(value, base)
    if type_of(value) == "string" and #value > 16384 then
        fail("tonumber input exceeds 16 KiB", 2)
    end
    return parse(value, base)
end

-- Small helpers execute under the user's instruction budget. Local bindings
-- keep their own checks intact if the script shadows a global symbol.
local assert = assert
local function count(list)
    local n = #list
    assert(n <= 4096, "table helper limit (4096 items)")
    return n
end

table = {}
function table.pack(...)
    return {n = select("#", ...), ...}
end

function table.concat(list, separator, first, last)
    local n = count(list)
    first, last = first or 1, last or n
    assert(first >= 1 and last <= n, "table range")
    separator = separator or ""
    local result = ""
    for i = first, last do
        if i > first then result = result .. separator end
        result = result .. list[i]
        assert(#result <= 16384, "table.concat size")
    end
    return result
end

function table.insert(list, ...)
    local n = count(list)
    local at, value = ...
    if select("#", ...) == 1 then at, value = n+1, at end
    assert(subtype(at)=="integer" and at>=1 and at<=n+1, "table index")
    for i = n, at, -1 do list[i+1] = list[i] end
    list[at] = value
end

function table.remove(list, at)
    local n = count(list)
    at = at or n
    if n == 0 then return nil end
    assert(subtype(at)=="integer" and at>=1 and at<=n, "table index")
    local value = list[at]
    for i = at, n-1 do list[i] = list[i+1] end
    list[n] = nil
    return value
end
