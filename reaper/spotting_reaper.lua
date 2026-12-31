-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
--
-- The REAPER side of the spotting scripts: every call to REAPER's own interface is here, and no decision is
-- (WardBeckSystems/WBSps.ca-Site-building-tools#156). The decisions are in spotting_logic.lua.
--
-- It needs no extension of REAPER. ReaScript has no network calls, so the program curl asks the Tap. It only sends GET:
-- nothing here changes the Tap or writes to a recording.

local folder = debug.getinfo(1, "S").source:match("^@(.*[/\\])") or ""
local logic = dofile(folder .. "spotting_logic.lua")

local spotting = {}

local TITLE = "Ward-Beck Audio Tap"
-- The names of what a take keeps in the project file. A project that was saved with them needs them: do not rename.
local IDENTIFIER_KEY = "P_EXT:WBS_ASSET_UUID"
local CHECKSUM_KEY = "P_EXT:WBS_ASSET_SHA256"
-- Where REAPER gives the UUID (Universally Unique Identifier) and the time reference of a WAVE file and of a FLAC (Free
-- Lossless Audio Codec) copy.
local IDENTIFIER_FIELDS = { "IXML:FILE_UID", "VORBIS:FILE_UID" }
local TIME_FIELDS = { "BWF:TimeReference", "VORBIS:TIME_REFERENCE" }
-- Milliseconds. A little longer than curl waits by itself.
local COMMAND_WAIT = 65000
-- The action "Peaks: Build any missing peaks".
local BUILD_PEAKS = 40047
local CURRENT_PROJECT = 0

local function tell(text)
  reaper.ShowMessageBox(text, TITLE, 0)
end

-- Without this, REAPER adds an undo step for a script that changed nothing.
local function add_no_undo_step()
  reaper.defer(function() end)
end

local function is_windows()
  return reaper.GetOS():match("^Win") ~= nil
end

---------------------------------------------------------------------------------------------------------------------
-- The Tap
---------------------------------------------------------------------------------------------------------------------

-- Runs a command and gives its output. REAPER's own call opens no window; the one of Lua is there when it fails.
local function run(command)
  local answer = reaper.ExecProcess(command, COMMAND_WAIT)
  local output = answer and answer:match("^[^\n]*\n(.*)$")
  if logic.read_output(output) then return output end
  local pipe = io.popen(command, "r")
  if not pipe then return nil end
  output = pipe:read("a")
  pipe:close()
  return output
end

-- Gives the decoded answer of the Tap for `path`; or nil and what to tell the user.
local function ask_tap(path)
  local port = logic.tap_port(os.getenv("WBS_PORT"))
  local status, body = logic.read_output(run(logic.read_command(port, path)))
  return logic.read_answer(status, body, port)
end

-- Gives where the recording is now; or nil and what to tell the user.
local function find_asset(identifier)
  local answer, reason = ask_tap(logic.asset_path(identifier))
  if not answer then return nil, reason end
  return logic.read_asset(answer, identifier)
end

---------------------------------------------------------------------------------------------------------------------
-- Files and takes
---------------------------------------------------------------------------------------------------------------------

local function can_open(path)
  local file = io.open(path, "rb")
  if not file then return false end
  -- A folder opens too, on Linux; it cannot be read.
  local first = file:read(1)
  file:close()
  return first ~= nil
end

-- Opens a file as a source of REAPER. nil: REAPER finds no audio in it.
local function open_source(path)
  local source = reaper.PCM_Source_CreateFromFile(path)
  if not source then return nil end
  local length = reaper.GetMediaSourceLength(source)
  if length > 0 then return source, length end
  reaper.PCM_Source_Destroy(source)
  return nil
end

-- Gives the first of `fields` that the file of a source has. nil: none.
local function metadata(source, fields)
  for _, field in ipairs(fields) do
    local found, text = reaper.GetMediaFileMetadata(source, field)
    if found ~= 0 and text ~= "" then return text end
  end
  return nil
end

local function keep(take, identifier, checksum)
  reaper.GetSetMediaItemTakeInfo_String(take, IDENTIFIER_KEY, identifier, true)
  reaper.GetSetMediaItemTakeInfo_String(take, CHECKSUM_KEY, checksum or "", true)
end

local function kept_text(take, key)
  local found, text = reaper.GetSetMediaItemTakeInfo_String(take, key, "", false)
  return found and text ~= "" and text or nil
end

local function file_name(path)
  return path:match("[^/\\]+$") or path
end

---------------------------------------------------------------------------------------------------------------------
-- Insert
---------------------------------------------------------------------------------------------------------------------

-- Gives the first selected track; with none, a new last track with a channel for each one of the source.
local function track_for(source)
  local track = reaper.GetSelectedTrack(CURRENT_PROJECT, 0)
  if track then return track end
  local count = reaper.CountTracks(CURRENT_PROJECT)
  reaper.InsertTrackAtIndex(count, true)
  track = reaper.GetTrack(CURRENT_PROJECT, count)
  local channels = reaper.GetMediaSourceNumChannels(source)
  reaper.SetMediaTrackInfo_Value(track, "I_NCHAN", math.max(2, channels + channels % 2))
  return track
end

local function add_item(track, source, length, position, file, identifier)
  local item = reaper.AddMediaItemToTrack(track)
  local take = reaper.AddTakeToMediaItem(item)
  reaper.SetMediaItemTake_Source(take, source)
  reaper.SetMediaItemInfo_Value(item, "D_POSITION", position)
  reaper.SetMediaItemInfo_Value(item, "D_LENGTH", length)
  reaper.GetSetMediaItemTakeInfo_String(take, "P_NAME", file_name(file.path), true)
  keep(take, identifier, file.checksum)
  return item
end

-- Gives the position for a source; or nil and what to tell the user.
local function position_for(source, placement)
  if placement == "cursor" then return reaper.GetCursorPosition() end
  return logic.original_position(metadata(source, TIME_FIELDS), reaper.GetMediaSourceSampleRate(source),
    reaper.GetProjectTimeOffset(CURRENT_PROJECT, false))
end

-- Inserts the recording `identifier` at the "cursor" or at its "original" time. Gives the item; or nil and what to tell.
function spotting.insert_recording(identifier, placement)
  local asset, asset_reason = find_asset(identifier)
  if not asset then return nil, asset_reason end
  local file, file_reason = logic.choose_to_insert(asset, can_open)
  if not file then return nil, file_reason end
  local source, length = open_source(file.path)
  if not source then return nil, "REAPER cannot read the audio of:\n" .. file.path end
  local position, position_reason = position_for(source, placement)
  if not position then
    reaper.PCM_Source_Destroy(source)
    return nil, position_reason
  end

  -- All that can fail is done: from here the project changes, in one step of undo.
  reaper.Undo_BeginBlock2(CURRENT_PROJECT)
  local track = track_for(source)
  local item = add_item(track, source, length, position, file, identifier)
  reaper.Undo_EndBlock2(CURRENT_PROJECT, "Insert a recording of the Audio Tap", -1)
  reaper.UpdateArrange()
  reaper.Main_OnCommand(BUILD_PEAKS, 0)
  return item
end

-- Asks which recording and where, and inserts it. Gives the item; or nil and what to tell: nothing when the user stops.
local function ask_and_insert()
  -- Only a help for the user: without an answer the field is empty.
  local machine = ask_tap("/api/sprockets")
  local newest = machine and logic.newest_identifier(machine) or ""
  local accepted, answers = reaper.GetUserInputs("Insert a recording", 2,
    "UUID of the recording,Place at: cursor or original,extrawidth=220", newest .. ",cursor")
  if not accepted then return nil end
  local identifier_text, placement_text = answers:match("^([^,]*),(.*)$")
  local identifier, placement = logic.normal_identifier(identifier_text), logic.read_placement(placement_text)
  if not identifier then return nil, "This is not the UUID (Universally Unique Identifier) of a recording." end
  if not placement then return nil, "Type cursor or original for the place." end
  return spotting.insert_recording(identifier, placement)
end

function spotting.insert_with_questions()
  local item, reason = ask_and_insert()
  if item then return end
  add_no_undo_step()
  if reason then tell(reason) end
end

---------------------------------------------------------------------------------------------------------------------
-- Resolve
---------------------------------------------------------------------------------------------------------------------

-- Gives the source with the file: a section or a reversed source has it inside. The second value tells that it was inside.
local function file_source(source)
  local parent = reaper.GetMediaSourceParent(source)
  if not parent then return source, false end
  return (file_source(parent)), true
end

-- Gives what is known of a take: {take, path, identifier, checksum, named_by_file, is_section}. nil: no audio file.
local function describe(take)
  local source = reaper.GetMediaItemTake_Source(take)
  if not source or reaper.TakeIsMIDI(take) then return nil end
  local inner, is_section = file_source(source)
  local identifier = logic.normal_identifier(kept_text(take, IDENTIFIER_KEY))
  local known = { take = take, path = reaper.GetMediaSourceFileName(inner), is_section = is_section, identifier = identifier }
  if identifier then
    known.checksum = kept_text(take, CHECKSUM_KEY)
  else
    -- A file that was dragged in: the UUID is in the file itself.
    known.identifier = logic.normal_identifier(metadata(inner, IDENTIFIER_FIELDS))
    known.named_by_file = known.identifier ~= nil
  end
  return known
end

-- Lets a take play the file at `path`. Gives whether it does. The position, the length and the edits stay.
local function relink(take, path)
  local source = open_source(path)
  if not source then return false end
  local old_source = reaper.GetMediaItemTake_Source(take)
  if not reaper.SetMediaItemTake_Source(take, source) then
    reaper.PCM_Source_Destroy(source)
    return false
  end
  reaper.PCM_Source_Destroy(old_source)
  return true
end

local RESULTS = {
  ["not found"] = "NOT FOUND in the folders of the Audio Tap; nothing changed",
  ["different"] = "NO FILE has the audio that was inserted; nothing changed",
  ["unfinished"] = "the recording is not finished: it is still recorded, or it was cut short; nothing changed",
  ["closed"] = "this computer cannot open the file; nothing changed",
  ["outside"] = "the take plays a copy that the Audio Tap does not search; nothing changed",
}

-- Gives the text and the change for a take whose recording is now in `file`.
local function plan_move(known, file)
  if known.is_section then
    return "moved, NOT changed (the take is reversed or a section; choose the file by hand)\n  now: " .. file.path
  end
  return "moved: the take now plays\n  " .. file.path, function()
    if relink(known.take, file.path) then return nil end
    return "moved, but REAPER cannot read it; nothing changed\n  now: " .. file.path
  end
end

-- Decides about one take. Gives a text; and, when the project must change, a function that changes it. That function
-- gives another text when it fails.
local function plan_take(known, asset)
  local outcome, file = logic.choose_to_resolve(asset, known, can_open, is_windows())
  if outcome == "moved" then return plan_move(known, file) end
  if outcome == "in place" and not known.named_by_file then return "in place\n  " .. file.path end
  if outcome == "in place" or (outcome == "outside" and known.named_by_file) then
    return outcome .. ": the UUID of the file is now kept in the take\n  " .. known.path, function()
      keep(known.take, known.identifier, file and file.checksum)
    end
  end
  return RESULTS[outcome] .. "\n  the take plays: " .. known.path
end

local function selected_takes()
  local takes = {}
  for item_index = 0, reaper.CountSelectedMediaItems(CURRENT_PROJECT) - 1 do
    local item = reaper.GetSelectedMediaItem(CURRENT_PROJECT, item_index)
    for take_index = 0, reaper.CountTakes(item) - 1 do
      -- An empty take lane gives nil.
      local take = reaper.GetTake(item, take_index)
      local known = take and describe(take)
      if known then takes[#takes + 1] = known end
    end
  end
  return takes
end

-- Asks the Tap once for each recording of `takes`. Gives a table with, for each UUID, {asset, reason}.
local function find_assets(takes)
  local answers = {}
  for _, known in ipairs(takes) do
    if known.identifier and not answers[known.identifier] then
      local asset, reason = find_asset(known.identifier)
      answers[known.identifier] = { asset = asset, reason = reason }
    end
  end
  return answers
end

-- Decides about every take, before anything changes. Gives rows of {name, text, change}.
local function plan_all(takes)
  local answers, rows = find_assets(takes), {}
  for _, known in ipairs(takes) do
    local row = { name = known.identifier or file_name(known.path) }
    local answer = answers[row.name]
    if not known.identifier then
      row.text = "no UUID in the take or in its file"
    elseif not answer.asset then
      row.text = answer.reason
    else
      row.text, row.change = plan_take(known, answer.asset)
    end
    rows[#rows + 1] = row
  end
  return rows
end

local function has_change(rows)
  for _, row in ipairs(rows) do
    if row.change then return true end
  end
  return false
end

-- Resolves every take of the selected items. Gives a text for each take.
function spotting.resolve_selected()
  local rows, lines = plan_all(selected_takes()), {}
  local changes = has_change(rows)
  if changes then reaper.Undo_BeginBlock2(CURRENT_PROJECT) end
  for _, row in ipairs(rows) do
    local text = row.change and row.change() or row.text
    lines[#lines + 1] = row.name .. ": " .. text
  end
  if not changes then
    add_no_undo_step()
    return lines
  end
  reaper.Undo_EndBlock2(CURRENT_PROJECT, "Resolve recordings of the Audio Tap", -1)
  reaper.UpdateArrange()
  reaper.Main_OnCommand(BUILD_PEAKS, 0)
  return lines
end

-- Resolves the selected items and shows the result.
function spotting.resolve_and_tell()
  local lines = spotting.resolve_selected()
  if #lines == 0 then return tell("Select the items first. Only items with an audio file count.") end
  tell(table.concat(lines, "\n\n"))
end

return spotting
