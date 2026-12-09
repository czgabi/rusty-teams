# gpui-pre 0.3.8 patches

Upstream: crates.io `gpui-pre 0.3.8`. Wired in via `[patch.crates-io]` in the root `Cargo.toml`. `examples/`, `tests/` and `docs/` are left out; their `[[example]]` and `[[test]]` targets are removed from `Cargo.toml`.

## Changed files

| File | Change | Why |
|---|---|---|
| `src/text_system/line.rs` | `paint_line` and `paint_line_background` place each wrapped line from its leftmost glyph (`segment_left_edges`) instead of its first glyph | Right-to-left runs come back from shaping in visual order over the unwrapped line, so a wrapped Arabic line started off its own right edge and overflowed (GitHub issue 64) |
| `src/elements/div.rs` | `ActiveTooltip`, `set_tooltip_on_window` and `register_tooltip_mouse_handlers` are `pub` instead of `pub(crate)` | The message text elements in `app-ui-kit` show a link's URL in a tooltip on hover, with the same delay and hide rules as `InteractiveText` |
| `src/text_system/line.rs` | `paint_line` skips a color emoji glyph whose run color is fully transparent | Color glyphs are drawn without the run color, so text hidden with a transparent color still showed its emoji; the message text in `app-ui-kit` hides emoji it draws again at picture size |
| `src/window.rs`, `src/elements/div.rs`, `src/elements/list.rs` | `Window::mark_scrollable(HitboxId)` (prepaint) and `Window::scrollable_at(Point)`; a `div` with `overflow: scroll` and room to scroll, and a `list` with a max scroll offset, mark their hitbox; reused frame ranges carry the marks over | middle-click autoscroll in `app-ui-kit` starts only over a scroll view that can scroll, like Chromium, with no per-view code |
| `src/window.rs` | a keystroke an interceptor (`cx.intercept_keystrokes`) consumed no longer reaches the first key listener on the focus path | the key that ends middle-click autoscroll is consumed, as in Chromium, instead of also running a shortcut (Escape closing a reply, Enter sending) |
