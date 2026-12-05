# NWERC 2025 historical scoreboard replay

This is a real contest capture, not generated contest history. The [NWERC organizer](https://2025.nwerc.eu/live) names [its final scoreboard](https://scoreboard.2025.nwerc.eu/). The [upstream DOMjudge demo](https://www.domjudge.org/demo) currently serves the same event under `nwerc2025`, although the demo landing text still names an older edition. The event identity, start and end times, title, problem labels and roster were taken from the actual captured API, not the stale label.

The anonymous fixture projects the 196,080 notifications in that feed onto 1,988 in-window submissions for 141 championship-division teams and 12 problems. Every retained effective judgement ID and verdict code was also checked against the demo's `current` judgements. The fixture excludes the exhibition/company group, jury/test activity, late submissions, names, account IDs, source, run records and all unrelated fields. The fixture retains problem letters and uses anonymous numeric indices for teams and submissions.

Two independent published scoreboard views are used as gold:

| Replay | Golden source | Compared |
| --- | --- | --- |
| Public, scoreboard still frozen at contest end | [Upstream DOMjudge public CCS scoreboard](https://www.domjudge.org/demoweb/api/contests/nwerc2025/scoreboard?strict=1) | 141 rank / solve count / penalty rows and all 1,692 per-problem pending counts |
| Jury output at contest end | [Organizer's final standings](https://scoreboard.2025.nwerc.eu/) | 141 rank / solve count / penalty rows |

The source state explicitly records a start at 10:00, freeze at 14:00 and end at 15:00 CET on November 30, 2025; the public demo has no thaw in this captured state. The final check compares the new calculator's jury view against the independently published final board; it does not assert an actual thaw transition in the captured feed. This replay does not execute contestant code or validate the source judge sandbox.

## Re-run without accessing the demo

From the workspace root:

```sh
cargo test -p contest --test historical_replay
```

The harness exercises the application's real Rust `contest::scoreboard::calculate` with the checked-in 49 KB anonymous fixture.

## Refresh provenance

When explicitly refreshing, save the demo `event-feed?strict=1`, `scoreboard?strict=1` and `judgements?strict=1` (the feed and effective judgements use the demo login documented at the link above) and the organizer HTML into a scratch directory. Requests are GET-only; the feed is a stream, so collect its backlog and terminate after the keep-alive. Then run:

```sh
python conformance/historical/normalize_nwerc.py \
  /tmp/nwerc-capture/events.ndjson /tmp/nwerc-capture/scoreboard.json \
  /tmp/nwerc-capture/official.html /tmp/nwerc-capture/judgements.json \
  conformance/historical/nwerc2025-score-replay.json
```

The raw SHA-256 values are recorded inside the fixture. The mutable demo and organizer pages can change after capture; the checked-in redacted fixture is the reproducibility source. Do not commit the raw files.
