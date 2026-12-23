# Build status (12-23). Unfinished: not merged into main.

Done and pushed: 1a (builds green at 7ab85af), 1b hotspot, 1c phone link, 2a engine (first pass), 2b pairing, 2c train screen, 2d Android files.

2a's last changes are verified: engine tests pass, including the 20 GB one (`cargo test --release -p boxcar-engine -- --ignored`, run once). The CI failures were a lost stop (engine) and timing assumptions in the tests; both fixed. CI result: see the run on the branch head.
Android backup and device transfer are off (allowBackup, data extraction rules).

Not done:
- 1b-2d have no final report or review.
- 1a review: pin actions by SHA before the release workflow.
- Next: 1d test screen, then PABLO's test (1T), then 3a, review, 4a.
