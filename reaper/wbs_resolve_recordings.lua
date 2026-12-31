-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
--
-- Finds the recordings of the selected items again, also after the files have moved.
-- An action for REAPER; see README.md in this folder (WardBeckSystems/WBSps.ca-Site-building-tools#156).

local folder = debug.getinfo(1, "S").source:match("^@(.*[/\\])") or ""
dofile(folder .. "spotting_reaper.lua").resolve_and_tell()
