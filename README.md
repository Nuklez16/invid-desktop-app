# Invid Desktop

Desktop client for Invid.au, using Tauri 2, Rust, TypeScript and Vite. The first stage includes sign-in with two-factor authentication, Home, and a direct-message reader. See the [architecture guide](docs/architecture.md) and the [frontend and design system docs](docs/frontend/README.md).

## Local development

Install Node.js 22.12 or newer, or Node.js 20.19+ on the 20.x line. For the native app, install current stable Rust and your platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```sh
npm ci
npm run tauri dev
```

Use `npm run dev` to preview the frontend in a browser, `npm run build` to type-check and bundle the frontend, and `npm run tauri build` to build the native app and its installer bundles.

Run the browser workflow tests with `npm run test:e2e` after installing Chromium as described in the [frontend guide](docs/frontend/README.md#running-and-testing).

Windows update hosting and release steps are in the [Windows updates guide](docs/deployment/windows-updates.md).
