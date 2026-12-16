# Installer recordings

Run `FELAN_COMPARE_SLOT=8 FELAN_DEPENDENCY_INSTALLS=deny node crates/felan-ext-browser/tests/installer/record.mjs --write` from the repository root with Node 22.23.4. Omit `--write` to check that the original reproduces the recording.

The recorder builds small tarballs and runs the original installer against memory storage and fake commands. It replaces the platform and binary integrity constants with the fixture digests. The main archive hash uses the same hash substitution as the original installer unit tests, so the marker retains the reviewed main digest. No command downloads a package or starts a browser.

The Rust replay checks the downloaded bytes with real SHA-512 and the binary with real SHA-256. It compares all calls, statuses, marker bytes, remaining files and managed discovery with the recorded results. UUID paths get stable names for comparison. The asset mapping cases separately compare the unchanged original's reviewed constants.

Run the crate's locked nextest suite to replay the cases. The tests are named `recorded_installer_cases` and `recorded_reviewed_assets`.
