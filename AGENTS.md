# SayHand 0.3 development baseline

- Keep all eight behaviors in the upstream README: streaming multi-action execution, pre-click screen validation, short pointer loans with movement compensation, early speech and cancellation, active/idle speech routing, 20-second replay, scroll-following annotations, and enlarged target verification.
- For every change on the personal integration branch, commit locally, run `python tools/baseline.py` in a clean checkout and require both A and B, plus the offline settings tests, before pushing or packaging. The exact list is in `tools/baseline.txt`. Keep tests for the old behavior when adding a mode. A skipped/ignored, missing or failing required case is a failure. Do not silently weaken deadlines or change the expected actions to work around a failure.
- A placement-only contribution is checked from the personal checkout with `python tools/baseline.py --placement-pr <path-to-placement-checkout>`. Keep personal service and task switching changes out of that PR.
- Use separate build output directories for unrelated checkouts. Run tests on synthetic fixtures and localhost services. Do not start the real desktop, microphone or paid endpoints for routine regression tests.
- See [the offline build instructions](tools/portable/PACKAGE.md). Keep runtime settings, credentials and machine-local speech resources out of Git and clean ZIPs.
