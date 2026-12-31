-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
--
-- Tests the spotting scripts with a stand-in for the `reaper` table. Start it with run.py, which makes the recordings and
-- the stand-in for the Tap (WardBeckSystems/WBSps.ca-Site-building-tools#156).
--
-- The stand-in shows that the scripts do what they mean to do with REAPER. It cannot show that REAPER does its part.

local scripts, bin, project = os.getenv("TEST_SCRIPTS"), os.getenv("TEST_BIN"), os.getenv("TEST_PROJECT")
local TAKE, UNFINISHED, TWO_AUDIOS, NOWHERE = os.getenv("TAKE"), os.getenv("UNFINISHED"), os.getenv("TWO_AUDIOS"), os.getenv("NOWHERE")
local logic = dofile(scripts .. "/spotting_logic.lua")
local check_count = 0

local function check(value, what)
  check_count = check_count + 1
  if not value then error("FAILED: " .. what, 2) end
end

local function same(value, expected, what)
  check(value == expected, string.format("%s: %s, expected %s", what, tostring(value), tostring(expected)))
end

local function has(text, part, what)
  check(type(text) == "string" and text:find(part, 1, true), string.format("%s: %s, expected to have %s", what, tostring(text), part))
end

---------------------------------------------------------------------------------------------------------------------
-- The decisions alone
---------------------------------------------------------------------------------------------------------------------

local value = logic.decode_json(' {"a": [1, -2.5e1, true, false, null, {}, []], "b": "\\u00e9 \\ud83c\\udfa4 \\"\\\\\\/\\n", "c": {"d": ""}} ')
same(#value.a, 7, "the length of a list with a null")
same(value.a[2], -25.0, "a number with an exponent")
same(value.a[3], true, "true")
same(value.a[4], false, "false")
same(value.a[5], logic.null, "null")
same(value.b, 'é 🎤 "\\/\n', "a text with escapes")
same(value.c.d, "", "an empty text")
same(logic.decode_json('"\\ud83c"'), "\u{FFFD}", "half of a pair")
for _, wrong in ipairs({ "", "{", "[1,", '{"a" 1}', '"abc', '"\\x"', '"\\u12"', "[1] 2", "{a:1}", "nothing", "-", string.rep("[", 100000) }) do
  local result, reason = logic.decode_json(wrong)
  check(result == nil and type(reason) == "string", "wrong JSON is refused: " .. wrong:sub(1, 20))
end

local plain = "0193f5a0-1c2b-7def-8123-456789abcdef"
for _, form in ipairs({ plain, plain:upper(), "  " .. plain .. "\n", "{" .. plain .. "}", "urn:uuid:" .. plain }) do
  same(logic.normal_identifier(form), plain, "a form of a UUID")
end
for _, wrong in ipairs({ "", "take.wav", plain .. "0", plain .. '"; echo', plain:gsub("-", ""), "$(id)" .. plain, 5 }) do
  same(logic.normal_identifier(wrong), nil, "not a UUID")
end

same(logic.tap_port(nil), 8467, "the usual port")
same(logic.tap_port("18467"), 18467, "the port of WBS_PORT")
same(logic.tap_port("1; echo"), 8467, "a wrong port")

same(logic.read_output('{"a":1}\n200'), 200, "the status")
same(select(2, logic.read_output('line\nline\n200\r\n')), "line\nline", "the body")
same(logic.read_output(""), nil, "curl did not run")
same(logic.read_output(nil), nil, "no output")
has(select(2, logic.read_answer(nil, nil, 1)), "curl", "no curl")
has(select(2, logic.read_answer(0, "", 18467)), "18467", "no Tap")
has(select(2, logic.read_answer(404, "", 1)), "too old", "an old Tap")
has(select(2, logic.read_answer(500, "", 1)), "500", "an error of the Tap")
has(select(2, logic.read_answer(200, "<html>", 1)), "cannot be read", "a page in place of JSON")
has(select(2, logic.read_answer(200, "null", 1)), "cannot be read", "a null in place of an object")
has(select(2, logic.read_asset({ uuid = NOWHERE, files = {} }, TAKE)), "something else", "the answer to another question")

same(logic.read_placement("Original"), "original", "a placement")
same(logic.read_placement(" c "), "cursor", "a short placement")
same(logic.read_placement(""), nil, "no placement")
same(logic.read_placement("curtain"), nil, "a wrong placement")

same(logic.original_position("48000", 48000, 0), 1.0, "one second after midnight")
same(logic.original_position(tostring(36000 * 96000), 96000, 35990), 10.0, "a project that starts at a time")
same(logic.original_position("0", 48000, 0), 0.0, "midnight is a time")
has(select(2, logic.original_position("48000", 48000, 3600)), "00:00:01.000 UTC, before the start of the project (01:00:00.000)", "before the project")
for _, wrong in ipairs({ "", "text", "-1", "1.5" }) do
  has(select(2, logic.original_position(wrong, 48000, 0)), "does not say", "no time in the file")
end
has(select(2, logic.original_position(nil, 48000, 0)), "does not say", "no time field")
has(select(2, logic.original_position("1", 0, 0)), "does not say", "no sample rate")
same(logic.clock_text(3599.9996), "01:00:00.000", "a rounded clock")

-- The paths of Windows: other separators and other capitals are the same file.
local function always() return true end
local windows_asset = { files = { { path = "D:\\Bin\\Take.wav", checksum = "x" } }, searched = { "D:\\Bin" } }
same(logic.choose_to_resolve(windows_asset, { path = "d:/bin/take.wav", checksum = "x" }, always, true), "in place", "one file on Windows")
same(logic.choose_to_resolve(windows_asset, { path = "d:/bin/old.wav", checksum = "x" }, always, true), "moved", "inside a folder on Windows")
same(logic.choose_to_resolve(windows_asset, { path = "D:\\Bin 2\\old.wav", checksum = "x" }, always, true), "outside", "a folder with a longer name")
same(logic.choose_to_resolve(windows_asset, { path = "D:\\Bin\\Take.wav", checksum = "y" }, always, true), "different", "other audio")
local function never() return false end
same(logic.choose_to_resolve(windows_asset, { path = "D:\\old.wav", checksum = "x" }, never, true), "closed", "a file that does not open")
has(select(2, logic.choose_to_insert(windows_asset, never)), "cannot open", "a file to insert that does not open")

---------------------------------------------------------------------------------------------------------------------
-- The stand-in for REAPER
---------------------------------------------------------------------------------------------------------------------

-- Reads from a file what REAPER would: the length, the sample rate, the time reference and the UUID (Universally Unique Identifier).
local function read_wave(path)
  local file = io.open(path, "rb")
  local content = file and file:read("a") or ""
  if file then file:close() end
  local wave, position = { path = path, length = 0, channels = 1 }, 13
  while position + 8 <= #content do
    local name, size = string.unpack("<c4I4", content, position)
    local start = position + 8
    if name == "fmt " then wave.channels, wave.rate = string.unpack("<I2I4", content, start + 2) end
    if name == "bext" then wave["BWF:TimeReference"] = tostring(string.unpack("<I8", content, start + 338)) end
    if name == "iXML" then wave["IXML:FILE_UID"] = content:sub(start, start + size - 1):match("<FILE_UID>(.-)</FILE_UID>") end
    if name == "data" then wave.length = size / 2 / wave.channels / wave.rate end
    position = start + size + size % 2
  end
  return wave
end

local world

local function new_world()
  world = { tracks = {}, selected = {}, messages = {}, undo = {}, blocks = 0, cursor = 7.25, project_start = 0, process_call_works = true, commands = {} }
end

local function pipe_output(command)
  local pipe = io.popen(command, "r")
  local output = pipe:read("a")
  pipe:close()
  return output
end

reaper = {
  GetOS = function() return "Other" end,
  ShowMessageBox = function(text) world.messages[#world.messages + 1] = text return 1 end,
  ExecProcess = function(command)
    world.commands[#world.commands + 1] = command
    if not world.process_call_works then return nil end
    return "0\n" .. pipe_output(command)
  end,
  defer = function() world.no_undo_step = true end,
  GetUserInputs = function(_, _, _, first_values)
    world.first_values = first_values
    if not world.typed then return false, first_values end
    return true, world.typed
  end,
  PCM_Source_CreateFromFile = function(path) return read_wave(path) end,
  PCM_Source_Destroy = function(source)
    check(not source.destroyed, "a source is destroyed once")
    source.destroyed = true
  end,
  GetMediaSourceLength = function(source) return source.length, false end,
  GetMediaSourceSampleRate = function(source) return source.rate end,
  GetMediaSourceNumChannels = function(source) return source.channels end,
  GetMediaSourceFileName = function(source) return source.path or "" end,
  GetMediaSourceParent = function(source) return source.parent end,
  GetMediaFileMetadata = function(source, field)
    if source[field] then return 1, source[field] end
    return 0, ""
  end,
  GetCursorPosition = function() return world.cursor end,
  GetProjectTimeOffset = function() return world.project_start end,
  GetSelectedTrack = function() return world.selected_track end,
  CountTracks = function() return #world.tracks end,
  InsertTrackAtIndex = function(index) table.insert(world.tracks, index + 1, { items = {} }) end,
  GetTrack = function(_, index) return world.tracks[index + 1] end,
  SetMediaTrackInfo_Value = function(track, name, number) track[name] = number return true end,
  AddMediaItemToTrack = function(track)
    check(world.blocks == 1, "the project changes inside an undo block")
    local item = { takes = {} }
    track.items[#track.items + 1] = item
    return item
  end,
  AddTakeToMediaItem = function(item)
    local take = { texts = {} }
    item.takes[#item.takes + 1] = take
    return take
  end,
  SetMediaItemInfo_Value = function(item, name, number) item[name] = number return true end,
  GetMediaItemTake_Source = function(take) return take.source end,
  SetMediaItemTake_Source = function(take, source)
    check(world.blocks == 1, "a source changes inside an undo block")
    if world.refuses_source then return false end
    take.source = source
    return true
  end,
  GetSetMediaItemTakeInfo_String = function(take, key, text, is_new)
    if is_new then
      check(world.blocks == 1, "a text changes inside an undo block")
      take.texts[key] = text
      return true, text
    end
    return take.texts[key] ~= nil, take.texts[key] or ""
  end,
  TakeIsMIDI = function(take) return take.is_midi == true end,
  CountSelectedMediaItems = function() return #world.selected end,
  GetSelectedMediaItem = function(_, index) return world.selected[index + 1] end,
  CountTakes = function(item) return #item.takes end,
  GetTake = function(item, index) return item.takes[index + 1] or nil end,
  Undo_BeginBlock2 = function() world.blocks = world.blocks + 1 end,
  Undo_EndBlock2 = function(_, name) world.blocks = world.blocks - 1 world.undo[#world.undo + 1] = name end,
  UpdateArrange = function() end,
  Main_OnCommand = function() end,
}

local spotting = dofile(scripts .. "/spotting_reaper.lua")

local function run_insert(typed)
  world.typed, world.messages = typed, {}
  dofile(scripts .. "/wbs_insert_recording.lua")
  same(world.blocks, 0, "each undo block is closed")
  return world.messages[1]
end

local function run_resolve(...)
  world.selected, world.messages, world.undo, world.no_undo_step = { ... }, {}, {}, false
  dofile(scripts .. "/wbs_resolve_recordings.lua")
  same(world.blocks, 0, "each undo block is closed")
  return world.messages[1]
end

---------------------------------------------------------------------------------------------------------------------
-- Insert
---------------------------------------------------------------------------------------------------------------------

new_world()
same(run_insert(nil), nil, "the user stops")
same(world.first_values, TAKE .. ",cursor", "the newest finished recording is offered")
same(#world.tracks, 0, "nothing changed")
check(world.no_undo_step, "no undo step when the user stops")

same(run_insert(TAKE:upper() .. ",cursor"), nil, "inserted at the cursor")
local item = world.tracks[1].items[1]
local take = item.takes[1]
same(item.D_POSITION, 7.25, "the position of the cursor")
same(item.D_LENGTH, 0.5, "the length")
same(take.source.path, bin .. "/take.wav", "the file")
same(take.texts.P_NAME, "take.wav", "the name")
same(take.texts["P_EXT:WBS_ASSET_UUID"], TAKE, "the kept UUID")
same(#take.texts["P_EXT:WBS_ASSET_SHA256"], 64, "the kept checksum")
same(world.tracks[1].I_NCHAN, 2, "the channels of a new track")
same(#world.undo, 1, "one undo step")

world.selected_track = world.tracks[1]
same(run_insert(TAKE .. ",original"), nil, "inserted at its original time")
same(world.tracks[1].items[2].D_POSITION, 36000.5, "the original time in a project from midnight")
world.project_start = 36000
run_insert(TAKE .. ",o")
same(world.tracks[1].items[3].D_POSITION, 0.5, "the original time in a project from 10:00")
same(#world.tracks, 1, "the selected track is used")

world.project_start = 36001
has(run_insert(TAKE .. ",original"), "before the start of the project", "before the project")
has(run_insert(UNFINISHED .. ",cursor"), "not finished", "an unfinished recording")
has(run_insert(TWO_AUDIOS .. ",cursor"), "different audio", "one UUID with two audios")
has(run_insert(NOWHERE .. ",cursor"), "no recording with this UUID in:\n" .. bin, "an unknown recording")
has(run_insert("take.wav,cursor"), "not the UUID", "a name in place of a UUID")
has(run_insert(TAKE .. ",here"), "cursor or original", "a wrong place")
same(#world.tracks[1].items, 3, "a refusal inserts nothing")

-- REAPER's own call fails: the one of Lua does it.
world.process_call_works = false
same(run_insert(TAKE .. ",cursor"), nil, "inserted without ExecProcess")
same(#world.tracks[1].items, 4, "inserted without ExecProcess")
world.process_call_works = true

---------------------------------------------------------------------------------------------------------------------
-- Resolve
---------------------------------------------------------------------------------------------------------------------

has(run_resolve(), "Select the items", "nothing selected")
has(run_resolve(item), "in place\n  " .. bin .. "/take.wav", "the recording has not moved")
check(#world.undo == 0 and world.no_undo_step, "no undo step when nothing changed")

-- The file is renamed and moved, and the item keeps its position and its length.
local moved = bin .. "/later/renamed.wav"
assert(os.rename(bin .. "/take.wav", moved))
item.D_LENGTH = 0.25
local old_source = take.source
world.refuses_source = true
has(run_resolve(item), "nothing changed", "REAPER refuses the source")
check(take.source == old_source and not old_source.destroyed, "the old source stays after a refusal")
world.refuses_source = false
world.commands = {}
has(run_resolve(item, world.tracks[1].items[2]), "moved: the take now plays\n  " .. moved, "the recording has moved")
same(#world.commands, 1, "one question for two items of one recording")
same(take.source.path, moved, "the new file")
check(old_source.destroyed and not take.source.destroyed, "the old source is destroyed, the new one is not")
same(world.tracks[1].items[2].takes[1].source.path, moved, "the new file of the second item")
same(item.D_POSITION, 7.25, "the position stays")
same(item.D_LENGTH, 0.25, "the length stays")
same(take.texts["P_EXT:WBS_ASSET_UUID"], TAKE, "the UUID stays")
same(#world.undo, 1, "one undo step for all")
has(run_resolve(item), "in place\n  " .. moved, "the second time it is in place")

local function copy_file(source_path, target_path)
  local source_file, target_file = assert(io.open(source_path, "rb")), assert(io.open(target_path, "wb"))
  target_file:write(source_file:read("a"))
  source_file:close()
  target_file:close()
end

-- Another recording is now at the old path: it opens, and it is the wrong one.
copy_file(bin .. "/one.wav", bin .. "/take.wav")
local third = world.tracks[1].items[3]
has(run_resolve(third), "moved: the take now plays\n  " .. moved, "another recording at the old path")

-- A copy in the project folder is left alone, and is not lost when it goes.
copy_file(moved, project .. "/copy.wav")
take.source = read_wave(project .. "/copy.wav")
has(run_resolve(item), "does not search", "a copy in the project folder")
same(take.source.path, project .. "/copy.wav", "the copy stays")
assert(os.remove(project .. "/copy.wav"))
has(run_resolve(item), "moved: the take now plays\n  " .. moved, "the copy is gone")

-- A reversed take: its source has the file inside.
take.source = { parent = read_wave(bin .. "/take.wav") }
has(run_resolve(item), "NOT changed", "a reversed take that moved")
take.source = { parent = read_wave(moved) }
has(run_resolve(item), "in place", "a reversed take in place")

-- Other audio than what was inserted.
take.source, take.texts["P_EXT:WBS_ASSET_SHA256"] = read_wave(moved), string.rep("0", 64)
has(run_resolve(item), "NO FILE has the audio", "the audio changed")

-- A file that a person dragged in has its UUID in itself.
local dragged = { takes = { { texts = {}, source = read_wave(moved) } } }
has(run_resolve(dragged), "now kept in the take", "a dragged file")
same(dragged.takes[1].texts["P_EXT:WBS_ASSET_UUID"], TAKE, "the UUID of a dragged file")
has(run_resolve(dragged), "in place", "a dragged file, the second time")
local dragged_open = { takes = { { texts = {}, source = read_wave(bin .. "/unfinished.wav") } } }
has(run_resolve(dragged_open), "not finished", "a dragged file that is not finished")

-- Takes with nothing to resolve.
local mixed = { takes = { { texts = {}, source = { path = "guitar.wav" } }, { texts = {}, is_midi = true, source = {} }, false,
  { texts = { ["P_EXT:WBS_ASSET_UUID"] = NOWHERE }, source = { path = "gone.wav" } } } }
local told = run_resolve(mixed)
has(told, "guitar.wav: no UUID", "a file of another machine")
has(told, NOWHERE .. ": NOT FOUND", "a recording that is gone")

-- The Tap does not run.
local get_variable = os.getenv
os.getenv = function(name) return name == "WBS_PORT" and "1" or get_variable(name) end
has(run_resolve(dragged), "No answer from the Audio Tap at http://127.0.0.1:1", "no Tap, on resolve")
has(run_insert(TAKE .. ",cursor"), "No answer from the Audio Tap", "no Tap, on insert")
os.getenv = get_variable

check(type(spotting.insert_recording) == "function", "another script can insert a recording")
print(check_count .. " checks passed")
