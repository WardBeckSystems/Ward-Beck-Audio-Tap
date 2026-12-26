# Handoff: per-app Tap buses, created on the fly

For the session working in `WBSps.ca/Ward-Beck-Audio-Tap` (Rust Tap, `apps/patchbay`, `linux/install.sh`).

## Goal
Every application that plays audio gets its own Tap bus **automatically, as it starts** —
not only apps from a fixed list. Each app's audio can then be metered, tapped or routed on
its own in the patchbay, while the normal "everything into the Tap" mix keeps working.

## Behaviour
1. **Watch for new streams.** Subscribe to `pactl subscribe` (or PipeWire registry events) for
   `sink-input` "new" events. Read `application.process.binary` (fallback
   `application.name`) from the new stream. Skip the Tap's own streams (loopbacks, `parec`,
   `pacat`, meters, `pw-loopback` from the XTM bridge, the MXL engine).
2. **First stream from an app → make its bus.** Sanitise the binary name to `[a-z0-9_]`
   and load `module-null-sink sink_name=wbs_app_<name>`. Use the same arguments as `null_sink_args`
   (stereo, `priority.session=0 priority.driver=0` so it never becomes the default output,
   description "Ward-Beck TAP: <App>"). Also load `module-loopback source=wbs_app_<name>.monitor
   sink=wbs_input_bus`, so the mix is unchanged.
3. **Move the stream** onto `wbs_app_<name>` (`pactl move-sink-input <id> wbs_app_<name>`).
   Later streams from the same app go to the same bus. Only move streams that are on
   `wbs_input_bus` / the default output: a stream the user pointed at real hardware stays there.
4. **Patchbay sources.** `wbs_app_<name>.monitor` shows up as a source (one per app), with a
   meter. The loopbacks that `apply_routes` rebuilds must not tear down the app→input loopbacks:
   keep those in their own module list.
5. **App goes away.** When the app's last stream is removed, wait some idle time (e.g. 30 s, so a
   track change doesn't churn) and then unload the bus and its loopback. If the bus is the
   patchbay's selected source, keep it until something else is selected.
6. **Teardown / stray cleanup.** `abandon_ship` and `STRAY_MODULE_TYPES` cleanup already cover
   `wbs_*` modules. Check that `wbs_app_*` is caught.
7. **Remember choices.** Optional: persist per-app routing (e.g. "chrome → HW 2 only") keyed by
   binary name, and reapply it when that app's bus is created again.

## ALSA-only apps (REAPER in ALSA mode, aplay, …)
No per-app ALSA config is needed. A single generic ALSA device covers them: its streams reach
pipewire-pulse carrying `application.process.binary` (checked: REAPER's shows `"reaper"`), so step
1 picks them up like any other app.

The device is already built and tested in the old Python repo:
`Ward-Beck - Audio Tab/alsa/wbs-tap.asoundrc`. It is installed on this machine at
`~/.config/ward-beck/wbs-tap.asoundrc`, included from `~/.asoundrc`.
- `pcm.wbs_tap`: `asym` → playback `pulse device=wbs_input_bus`, capture
  `pulse device=wbs_insert_bus.monitor` (the Tap output; the user chose this capture source).
- It must use `type pulse`, not `type pipewire`: the PipeWire 1.0.5 ALSA plugin fails to record from
  a null-sink monitor (`no more input formats`).
- Port the file into `linux/install.sh` / `uninstall.sh` (the old repo's install.sh shows the include
  add/remove lines).
- REAPER: `~/.config/REAPER/reaper.ini` now has `linux_audio_mode=1` (ALSA),
  `alsa_indev=wbs_tap`, `alsa_outdev=wbs_tap`. Backup: `reaper.ini.bak-pulse`.

## Context: why this came up
REAPER (Pulse mode) hung at startup with no window. Its main thread was stuck in `pa_simple_get_latency()`,
because the default source was the XTM bridge's `XTM_Audio_Source` (`pw-loopback`, SUSPENDED).
Commit 8b438b1 (XTM bridge priority 0 / passive / no reconnect) addresses that root cause.

## Feedback caution
The ALSA device's capture is the Tap output, and its playback feeds the Tap input. An app that
monitors its own input will loop. Keep the existing mic/feedback safeguard in mind for per-app buses too.
