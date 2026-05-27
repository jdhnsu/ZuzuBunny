# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project overview

ZuzuBunny is a Tauri 2 + React 19 + TypeScript desktop app that converts media files (video, image, document, archive) by shelling out to bundled CLI tools — FFmpeg, ImageMagick, and 7-Zip as core (always bundled). Pandoc, Calibre, and LibreOffice are **plugins** installed dynamically via ZIP import into `%APPDATA%/zuzubunny/plugins/`. The tools are invoked from Rust via a sandboxed `ConverterContext`. The frontend is Chinese-language and currently Windows-only (tool paths are hardcoded to `.exe`). File/folder pickers use `tauri-plugin-dialog`; revealing the output in Explorer uses `tauri-plugin-opener`.

Package manager is **pnpm** (see [pnpm-lock.yaml](pnpm-lock.yaml)) — do not use npm/yarn.

## Common commands

Frontend / Tauri:
- `pnpm dev` — Vite dev server only (port 5173, strict, on 127.0.0.1)
- `pnpm tauri dev` — full Tauri app in dev (spawns `pnpm dev` per [tauri.conf.json](src-tauri/tauri.conf.json))
- `pnpm build` — `tsc && vite build` (TypeScript check + frontend bundle to [dist/](dist/))
- `pnpm tauri build` — production desktop bundle

Rust backend:
- `cd src-tauri && cargo test` — all Rust unit tests (in [src-tauri/src/converter/mod.rs](src-tauri/src/converter/mod.rs))
- `cd src-tauri && cargo test --test converter_backend -- --nocapture` — integration test that actually invokes bundled ffmpeg/ImageMagick (requires the resources to be present)
- `pwsh scripts/test-backend-converters.ps1` — convenience wrapper for the integration test above
- Run a single Rust test: `cd src-tauri && cargo test <test_name>` (e.g. `ffmpeg_version_smoke_test`)

There is no lint or JS test runner configured.

## Architecture

### Frontend ↔ backend boundary

The React app calls a single Tauri command: `invoke("convert_file", { args: { ... }, onProgress: channel })` (see [src/components/ConverterPanel.tsx](src/components/ConverterPanel.tsx)). `onProgress` is a `Channel<ProgressUpdate>` from `@tauri-apps/api/core` — the backend streams `{ stage, progress, message }` events through it as the conversion runs. Serde uses `rename_all = "camelCase"` on all IPC types, so JS sends camelCase and Rust struct fields stay snake_case. Errors propagate to JS as the tagged-enum JSON (`{ kind, detail }`) defined in [src-tauri/src/converter/mod.rs](src-tauri/src/converter/mod.rs).

### Converter registry (Rust)

[src-tauri/src/converter/mod.rs](src-tauri/src/converter/mod.rs) defines the `Converter` trait, a `ConverterRegistry` that dispatches by `(input_ext, output_ext)`, and `ConverterContext` which resolves tool paths. Add a new converter by:
1. Creating a module under [src-tauri/src/converter/](src-tauri/src/converter/) implementing `Converter` (the `convert` method takes `&dyn ProgressReporter` as its third argument).
2. Registering it in `ConverterRegistry::with_builtin_converters()`.
3. Calling `ctx.tool_path("<subdir>/<tool>.exe")` — paths must be relative, must exist, and must canonicalize back inside `resources_root`, otherwise `PathEscape` / `ToolMissing` errors are returned. Do not bypass `tool_path`.
4. Shelling out via either `run_tool(executable, args, working_dir)` (no progress) or `run_tool_with_progress(executable, args, working_dir, on_stdout, on_stderr)` — the latter spawns the child via `std::thread::scope`, splits stdout/stderr on `\n` **or** `\r` (so CR-overwriting progress lines from ffmpeg/7-Zip surface as discrete events), and caps each captured stream at 1 MB. Both convert non-zero exits into `ProcessFailed`.

The output struct's `output_path` is empty after either helper; each converter is expected to set it from `request.output_path` before returning (see [src-tauri/src/converter/image.rs](src-tauri/src/converter/image.rs) and [src-tauri/src/converter/video.rs](src-tauri/src/converter/video.rs)).

### Progress reporting

`ProgressUpdate { stage: Starting|Running|Finishing, progress: Option<f32> (0.0–1.0), message: Option<String> }` is the wire format. Converters receive a `&dyn ProgressReporter` and call `progress.report(ProgressUpdate::running(Some(ratio), Some(label)))`. The `ConverterRegistry::convert` wrapper auto-emits `Starting` before dispatch and `Finishing` after success — converters only need to emit `Running` updates.

Each tool has a different progress contract:
- **ffmpeg** ([video.rs](src-tauri/src/converter/video.rs)): parse `Duration: HH:MM:SS.MS` from stderr to get total, then `time=HH:MM:SS.MS` from progress lines for current. Falls back to indeterminate (`progress: None`) when duration is unknown.
- **ImageMagick** ([image.rs](src-tauri/src/converter/image.rs)): `-monitor` writes `<stage>[<file>]: N of M` to stderr. Parse `N`/`M` for ratio.
- **7-Zip** ([archive.rs](src-tauri/src/converter/archive.rs)): `-bsp1` redirects progress to stderr, `-bso0` silences regular output. Lines look like ` 42% file.bin` — parse the leading `NN%`.
- **Pandoc** ([document.rs](src-tauri/src/converter/document.rs)): no native progress, emits a single indeterminate `running` update at start.

All four parsers dedup by integer percent bucket so the channel doesn't get spammed with sub-1% updates. To plumb progress to JS, the `convert_file` Tauri command wraps the incoming `Channel<ProgressUpdate>` in a `FnReporter` and passes it through.

### Resource resolution: dev vs bundled

`ConverterContext::from_app` first looks for `<resource_dir>/resources` (bundled app), then falls back to `CARGO_MANIFEST_DIR/resources` (dev). The integration test and dev tests both use `from_dev_resources()`, which is why running them requires the actual `ffmpeg.exe`, `magick.exe`, etc. to be checked out under [src-tauri/resources/](src-tauri/resources/). Those binaries are not in npm/cargo deps — they are committed (or expected to exist) on disk.

### Frontend structure

[src/App.tsx](src/App.tsx) owns the top-level state (selected tool, selected file, conversion status, last output) and passes it down to [src/components/ConverterPanel.tsx](src/components/ConverterPanel.tsx). The tool catalog (categories, formats, descriptions) is data-driven from [src/data/tools.ts](src/data/tools.ts). Shared types live in [src/types.ts](src/types.ts). The four `ToolCategory` values (`video`, `image`, `document`, `archive`) all have working Rust converters in [src-tauri/src/converter/](src-tauri/src/converter/). The archive converter is **compress-only**: it accepts any input file and produces a zip/7z/tar containing that file — it does not extract or convert between archive formats.

### File-drop quirk

`ConverterPanel.handleDrop` reads `file.path` from the dropped `File` object — this is a Tauri-specific extension that only exists when the app is running inside a Tauri webview, not in `pnpm dev` alone. Drag-and-drop tested through plain `vite` will report "没有拿到文件路径" (no file path). The drop area also accepts clicks to open a native file picker via `tauri-plugin-dialog`, which works regardless of webview.

### Capabilities

[src-tauri/capabilities/default.json](src-tauri/capabilities/default.json) grants `core:default`, `opener:default` + `opener:allow-reveal-item-in-dir`, and `dialog:default` + `dialog:allow-open` + `dialog:allow-save`. New plugin features that touch the OS will need their permission added here, or Tauri will reject the invoke at runtime with a permission-denied error.
