-- Only for a disposable LuaLaTeX process. Return every input line intact,
-- including to handlers installed later by packages such as LuaTeX-ja.
texconfig.shell_escape = "f"
local target = assert(os.getenv("LOWERLEAF_MAIN"))
local line = assert(tonumber(os.getenv("LOWERLEAF_LINE")))
local function pause(s)
    if target and tex.inputlineno == line then
        local name = (status.filename or ""):gsub("\\", "/"):gsub("^%./", "")
        if name == target then
            kpse.record_input_file("lowerleaf-body.tmp")
            local nextfile = assert(io.stdin:read("*l"))
            local number, path = nextfile:match("^(%d+) (.+)$")
            target = path
            line = tonumber(number)
        end
    end
    return s
end

callback.register("process_input_buffer", function(s)
    if luatexbase and luatexbase.add_to_callback then
        luatexbase.add_to_callback("process_input_buffer", pause, "lowerleaf.input")
    end
    return pause(s)
end)
