# Tauri + React + Typescript

This template should help get you started developing with Tauri, React and Typescript in Vite.

## Recommended IDE Setup

- [VS Code](https://code.visualstudio.com/) + [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)

## Development

Use `pnpm run tauri:dev` for normal desktop development. It runs `tauri dev --no-watch`
because the bundled portable tools under `src-tauri/resources/` can update their own
cache files at runtime, especially LibreOffice under `share/uno_packages/cache`, and
Tauri's Rust watcher treats those cache writes as app source changes.

Use `pnpm run tauri:dev:watch` only when you specifically want Tauri's Rust hot-reload
watcher and are not running conversions that mutate the resource tree.
