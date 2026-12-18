---@type ScopedRenameEdits
local rename = hedit.import("scoped-rename-edits.lua")

---@param ctx HeditScopedContext
---@return HeditScopedProposal
return function(ctx)
  local from, to = ctx.arguments.from, ctx.arguments.to
  assert(type(from) == "string" and type(to) == "string")
  assert(rename.is_identifier(from) and rename.is_identifier(to) and from ~= to)
  local scope = assert(ctx.broker.scope)
  if ctx.broker.step == 0 then
    return {intent = {search = {scope = scope, query = from}}}
  end
  local reply = assert(ctx.broker.response)
  assert(not reply.failed)
  if ctx.broker.step == 1 then
    local searched = assert(reply.searched)
    assert(not searched.truncated)
    local paths, seen = {}, {}
    for _, match in ipairs(searched.matches) do
      if not seen[match.relative] then
        paths[#paths + 1], seen[match.relative] = match.relative, true
      end
    end
    assert(#paths <= 32)
    if #paths == 0 then return {intent = {finish = {}}} end
    return {intent = {open_many = {scope = scope, paths = paths}}}
  end
  if ctx.broker.step == 2 then
    local opened = assert(reply.opened_many)
    ---@type HeditWorkspaceChange[]
    local changes = {}
    for _, file in ipairs(opened.files) do
      local edits = rename.plan(file.text, from, to)
      assert(#edits <= 64)
      if #edits > 0 then
        changes[#changes + 1] = {resource = file.resource.resource,
          version = file.resource.version, edits = edits}
      end
    end
    if #changes == 0 then return {intent = {finish = {}}} end
    return {intent = {review_edits = {scope = scope, changes = changes}}}
  end
  assert(reply.edited)
  return {intent = {finish = {}}}
end
