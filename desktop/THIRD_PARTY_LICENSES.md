# Third-Party Licenses

The desktop app incorporates MIT-licensed components:

1. **libghostty-vt** (`third-party/libghostty-vt/`, `desktop/src/terminal/ghostty/vendor/ghostty-vt.wasm`)
   - Copyright (c) Mitchell Hashimoto & Ghostty contributors — MIT License (see `third-party/libghostty-vt/LICENSE`).
2. **Ghostty WASM browser surface & build script** (`desktop/src/terminal/ghostty/{runtime,core,renderer,surface,keyCodes}.ts`, `desktop/scripts/build-libghostty-wasm.sh`)
   - Adapted from `pingdotgg/t3code` (Copyright (c) Ping Labs, Inc. — MIT License).
3. **Symbols Nerd Font Mono** (`desktop/src/terminal/ghostty/fonts/SymbolsNerdFontMono-Regular.woff2`)
   - MIT License (Nerd Fonts).
4. **Lobe Icons** provider and harness logos (`desktop/src/assets/providers/*.svg`)
   - Copied unchanged from `@lobehub/icons-static-svg` 1.107.0. Copyright (c) 2023 LobeHub — MIT License (see `desktop/src/assets/providers/LICENSE`). The logos are trademarks of their owners and identify their models only.
