gpui_platform_linux: Bindings such as `alt-shift-1` now fire on X11 and Wayland
when loaded with `KeyBinding::load`. They are stored and shown as the character
Shift types on the active layout, such as `alt-!`. Load them again in
`App::on_keyboard_layout_change`: on Wayland the first layout arrives after the
app starts.
