# Claysong Privacy Policy

Claysong is designed to work locally and offline. Your device, your dump, and your save files stay yours.

## 1. Zero Telemetry by Default

- Claysong collects **no analytics, usage metrics, device fingerprints, advertising IDs, or background telemetry**.
- No third-party analytics, crash-reporting, or advertising SDKs (such as Firebase, Crashlytics, Sentry, or ad networks) are compiled into the APK.
- Gameplay, local pack preparation, save backups, and settings operate 100% offline.

## 2. Network Requests

Claysong does not open network connections in the background unless you explicitly initiate or enable a network feature:

- **Update checks & downloads:** Triggered when you tap **Check for Updates** or enable periodic update checks in Settings. Requests fetch only the signed release manifest and, when you confirm an update, the release APK or delta patch from the configured mirror list (GitHub, Codeberg/Forgejo, HTTPS CDN, IPFS gateway, or BitTorrent web seed).
- **Optional "Install Recompia" action:** Triggered only if you explicitly choose to check for or install the sibling Recompia app from its official release channel.
- **No game assets are ever downloaded:** Claysong never contacts any server to fetch game files, shaders, textures, or saves.

When you make an explicit update or mirror request, the hosting server naturally sees standard HTTP metadata (such as your IP address and HTTP User-Agent) required to serve the file. Claysong sends no unique user or device identifiers in those requests.

## 3. Local-Only Diagnostics Bundles

If you run into a bug and choose **Export Diagnostics** in Settings:

- The bundle is generated **locally on your device** and is never uploaded automatically.
- Before the archive is written, Claysong runs a PII scrubber that strips or redacts:
  - Personal file paths and account/user names
  - Device serial numbers, IMEI, MAC addresses, and local IP addresses
  - Wi-Fi SSIDs and Bluetooth device names
- You can inspect the resulting archive before deciding whether to attach it to a public issue report. Never include game files, dumps, save files, or copyrighted screenshots when sharing logs.

## 4. Local Storage & Permissions

- **Storage access:** Used solely to locate your user-provided dump (e.g. under `/sdcard/Switch2/`), import/export save backups, or load a user-selected GPU driver archive.
- **App-private data:** Prepared packs, pipeline caches, save data, and preferences are stored in Android app-private storage and removed if you uninstall the app (unless you exported backups).
- **Package visibility (`<queries>`):** Used only to check whether the sibling Recompia package is installed so the optional Family menu can show Open / Install / Update status.

## 5. Contact & Changes

Changes to this policy are tracked in version control alongside the Claysong source tree. Any feature that introduces an optional network endpoint (such as opt-in crash reporting to a self-hosted server) will remain strictly opt-in and documented here before release.
