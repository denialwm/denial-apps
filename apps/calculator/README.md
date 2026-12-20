# Calculator

A calculator for Denial phones, drawn with GPUI and Denial's mobile
materials. Written by coffeecode, with the exact arithmetic and the
scientific keypad by Travis Geisinger, in
[coffeecode3d/denial-look-apps](https://github.com/coffeecode3d/denial-look-apps),
and brought here with their history and their permission.

- Exact arithmetic: constructive reals after Hans-J. Boehm's "Small-Data
  Computing: Correct Calculator Arithmetic" (CACM 2017) and "Towards an API
  for the Real Numbers" (PLDI 2020), in `src/reals/`. `(1/3)*3` is 1,
  `sqrt(17)^2` is 17, `e^(i*pi)+1` is 0, and complex numbers work
  throughout (`sqrt(-1)`, `i^i`, `ln(-1)`).
- A live result under what is typed, with operator precedence, parentheses,
  percent, unary signs and implicit multiplication.
- Standard and Scientific keypads: RAD and DEG, INV, trigonometry and its
  inverses, square root, powers, `ln`, `log`, `pi`, `e`, `i` and `Ans`. The
  keypad reshapes for portrait and landscape.
- The result scrolls sideways to more digits (wheel, the arrow buttons or
  the keyboard), and an exact form such as `= 1/3` or `= √2` shows beside
  it when there is one.
- History of the last 60 calculations, kept in
  `$XDG_STATE_HOME/denial-calculator/history.json` (usually
  `~/.local/state/denial-calculator/history.json`). Tap an entry to use its
  result again, or clear the list.
- Keyboard: digits, operators, Enter, Backspace, Escape, the clipboard
  (Ctrl+C, Ctrl+X, Ctrl+V), Ctrl+H for the history, Ctrl+M or F2 for the
  keypad, Ctrl+D or F3 for degrees, Ctrl+I or F4 for INV, and `\` commands
  such as `\pi`, `\sqrt` and `\sin`.
- Follows Denial's settings and wallpaper accent while open.

The window takes `--fullscreen`.

## Building

`cargo run --release -p calculator` on the computer. Phones get it as
`denial-app-calculator` from Phonewave's `denial-apps` recipe, with the other
apps (see the top-level README).

## Icon

`org.denialwm.Calculator.png` is coffeecode's own drawing, made in Yaru's
style for this app, under the app's license.
