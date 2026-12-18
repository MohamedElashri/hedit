---@class ScopedRenameEdits
local M = {}

---@param value string
---@return boolean
function M.is_identifier(value)
  return #value <= 48 and value:match("^[A-Za-z_][A-Za-z_0-9]*$") ~= nil
end

local function word(byte)
  return byte and (byte >= 128 or byte == 95 or byte >= 48 and byte <= 57
    or byte >= 65 and byte <= 90 or byte >= 97 and byte <= 122)
end

---@param text string
---@param from string Nonempty identifier.
---@param to string
---@return HeditEdit[]
function M.plan(text, from, to)
  local edits, offset = {}, 1
  while true do
    local start, finish = text:find(from, offset, true)
    if not start then break end
    if not word(text:byte(start - 1)) and not word(text:byte(finish + 1)) then
      edits[#edits + 1] = {start = start - 1, finish = finish, text = to}
    end
    offset = finish + 1
  end
  return edits
end

return M
