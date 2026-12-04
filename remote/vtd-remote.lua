-- Load after Omarchy binds. Do not use together with Omarchy's built-in dictation.
local client = '/usr/bin/python3 -I -S "$HOME/.local/lib/vtd-remote/client.py"'
-- Hyprland 0.56 reports XKB keycodes: Linux KEY_RIGHTALT (100) + 8.
-- No modifier-mask or layout-dependent keysym match is needed.
hl.on("input.keyboard.key", function(code, _, state)
  if code ~= 108 then return end
  if state == 1 then hl.exec_cmd(client .. " start") end
  if state == 0 then hl.exec_cmd(client .. " stop") end
end)
