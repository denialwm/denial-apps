# Calculator

A calculator for Denial phones, drawn with GPUI and Denial's mobile
materials.

<img src="../../docs/icons/calculator.png" width="72" alt="Calculator icon">

- A safe expression evaluator with operator precedence, parentheses,
  decimals, unary minus and percent, plus a live result above the keypad.
- Tap-friendly keypad that reshapes for portrait and landscape, with a clear
  (AC) key, sign toggle, parentheses pair, backspace and equals.
- History of the last 60 calculations, saved to
  `$XDG_STATE_HOME/denial-calculator/history.json` (usually
  `~/.local/state/denial-calculator/history.json`). Tap an entry to reuse its
  result, or clear the list from the history sheet.
- Keyboard support for digits, operators, parentheses, percent, Enter, equals,
  Backspace/Delete and Escape.
- Live appearance: follows Denial's settings and wallpaper accent while open.

![Calculator](../../docs/screenshots/calculator.png)

## Running

```sh
cargo run --release -p calculator-gpui
```

The window takes `--fullscreen`.

## Installing on a phone

```sh
install -Dm755 target/release/calculator-gpui /usr/lib/calculator-gpui/calculator-gpui
install -Dm644 packaging/io.github.coffeecode3d.Calculator.desktop \
  /usr/share/applications/io.github.coffeecode3d.Calculator.desktop
install -Dm644 packaging/io.github.coffeecode3d.Calculator.png \
  /usr/share/icons/hicolor/512x512/apps/io.github.coffeecode3d.Calculator.png
gtk-update-icon-cache -f /usr/share/icons/hicolor
update-desktop-database /usr/share/applications
```

On Arch Linux ARM, `denial-look-apps` in `packaging/arch/` packages this and
the other apps into a pacman repository (see the top-level README).
