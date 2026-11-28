# Hosted Classroom installer acceptance

`Hosted Classroom installer acceptance` runs on fresh GitHub-hosted macOS 15
and Windows 2025 runners. It exercises the current standard and Classroom PKG
and NSIS installer flows with ad-hoc macOS app signing, unsigned installers and
debug binaries. Each edition is built from the current source with its declared
version and with a synthetic older version, `0.0.1`. The installed executable
must match the packaged payload by SHA-256, and its runtime version must match
the package. Embedded WebDriver attaches to the installed executable and drives
the existing save/load calls and macOS in-app uninstall. The workflow uploads
JSON evidence only. The installers are confined to the runner.

The job exercises both cross-edition install directions with the incumbent
stopped and running, including checks for the same PID and a responsive webview.
A rejection must leave both profiles, executables, uninstall registrations and
seeded browser-host and autostart registrations intact. The job also checks both
same-edition upgrades, retained policy on uninstall, switches in both directions
and an overlapping pair of installer attempts from a clean installation state.
The debug builds use the production frontend modes. The registration fixtures
model boot and browser state where the debug builds skip release startup writes.
Rust CI runs the Classroom feature tests and checks that each frontend contains
its own update-feed URL.

## Release boundaries

| Route | Verification still required |
| --- | --- |
| Signed direct installers | Repeat the two-edition lifecycle with signed PKG/NSIS on supported platforms, including macOS Intel and Windows ARM64, and verify release startup writes and user-visible rejection messages. The hosted job exercises the install hooks with unsigned packages and local test builds. |
| Previously distributed standard installer | Install Classroom first, then try the older standard package while Classroom is stopped and running. An installer already distributed without the cross-edition guard cannot gain it from this change. The synthetic older packages in CI contain the current guard. |
| Windows MSI and Microsoft Store/MSIX | Repeat both install orders using the already available standard MSI and Store package. NSIS hooks do not run through either route. A signed Store package, another user's package registration and other-user current-user NSIS installations require separate coverage. |
| Mac manual bundle copy and Windows manual executable placement | Try placing or launching the opposite edition outside the installer-managed paths. The hosted matrix exercises the guarded installers and the supported uninstall paths. |

Treat unguarded routes as release blockers wherever both editions can be
installed or run together. Run those checks on disposable machines and record
the exact package versions, platform, installation order, resulting application
paths and remaining registrations. The hosted job alone does not qualify a
public Classroom release.
