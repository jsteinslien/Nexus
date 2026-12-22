# Nexus

Nexus is an offline desktop app for tracking issues, features, and milestones in Git. Link tasks to source code and Markdown headings, then commit the plan alongside the implementation.

![Moving a Waypoint issue to In progress, opening the card, and following its link to the elevation specification](assets/readme/issue-workflow.gif)

## Quick start

### Windows

Download `nexus-windows-x86_64.zip` from **Releases** and extract it. Open `nexus.exe` and select **Open folder**, or run the following in PowerShell from the extracted directory.

```powershell
.\nexus.exe "C:\code\my-app"
.\nexus-validate.exe "C:\code\my-app"
```

To build from source, install stable Rust for x64 MSVC and Visual Studio Build Tools with **Desktop development with C++** and the Windows SDK. Run `cargo build --release --locked --bins` from the checkout. The executables are in `target\release\`.

### Linux

Download `nexus-linux-x86_64.tar.gz` from **Releases**, extract it, and run `./nexus` from the extracted directory. The desktop app needs X11 or Wayland and Vulkan.

To build from source, install stable Rust 1.95+, a C/C++ toolchain, pkg-config, and development headers for OpenSSL and libxkbcommon (`libssl-dev`, `libxkbcommon-dev`, and `libxkbcommon-x11-dev` on Debian and Ubuntu).

Run these commands from the Nexus checkout. Replace `~/code/my-app` with your project path.

```sh
scripts/install.sh
nexus ~/code/my-app
```

The installer adds a desktop launcher and puts all three binaries in `~/.local/bin`. To uninstall, run `scripts/install.sh --uninstall`.

## Plan work in Git

On first open, confirm initialization to create `.nexus/`. Each item has its own JSON file. Commit this directory to share the plan. Nexus reloads it when you switch branches or edit files externally.

Group tasks under a feature and assign it to a milestone. **Copy context** collects the selected item, its place in the plan, and linked docs and code for the clipboard.

![The Elevation profile feature with acceptance criteria, five tasks, and a link to the Offline navigation milestone](assets/readme/feature.png)

## Anchor a task to code

In **Code**, select part of a declaration, enter a task title, and press **Enter**. Nexus uses Tree-sitter to identify declarations in the [supported languages](#supported-languages). Creating a task leaves the source file unchanged.

Choose **⋯ → Open code** to return to the declaration. In this example, `elevationProfile` moved from line 12 to line 14. If a rename breaks the link, select the new declaration and choose **Re-anchor**.

![Nexus highlighting the anchored elevationProfile function on lines 14–29 of elevation.ts](assets/readme/code-anchor.png)

## Supported languages

Nexus chooses the language from the file extension, ignoring case.

| Language | File types | Anchorable declarations |
| --- | --- | --- |
| JavaScript, JSX | `.js` `.jsx` `.mjs` `.cjs` | Functions, classes, methods, components such as `const App = () => …` (including `memo` and `forwardRef`), object-literal functions, CommonJS exports, top-level constants |
| TypeScript, TSX | `.ts` `.tsx` `.mts` `.cts` | Everything in JavaScript, plus interfaces, type aliases, enums, namespaces, `declare` and overload signatures |
| Python | `.py` `.pyw` `.pyi` | Functions, classes, methods (including decorated ones), module constants, `type` aliases |
| C | `.c` | Functions, structs, unions, enums, typedefs, file-scope variables and prototypes, macros |
| C++ | `.cpp` `.cc` `.cxx` `.c++` `.h` `.hh` `.hpp` `.hxx` `.h++` `.ipp` `.tpp` `.inl` | Everything in C, plus classes, methods (including out-of-class `Foo::bar` definitions), templates, namespaces, `using` aliases |
| Rust | `.rs` | Functions, structs, enums, unions, traits, `impl` blocks, modules, type aliases, constants, statics, macros |

Nexus parses `.h` headers as C++, which also handles C headers.

The Code view also highlights JSON, TOML, YAML, Markdown, Bash, CSS, HTML, Go, and Java. In those and all other file types, a task links to the exact selected text, so the link breaks when lines above it change.

## Command-line tools

```sh
nexus-init ~/code/my-app             # Initialize an existing directory
nexus-validate ~/code/my-app         # Check files, IDs, links, and relationships
nexus-validate --json ~/code/my-app  # Emit a machine-readable report
```

Both tools default to the current directory. The validator returns `0` for success or warnings, `1` for validation errors, and `2` for usage errors. See `.nexus/README.md` for the file format and `.nexus/schema/` for JSON Schemas.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+K or Ctrl+P | Find an item, file, document, or command |
| Ctrl+1 through Ctrl+6 | Open Overview, Issues, Features, Roadmap, Docs, or Code |
| Ctrl+N | Create an item in the current list |
| Ctrl+F | Filter the current list |
| Ctrl+S | Save changes, from any view |
| Up and Down | Move through the current list, board, or file tree |
| Enter | Open the selected item as a full page, or save and continue when asked about unsaved changes |
| Esc | Dismiss the active panel or notice, or close an unchanged item |
| Ctrl+B | Show or hide the sidebar |
| Ctrl+Q | Quit |

## Development

Nexus uses Rust and GPUI. Run from source with `cargo run --locked -- ~/code/my-app`. Run `cargo test --locked` for core and headless GUI tests.

CI builds both platforms on pushes and pull requests to `main`. A new tag on a commit reachable from `main` publishes both archives, `SHA256SUMS`, and `nexus-source.tar.gz` after the checks pass. The source archive includes the locked dependencies for offline builds.

## License

Copyright © 2026 Jonathan Steinslien. You may redistribute and modify Nexus under the [GNU GPL v3.0 or later](LICENSE) (`GPL-3.0-or-later`). Nexus comes without warranty. Binary releases include third-party licenses and attributions in `THIRD-PARTY.txt`.
