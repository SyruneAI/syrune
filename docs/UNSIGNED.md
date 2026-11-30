# Why the builds are unsigned, and what to do about it

The installers on the Releases page are **not code-signed**. This is a deliberate
disclosure, not an oversight. Here is what that means, why it is the case, and
how to deal with it.

## What you will see

**macOS.** On first launch: *"Syrune" cannot be opened because the developer
cannot be verified.* The app will not start until you act.

**Windows.** SmartScreen shows a blue box: *Windows protected your PC.* You have
to click "More info" → "Run anyway".

Neither of these means the file is malicious. They mean the operating system has
no signature to check it against, so it defaults to refusing.

## Opening it anyway

### macOS — terminal

This is also the way to verify you got the file that was published.

```bash
# 1. Check the checksum against the one in the release notes.
shasum -a 256 ~/Downloads/Syrune-0.1.1-macos-arm64.dmg

# 2. Remove the quarantine flag macOS set when you downloaded it.
xattr -d com.apple.quarantine ~/Downloads/Syrune-0.1.1-macos-arm64.dmg

# 3. Open it and drag the app to Applications.
open ~/Downloads/Syrune-0.1.1-macos-arm64.dmg
```

### macOS — Finder

1. Open the `.dmg` and drag the app to **Applications**.
2. In Applications, **right-click** the app and choose **Open**.
3. Click **Open** in the dialog.

You only do this once. Afterwards it launches normally.

### Windows

1. Run the `.exe`. SmartScreen appears.
2. Click **More info**, then **Run anyway**.

### Linux

AppImages need the executable bit:

```bash
chmod +x Syrune_0.1.1_amd64.AppImage
./Syrune_0.1.1_amd64.AppImage
```

## Why it is unsigned

Signing requires paid accounts with identity verification:

| Platform | Requirement | Cost |
|---|---|---|
| macOS | Apple Developer Program, plus notarisation | $99/year |
| Windows | An EV or OV code-signing certificate | ~$200–400/year |

That is a real cost for a project at this stage, and it buys no functionality —
it removes a warning. The decision was to publish the limitation clearly rather
than to hold the release until it could be paid for.

## What it will take to fix

For macOS, roughly an afternoon:

1. Enrol in the Apple Developer Program.
2. Export a **Developer ID Application** certificate as a `.p12`.
3. Add repository secrets: `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`,
   `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`.
4. Uncomment the `env:` block in
   [`.github/workflows/release.yml`](../.github/workflows/release.yml).

Tauri's `tauri-action` handles the signing and notarisation once those secrets
exist. For Windows, the certificate goes in as `WINDOWS_CERTIFICATE` and
`WINDOWS_CERTIFICATE_PASSWORD` the same way.

A pull request that adds this is very welcome. So is one that fixes something
more interesting.
