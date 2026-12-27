# x-vlc — VLC REMOTE (MXL VIDEO)

The crate `wbs-x-vlc` is a plugin of the Ward-Beck Audio Tap. It relays the XTM's VLC REMOTE rack to the web interface of a
VLC media player: `POST /api/vlc` with `{"host", "port", "password", "command", "value", "id", "playlist"}`.

In VLC: Preferences ▸ All ▸ Interface ▸ Main interfaces ▸ tick **Web**, then set the **Lua HTTP password** and restart VLC
(or start it with `vlc --extraintf http --http-password <password>`). The default port is 8080.

After a `pl_play` (the face's TAKE, and a press on a playlist file) the relay reads VLC's state until the file runs,
and sends `pl_forceresume` when VLC holds it paused, so that a VLC started with `--start-paused` plays it. The wait is at
most about 3 s: a source that takes longer to open stays paused.

The Tap keeps nothing: the page sends the address and the password with each request, and the request is not logged.
