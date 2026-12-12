# Invid Desktop

Desktop messaging client for Invid.au, using Tauri 2, Rust, Preact, TypeScript and Vite. It covers sign-in with two-factor authentication, the direct-message inbox (conversations, replies, reactions, groups), friends and notifications, and connects to self-hosted voice servers (channels, voice, text and screen sharing) under Connections. See the [architecture guide](docs/architecture.md) and the [frontend and design system docs](docs/frontend/README.md).

## Local development

Install Node.js 24 or newer (`.nvmrc` pins the major version for nvm, fnm and similar tools). For the native app, install current stable Rust and your platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```sh
npm ci
npm run tauri dev
```

Use `npm run dev` to preview the frontend in a browser, `npm run build` to type-check and bundle the frontend, and `npm run tauri build` to build the native app and its installer bundles.

Run the browser workflow tests with `npm run test:e2e` after installing Chromium as described in the [frontend guide](docs/frontend/README.md#running-and-testing).

Windows users install with **Invid.au Setup** (`Invid.au-Setup-<version>.exe`), a small branded app in `setup/` that wraps the NSIS installer the updater uses. Preview its window with `npm run dev:setup` and build its frontend with `npm run build:setup`. Building the exe needs that NSIS installer; see [Installers](docs/deployment/windows-updates.md#installers).

Windows update hosting and release steps are in the [Windows updates guide](docs/deployment/windows-updates.md).
