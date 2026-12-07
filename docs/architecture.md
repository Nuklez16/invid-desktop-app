# Codebase Structure & Build Guide

Invid Desktop is a Tauri 2 client for Invid.au. Vite builds the TypeScript frontend into local assets that Tauri loads in the system WebView. The Rust process owns the native window and operating-system integration. The initial screens cover sign-in and two-factor authentication, basic navigation, and reading direct messages. See the [frontend guide](frontend/README.md) for screen behaviour and the design system.

## How this maps to Invid.au

The reference checkout is `/srv/invid/app/current`. Its `docs/architecture.md` describes the web request flow from Express routes and middleware through controllers and services to repositories or models. Nunjucks renders web pages, and `frontend/tailwind/` and `static/` supply the site's browser assets. The web app's `docs/frontend/README.md` points to its public UI kit, tokens, typography and component conventions. Use those references when implementing desktop screens.

| Web app | Desktop app |
| --- | --- |
| Express routes and Nunjucks views | The desktop shell handles navigation and mounts screens from feature modules. |
| Controllers and services | Feature modules coordinate user actions and use API contracts for server operations. The server owns authorisation and domain rules. |
| Repositories, models and background jobs | The Invid.au server owns persistence, job execution and shared product state. |
| Tailwind inputs, templates and static browser assets | Desktop styles, components and assets live under `src/` and build with Vite. |
| Browser integrations | Tauri commands provide operating-system functions when a feature requires them. |

## Top-level layout

```text
docs/                        Architecture and future feature documentation
index.html                   WebView HTML entry
package.json                 Frontend dependencies and build commands
vite.config.ts               Frontend build and development server
src/
  main.ts                    Frontend entry point
  app/                       Shell, startup and navigation
  assets/                    Images, fonts and other bundled UI assets
  components/                Reusable UI across features
  features/                  Product screens, feature state and workflows
  services/api/              Shared HTTP transport and API contracts
  styles/                    Global styles and design tokens
src-tauri/
  Cargo.toml and Cargo.lock  Rust manifest and locked dependencies
  build.rs                   Tauri build setup
  tauri.conf.json            App identity, window, build and bundle configuration
  capabilities/              Scoped WebView permissions
  icons/                     Native app and installer icons
  src/
    main.rs                  Desktop executable entry point
    lib.rs                   Tauri setup and command registration
    commands/                Rust handlers for native operations
tests/
  unit/                      Isolated feature and service tests
  e2e/                       Browser workflows against a mocked Invid API
```

## Where new code goes

- Add a product screen under `src/features/<domain>/` and wire it into `src/app/`. Keep components and state with their feature until multiple features need them.
- Use `src/services/api/` for base URLs, request and response handling, and reusable types at the server boundary. Keep screen-specific orchestration in the feature.
- Use `src-tauri/src/commands/` for native operations such as file selection or operating-system integration. Register command handlers in `lib.rs`. Add window-scoped permissions when an integration requires them.
- Put browser-facing art under `src/assets/` and package icons under `src-tauri/icons/`. The initial package icons come from the site's existing Invid brand asset.

## Server integration

Trace each contract in the web checkout before implementing a desktop workflow. The existing JSON client surface is mounted at `/mobile` in `main.js` and defined in `routes/mobileAppRoutes.js`. It is a starting point for reviewing contracts such as profile, notifications and direct messages. For direct messages, `docs/dm/README.md` maps both client routes to their shared domain services.

Before adopting an endpoint, verify its authentication, authorisation, request and response shapes, and suitability for desktop. The desktop client sends authentication and inbox requests through Tauri’s Rust HTTP plugin. The main window capability allows the required HTTPS paths on Invid.au. The WebView loads local assets and uses Tauri IPC for its requests. Add any new endpoint to the capability only after checking its server contract. Keep sign-in, connectivity and error states in the desktop feature, with shared account and competition rules in the server services.

## Adding a feature

1. Locate the server route, controller and service for the workflow. Confirm the contract against a development instance.
2. Add a feature module and wire its entry point into the desktop shell.
3. Put the server call behind the API layer. Add a Tauri command only for native work the feature needs.
4. Verify the loading, success and failure states. Run `npm run build` and exercise the workflow in the native window with `npm run tauri dev`.

See the [local development commands](../README.md#local-development) and the [Tauri project structure](https://v2.tauri.app/start/project-structure/).
