# Python compatibility: what is kept, what is gone

Decision for Ward-Beck-Audio-Tap#111 (2026-12-25).

The Tap was ported from a Python daemon, and `utils/pyshim` answered byte for byte as that daemon did. The daemon is
replaced. The clients of the Tap (the panels, the XTM (Ward-Beck XTM console), the installers) parse the JSON
(JavaScript Object Notation); none compares its text, a Python class name or a Python error sentence. So the Tap does
not promise Python text any more, and `utils/pyshim` is removed.

## Kept, because clients depend on it

`utils/values` (crate `wbs-values`):

| Function | What a client depends on |
|---|---|
| `is_switched_on` | A switch arrives as `true`, `1` or `"on"`. |
| `text_of` | A name or label field is a number from one sender and a text from another. |
| `number_of`, `whole_number_of` | A web form sends a number as text. |
| `round_to_places` | Levels and times in the answers stay short. |

`utils/sys` (crate `wbs-sys`): `interfaces`, `is_timeout` and `wait_or_stopped`.

## Replaced by the standard library and serde_json

| Was | Is now |
|---|---|
| Python `json.dumps` (spaces, `\uXXXX` escapes, `1e-05`) | serde_json: compact UTF-8; `{:#}` for the files that are indented |
| Python `str()` / `repr()` (`None`, `True`, `['8']`) | `text_of`: empty for null, `true`, `["8"]` |
| Python `int()` / `float()` (underscores, booleans) | `str::parse`, `number_of`, `whole_number_of` |
| `strip`, `split`, `splitlines`, `isdigit`, `isspace` | `str::trim`, `split_whitespace`, `lines`, `char::is_ascii_digit` |
| `max`, `min`, `sum` as CPython does them | `f32::max`, `f32::min`, `Iterator::sum` |
| `inet_ntop`, `bytes.decode("ascii", "replace")` | `std::net`, `String::from_utf8_lossy` |
| `OSError` class names and `[Errno 98] ...` | the text of `std::io::Error` |

## What a client can see change

- JSON answers have no space after `:` and `,`, and hold non-ASCII characters as UTF-8.
- Error messages are plain: no Python class name in front, no `'list' object has no attribute 'get'`.
- A missing name field gives an empty text, not `None`.
- `true` / `false` are no longer read as the numbers 1 / 0.
