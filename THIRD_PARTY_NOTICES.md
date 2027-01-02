# Third-Party Notices

This project (`GPL-3.0-only`) includes or builds upon third-party open-source libraries,
fonts, and icon assets under the terms below.

## Native Desktop UI Framework (`Apache-2.0` / `MIT`)

- **GPUI (`gpui-pre`, `gpui-pre-platform`)**, **`gpui-component`**, and **`gpui-tray`**
  - Used for GPU-accelerated native Linux (Wayland/X11) and Windows rendering and OS system tray integration.

## Bundled Fonts (`OFL-1.1`)

- **Inter** (`apps/desktop/assets/fonts/` and `apps/android/app/src/main/res/font/`)
  - Copyright: Copyright 2020 The Inter Project Authors
  - License: SIL Open Font License 1.1 (`OFL-1.1`, full text in `apps/desktop/assets/fonts/OFL.txt`)
- **DM Mono** (`apps/desktop/assets/fonts/` and `apps/android/app/src/main/res/font/`)
  - Copyright: Copyright 2020 The DM Mono Project Authors
  - License: SIL Open Font License 1.1 (`OFL-1.1`, full text in `apps/desktop/assets/fonts/OFL.txt`)
- **Space Grotesk** (`apps/android/app/src/main/res/font/`)
  - Copyright: Copyright 2020 The Space Grotesk Project Authors
  - License: SIL Open Font License 1.1 (`OFL-1.1`, full text in `apps/desktop/assets/fonts/OFL.txt`)

## UI Iconography (`Apache-2.0`)

- **Google Material Symbols Rounded** (<https://fonts.google.com/icons>, `apps/desktop/assets/icons/*.svg`, exported via `gpui-material-symbols`)
  - Copyright: Google LLC
  - License: Apache License 2.0 (full text in `apps/desktop/assets/icons/LICENSE-MATERIAL-SYMBOLS`)

## Core Open-Source Libraries

- **Rust workspace:** `iroh` & `iroh-mdns-address-lookup` (`MIT` / `Apache-2.0`), `rmcp` (`MIT`), `rusqlite` / SQLite (`MIT` / Public Domain), `argon2` & `chacha20poly1305` (`MIT` / `Apache-2.0`), `spake2` (`MIT` / `Apache-2.0`), `diffy` (`MIT` / `Apache-2.0`), `uniffi` (`MPL-2.0`).
- **Android app:** AndroidX / Jetpack Compose / Material 3 / CameraX (`Apache-2.0`), ZXing Core (`Apache-2.0`), JNA (`Apache-2.0` / `LGPL-2.1-or-later`).

---

This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY;
without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.
See the [GNU General Public License v3.0](LICENSE) for full terms.
