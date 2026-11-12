# FunSync Player (`funsync-player-rs`) Agent Guidelines

## Build & Test Environment

- `cargo` and `rustc` are provided via Nix; run build/test commands inside `nix-shell`:
  - `nix-shell --run "cargo test"`
  - `nix-shell --run "cargo build"`
  - `nix-shell --run "cargo build --release"` (launched by `./run.sh`)

## UI Icons, Unicode & Font Constraints (CRITICAL)

`eframe` / `egui` `0.29` uses `epaint` + `ab_glyph` with bundled fonts (`Ubuntu-Light`, `NotoEmoji-Regular`, `emoji-icon-font`, `Hack-Regular`). Unsupported characters render as missing-glyph tofu boxes (`□`). Follow these rules strictly whenever adding or modifying UI strings, buttons, tabs, badges, tooltips, or log/toast icons:

1. **NEVER use Variation Selectors (`U+FE0F`, `U+FE0E`) or ZWJ (`U+200D`)**
   - `epaint`'s `invisible_char()` list does **not** include `U+FE0E`/`U+FE0F`, so emojis like `⚙️`, `⚠️`, `ℹ️`, `⌨️`, `🛠️`, `⏱️`, `🖥️`, `🎛️`, `▶️`, `◀️` render a `□` box right next to the symbol.
   - Always strip the variation selector (use plain `⚙`, `⚠`, `ℹ`, `⌨`, `🛠`, `⏱`, `🖥`).
   - ZWJ sequences do not combine in `epaint` and render as separate glyphs.

2. **Only use glyphs supported by BOTH `Proportional` and `Monospace` default fonts**
   - Do **not** use newer Unicode emojis or symbols missing from `egui`'s bundled fonts (known broken ones in `Proportional`: `→`, `➔`, `▾`, `▼`, `●`, `✓`, `✎`, `🎛`, `🛑`, `🟢`, `🟡`, `🟠`, `🧠`, `🧹`, `🤖`, `🎚`, `✕`).
   - Do **not** rely on color emoji glyphs (`🟢`, `🟡`, `🟠`, `🔴`) to convey color: `ab_glyph` rasterizes monochrome outlines in the text's foreground color. Use `•` (or `ui.painter()` vector shapes) with explicit `Color32` instead.

3. **Verified Safe Symbols (`Proportional` & `Monospace`)**
   - Settings / Tools: `⚙`, `🔧`, `🛠`, `⌨`, `⏱`, `🖥`, `🎨`, `✨`, `⚡`, `🔌`
   - Status / Alerts: `•`, `⚠`, `ℹ`, `✅`, `✔`, `❌`, `⛔`
   - Playback / Controls: `▶`, `◀`, `⏸`, `⏹`, `⏭`, `⏮`, `⏩`, `⏪`, `🔁`, `🔀`, `⛶`, `🔊`, `🔉`, `🔇`
   - Navigation / Actions: `🔍`, `📁`, `📂`, `🏠`, `🎬`, `📋`, `📌`, `🔒`, `🗑`, `✏`, `↺`, `➕`, `⬆`, `⬇`, `🔻`, `➡`, `›`, `»`, `↗`, `×`, `±`

4. **Mandatory Verification**
   - `ui::theme::tests::test_audit_all_source_non_ascii_glyphs` scans all non-comment lines in `src/**/*.rs` against `egui::epaint::text::Fonts` with `FontDefinitions::default()`.
   - Run `nix-shell --run "cargo test"` after any UI string or icon change and verify that all tests pass without failures.
