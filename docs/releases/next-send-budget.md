# Send budgets on network adapters (not yet released)

## Read this before you update

- **A Wi-Fi adapter that you opened in `tap.json` (`"policy": "full"`) now has a send budget:** each module may send 1,200 packets and 400,000 bytes each second by it. That is one stereo AES67 stream with packets of 1 millisecond. A second stream on that adapter does not start, and says why. To change it, put `"budget": {"packets": 2400, "bytes": 800000}` beside the policy; `"budget": "none"` takes the limit away. Wired adapters have no budget.

## New

- **`GET /api/ports`** shows what each module sent by each network adapter (`adapter_sends`), and the send budget of each adapter.
- **A module that passes its send budget is stopped on that adapter**, and the Tap says so in the log and in `adapter_warnings`. It starts again with the Tap, or when you change the budget.

## Corrected

- The log line of a late audio pass is written by a thread of its own, so the audio loop does not wait for the log file.
- ROOM RESPONSE makes no new memory in its audio pass.
