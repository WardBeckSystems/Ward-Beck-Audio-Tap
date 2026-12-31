-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
--
-- The decisions of the spotting scripts, with no call to REAPER, so that any Lua can test them
-- (WardBeckSystems/WBSps.ca-Site-building-tools#156).
--
-- It reads the answers of the Tap, chooses the file and the position, and tells what became of a recording.
-- A recording is named by its UUID (Universally Unique Identifier), never by its path.

local logic = {}

-- The null of JSON (JavaScript Object Notation). Why: nil in a Lua table is no entry at all.
logic.null = setmetatable({}, { __tostring = function() return "null" end })

local DEFAULT_PORT = 8467
-- Seconds. Why: the Tap opens the header of each file in its folders, and a large disk takes a while.
local LONGEST_WAIT = 60
-- Values inside each other. Why: a damaged answer must not fill the stack.
local MOST_DEPTH = 64

---------------------------------------------------------------------------------------------------------------------
-- JSON
---------------------------------------------------------------------------------------------------------------------

local ESCAPED = { ['"'] = '"', ["\\"] = "\\", ["/"] = "/", ["b"] = "\b", ["f"] = "\f", ["n"] = "\n", ["r"] = "\r", ["t"] = "\t" }
local WORDS = { { "true", true }, { "false", false }, { "null", logic.null } }

local decode_value

local function fail(position, what)
  error({ json = string.format("%s at character %d", what, position) }, 0)
end

local function skip_space(text, position)
  return text:find("[^ \t\r\n]", position) or #text + 1
end

-- Gives the number of the four hexadecimal digits at `position`.
local function hexadecimal(text, position)
  local digits = text:match("^%x%x%x%x", position)
  if not digits then fail(position, "a wrong \\u escape") end
  return tonumber(digits, 16)
end

-- Gives the character of the \u escape whose digits start at `position`, and the position after it.
local function decode_unicode(text, position)
  local code = hexadecimal(text, position)
  position = position + 4
  if code >= 0xD800 and code <= 0xDBFF and text:sub(position, position + 1) == "\\u" then
    local second = hexadecimal(text, position + 2)
    if second >= 0xDC00 and second <= 0xDFFF then
      return utf8.char(0x10000 + (code - 0xD800) * 0x400 + (second - 0xDC00)), position + 6
    end
  end
  -- Half of a pair is no character.
  if code >= 0xD800 and code <= 0xDFFF then code = 0xFFFD end
  return utf8.char(code), position
end

local function decode_string(text, position)
  local parts = {}
  position = position + 1
  while true do
    local special = text:find('["\\]', position)
    if not special then fail(position, "a text with no end") end
    parts[#parts + 1] = text:sub(position, special - 1)
    if text:sub(special, special) == '"' then return table.concat(parts), special + 1 end
    local letter = text:sub(special + 1, special + 1)
    if letter == "u" then
      parts[#parts + 1], position = decode_unicode(text, special + 2)
    else
      parts[#parts + 1] = ESCAPED[letter] or fail(special, "a wrong escape")
      position = special + 2
    end
  end
end

local function decode_list(text, position, depth)
  local list = {}
  position = skip_space(text, position + 1)
  if text:sub(position, position) == "]" then return list, position + 1 end
  while true do
    list[#list + 1], position = decode_value(text, position, depth)
    position = skip_space(text, position)
    local mark = text:sub(position, position)
    if mark == "]" then return list, position + 1 end
    if mark ~= "," then fail(position, "a list with no end") end
    position = position + 1
  end
end

local function decode_object(text, position, depth)
  local object = {}
  position = skip_space(text, position + 1)
  if text:sub(position, position) == "}" then return object, position + 1 end
  while true do
    local key
    position = skip_space(text, position)
    if text:sub(position, position) ~= '"' then fail(position, "no key") end
    key, position = decode_string(text, position)
    position = skip_space(text, position)
    if text:sub(position, position) ~= ":" then fail(position, "no colon") end
    object[key], position = decode_value(text, position + 1, depth)
    position = skip_space(text, position)
    local mark = text:sub(position, position)
    if mark == "}" then return object, position + 1 end
    if mark ~= "," then fail(position, "an object with no end") end
    position = position + 1
  end
end

local function decode_word_or_number(text, position)
  for _, word in ipairs(WORDS) do
    if text:sub(position, position + #word[1] - 1) == word[1] then return word[2], position + #word[1] end
  end
  local digits = text:match("^-?%d+%.?%d*[eE]?[+-]?%d*", position)
  local number = digits and tonumber(digits)
  if not number then fail(position, "no value") end
  return number, position + #digits
end

function decode_value(text, position, depth)
  if depth > MOST_DEPTH then fail(position, "too many values inside each other") end
  position = skip_space(text, position)
  local mark = text:sub(position, position)
  if mark == "{" then return decode_object(text, position, depth + 1) end
  if mark == "[" then return decode_list(text, position, depth + 1) end
  if mark == '"' then return decode_string(text, position) end
  return decode_word_or_number(text, position)
end

-- Gives the value of a JSON text; or nil and the reason.
function logic.decode_json(text)
  local worked, value, position = pcall(decode_value, text, 1, 0)
  if not worked then
    if type(value) == "table" and value.json then return nil, value.json end
    error(value, 0)
  end
  if skip_space(text, position) <= #text then return nil, "more text after the value" end
  return value
end

---------------------------------------------------------------------------------------------------------------------
-- The question to the Tap
---------------------------------------------------------------------------------------------------------------------

-- Gives a UUID in its usual form: small letters, with hyphens. nil: the text is not one.
-- Why: the result goes into a command line, so nothing but these 36 characters may pass.
function logic.normal_identifier(text)
  if type(text) ~= "string" then return nil end
  local plain = text:lower():gsub("^%s+", ""):gsub("%s+$", ""):gsub("^urn:uuid:", ""):gsub("^{(.*)}$", "%1")
  local parts = { plain:match("^(%x+)%-(%x+)%-(%x+)%-(%x+)%-(%x+)$") }
  local lengths = { 8, 4, 4, 4, 12 }
  for part_index, length in ipairs(lengths) do
    if #(parts[part_index] or "") ~= length then return nil end
  end
  return plain
end

-- Gives the port of the Tap from the environment variable WBS_PORT, which the Tap itself reads too.
function logic.tap_port(text)
  local port = math.tointeger(tonumber(text or ""))
  return port and port >= 1 and port <= 65535 and port or DEFAULT_PORT
end

-- Gives the curl command that reads `path` from the Tap of this computer. It can only read (GET).
--
-- `--disable` (first, as curl asks) passes over the user's own curl settings, and `--noproxy` a proxy.
-- The last line of the output is the status of HTTP (HyperText Transfer Protocol); 000: no answer.
function logic.read_command(port, path)
  return string.format('curl --disable --silent --noproxy "*" --max-time %d --write-out "\\n%%{http_code}" "http://127.0.0.1:%d%s"',
    LONGEST_WAIT, port, path)
end

function logic.asset_path(identifier)
  return "/api/sprockets/asset?uuid=" .. identifier
end

-- Gives the status and the body from the output of `read_command`. nil: curl did not run.
function logic.read_output(output)
  local body, status = (output or ""):match("^(.*)\n(%d%d%d)%s*$")
  if not status then return nil end
  return tonumber(status), body
end

-- Gives the decoded body of an answer; or nil and what to tell the user.
function logic.read_answer(status, body, port)
  if not status then
    return nil, "The program curl did not run. It is a part of Windows 10 and later and of macOS; on Linux, install the package curl."
  end
  if status == 0 then
    return nil, string.format("No answer from the Audio Tap at http://127.0.0.1:%d. Is it running on this computer?", port)
  end
  if status == 404 then return nil, "This Audio Tap cannot find recordings by their UUID. It is too old, or SPROCKETS is not installed." end
  if status ~= 200 then return nil, string.format("The Audio Tap answered with the error %d.", status) end
  local answer, reason = logic.decode_json(body)
  if type(answer) ~= "table" or answer == logic.null then return nil, "The answer of the Audio Tap cannot be read: " .. (reason or "not an object") end
  return answer
end

-- Checks the answer of /api/sprockets/asset for `identifier`. Gives {files = {{path, checksum}}, searched = {folder}};
-- or nil and what to tell the user. A file has no checksum while it is recorded, and after a crash.
function logic.read_asset(answer, identifier)
  if logic.normal_identifier(answer.uuid) ~= identifier or type(answer.files) ~= "table" then
    return nil, "The Audio Tap gave an answer about something else."
  end
  local asset = { files = {}, searched = {} }
  for _, file in ipairs(answer.files) do
    if type(file) == "table" and type(file.path) == "string" then
      local checksum = type(file.audio_sha256) == "string" and file.audio_sha256 or nil
      asset.files[#asset.files + 1] = { path = file.path, checksum = checksum }
    end
  end
  for _, folder in ipairs(type(answer.searched) == "table" and answer.searched or {}) do
    if type(folder) == "string" then asset.searched[#asset.searched + 1] = folder end
  end
  return asset
end

-- Gives the UUID of the newest finished recording in the answer of /api/sprockets, which lists the newest first.
function logic.newest_identifier(answer)
  for _, file in ipairs(type(answer.files) == "table" and answer.files or {}) do
    if type(file) == "table" and file.open == false and type(file.audio_sha256) == "string" then
      return logic.normal_identifier(file.uuid)
    end
  end
  return nil
end

---------------------------------------------------------------------------------------------------------------------
-- Which file
---------------------------------------------------------------------------------------------------------------------

-- Gives the files with a checksum (`kept_checksum`, when there is one), and whether they all have the same audio.
local function finished_files(asset, kept_checksum)
  local finished, same_audio = {}, true
  for _, file in ipairs(asset.files) do
    if file.checksum and (not kept_checksum or file.checksum == kept_checksum) then
      finished[#finished + 1] = file
      same_audio = same_audio and file.checksum == finished[1].checksum
    end
  end
  return finished, same_audio
end

local function first_that_opens(files, can_open)
  for _, file in ipairs(files) do
    if can_open(file.path) then return file end
  end
  return nil
end

-- Chooses the file to insert: the first finished copy that opens. Gives the file; or nil and what to tell the user.
function logic.choose_to_insert(asset, can_open)
  if #asset.files == 0 then
    return nil, "The Audio Tap has no recording with this UUID in:\n" .. table.concat(asset.searched, "\n")
  end
  local finished, same_audio = finished_files(asset)
  if #finished == 0 then
    return nil, "This recording is not finished: it is still recorded, or it was cut short. Stop it, or make a repaired copy, and use that.\n" .. asset.files[1].path
  end
  if not same_audio then
    return nil, "Files with this UUID have different audio, so none was chosen:\n" .. finished[1].path .. "\n" .. finished[2].path
  end
  local file = first_that_opens(finished, can_open)
  if not file then return nil, "This computer cannot open the recording:\n" .. finished[1].path end
  return file
end

-- Gives `path` in one form to compare. Windows has two separators and does not see capitals.
local function comparable(path, is_windows)
  if is_windows then return (path:gsub("/", "\\"):lower()) end
  return path
end

local function is_inside(path, folders, is_windows)
  local separator = is_windows and "\\" or "/"
  for _, folder in ipairs(folders) do
    local start = comparable(folder, is_windows)
    if start:sub(-1) ~= separator then start = start .. separator end
    if comparable(path, is_windows):sub(1, #start) == start then return true end
  end
  return false
end

local function file_at(files, path, is_windows)
  for _, file in ipairs(files) do
    if comparable(file.path, is_windows) == comparable(path, is_windows) then return file end
  end
  return nil
end

-- Tells what became of the recording of a take. `take` is {path, checksum, named_by_file}: the file it plays now, the
-- kept checksum, and whether the UUID came from that file and not from the project. Gives an outcome and a file:
--   "in place"   the take plays a file of this recording
--   "moved"      the take must play `file` from now on
--   "outside"    the take plays a file that the Tap does not search (a copy in the project folder): leave it
--   "not found"  the Tap has no such recording
--   "different"  no file has the audio that was inserted, or the files differ from each other
--   "unfinished" the take plays a file of this recording that is still recorded, or was cut short
--   "closed"     the file is there, and this computer cannot open it
function logic.choose_to_resolve(asset, take, can_open, is_windows)
  if #asset.files == 0 then return "not found" end
  local finished, same_audio = finished_files(asset, take.checksum)
  local opens = can_open(take.path)
  local here = opens and file_at(finished, take.path, is_windows)
  if here then return "in place", here end
  local listed = opens and file_at(asset.files, take.path, is_windows)
  if listed and not listed.checksum then return "unfinished", listed end
  if opens and (take.named_by_file or not is_inside(take.path, asset.searched, is_windows)) then return "outside" end
  if #finished == 0 or not same_audio then return "different" end
  -- What opens at the old path is another recording: the Tap looked there, and it has not this UUID.
  local file = first_that_opens(finished, can_open)
  if not file then return "closed", finished[1] end
  return "moved", file
end

---------------------------------------------------------------------------------------------------------------------
-- Which position
---------------------------------------------------------------------------------------------------------------------

-- Gives "cursor" or "original" for what the user typed. nil: neither.
function logic.read_placement(text)
  local word = (text or ""):lower():match("^%s*(%a*)%s*$")
  if word == "" or not word then return nil end
  for _, placement in ipairs({ "cursor", "original" }) do
    if placement:sub(1, #word) == word then return placement end
  end
  return nil
end

-- Gives hours:minutes:seconds, with milliseconds.
function logic.clock_text(seconds)
  local thousandths = math.floor(seconds * 1000 + 0.5)
  local whole = thousandths // 1000
  return string.format("%02d:%02d:%02d.%03d", whole // 3600, whole // 60 % 60, whole % 60, thousandths % 1000)
end

-- Gives the project position, in seconds, of the first sample of a recording at its original time.
--
-- `samples_text` is the time reference of the file: samples since midnight, in UTC (Coordinated Universal Time) for a
-- SPROCKETS recording. `project_start` is the time that the project gives to its first moment. Gives nil and what to
-- tell the user when the file has no time, or when the time is before the project: nothing is guessed.
function logic.original_position(samples_text, sample_rate, project_start)
  local samples = math.tointeger(tonumber(samples_text or ""))
  if not samples or samples < 0 or not sample_rate or sample_rate <= 0 then
    return nil, "This file does not say at what time it was recorded. Insert it at the cursor."
  end
  local time_of_day = samples / sample_rate
  local position = time_of_day - project_start
  if position < 0 then
    return nil, string.format("The recording starts at %s UTC, before the start of the project (%s). Set an earlier project start time in the Project Settings, or insert it at the cursor.",
      logic.clock_text(time_of_day), logic.clock_text(project_start))
  end
  return position
end

return logic
