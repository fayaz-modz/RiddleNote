# RiddleNote

Local-first notes app built with SvelteKit, Tauri v2, `iroh` + `yrs` P2P sync/collab, embedded Typst/PDF/SQLite databases, and a lazy-loaded plugin system.

## Prerequisites

- [Bun](https://bun.sh/)
- [Rust](https://rustup.rs/) (stable)
- **Linux system libraries** (Debian/Ubuntu):
  ```bash
  sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf xdg-utils
  ```
- **Android**: JDK 17, Android SDK & NDK, and Rust targets:
  ```bash
  rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
  ```
- **iOS** (macOS only): Xcode, CocoaPods, and:
  ```bash
  rustup target add aarch64-apple-ios
  ```

## Development

```bash
bun install
bun run tauri dev
```

To typecheck or build the built-in Excalidraw plugin:

```bash
cd plugins/excalidraw && bun run check && bun run build
```

## Building

### Desktop

```bash
bun run check
bun run tauri build
```

Outputs are written to `src-tauri/target/release/bundle/` (`.deb`, `.rpm`, `.AppImage` on Linux; `.msi`/`.exe` on Windows; `.app`/`.dmg` on macOS).

### Android

```bash
bun run tauri android build --apk
```

For signed release builds, create `src-tauri/gen/android/keystore.properties` (gitignored):

```properties
keyAlias=your-alias
keyPassword=your-key-password
storePassword=your-store-password
storeFile=/path/to/keystore.jks
```

### iOS (macOS only)

```bash
bun run tauri ios init
bun run tauri ios build -- --no-sign
```

## CI/CD Releases

Bump the app version across `package.json`, `tauri.conf.json`, and `Cargo.toml`:

```bash
bun run release 0.1.2-alpha
```

Then commit and push a `v*` tag to trigger [release.yml](.github/workflows/release.yml), which creates a draft GitHub Release and builds:

- Windows (`x86_64` & `arm64`)
- macOS (`aarch64` & `x86_64`)
- Linux (`x86_64` & `arm64`)
- Android (`.apk`)
- iOS (`.ipa`)

### Repository Secrets

**Android signing** (optional — if omitted, builds an unsigned APK):

- `ANDROID_KEYSTORE_BASE64` — output of `base64 -i keystore.jks | tr -d '\n'`
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD`

**iOS App Store / TestFlight signing** (optional — if omitted, builds an unsigned `.ipa`):

- `APPLE_API_KEY_ID`
- `APPLE_API_ISSUER`
- `APPLE_API_KEY` — contents of your `.p8` key file
