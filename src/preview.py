"""Non-interactive dictation overlay; read transient draft lines on stdin."""
import os
import sys

import gi

layer_shell = sys.argv[1:] == ["--layer-shell"]
version = "4.0" if layer_shell else "3.0"
gi.require_version("Gtk", version)
gi.require_version("Gdk", version)
from gi.repository import Gdk, GLib, Gtk, Pango

if layer_shell:
    import cairo
    gi.require_foreign("cairo")
    gi.require_version("Gtk4LayerShell", "1.0")
    from gi.repository import Gtk4LayerShell as LayerShell

    Gtk.init()
    if not LayerShell.is_supported():
        sys.exit("vtd: compositor does not support the native preview")
    window = Gtk.Window(title="VTD live preview")
    LayerShell.init_for_window(window)
    LayerShell.set_namespace(window, "vtd-preview")
    LayerShell.set_layer(window, LayerShell.Layer.OVERLAY)
    LayerShell.set_anchor(window, LayerShell.Edge.TOP, True)
    LayerShell.set_margin(window, LayerShell.Edge.TOP, 24)
    LayerShell.set_keyboard_mode(window, LayerShell.KeyboardMode.NONE)
    window.connect("realize", lambda w: w.get_surface().set_input_region(cairo.Region()))
else:
    if not Gtk.init_check()[0]:
        sys.exit(1)
    window = Gtk.Window(type=Gtk.WindowType.POPUP, title="VTD live preview")
    window.set_accept_focus(False)
    window.set_focus_on_map(False)

window.set_decorated(False)
frame = Gtk.Frame()
if layer_shell:
    window.set_child(frame)
else:
    window.add(frame)
label = Gtk.Label(label="Listening…")
label.set_name("vtd-preview")
if layer_shell:
    label.set_wrap(True)
    label.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
else:
    label.set_line_wrap(True)
    label.set_line_wrap_mode(Pango.WrapMode.WORD_CHAR)
label.set_ellipsize(Pango.EllipsizeMode.START)
label.set_lines(3)
label.set_xalign(0)
if layer_shell:
    frame.set_child(label)
else:
    frame.add(label)
style = Gtk.CssProvider()
style.load_from_data(b"#vtd-preview { color: #fff; background: #242424; padding: 10px 16px; }")
label.get_style_context().add_provider(style, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
if layer_shell:
    label.set_width_chars(55)
    label.set_max_width_chars(55)
    window.present()
else:
    display = Gdk.Display.get_default()
    _, x, y = display.get_default_seat().get_pointer().get_position()
    area = display.get_monitor_at_point(x, y).get_workarea()
    width = min(520, area.width - 24)
    label.set_size_request(width, -1)
    window.move(area.x + (area.width - width) // 2, area.y + 24)
    window.show_all()
    window.get_window().set_pass_through(True)

loop = GLib.MainLoop()

pending = bytearray()


def receive(fd, _condition):
    data = os.read(fd, 4096)
    if not data:
        loop.quit()
        return GLib.SOURCE_REMOVE
    pending.extend(data)
    end = pending.rfind(b"\n")
    if end >= 0:
        start = pending.rfind(b"\n", 0, end) + 1
        text = pending[start:end].decode("utf-8", errors="replace")
        del pending[:end + 1]
        label.set_text(text or "Listening…")
    if len(pending) > 4096:
        loop.quit()
        return GLib.SOURCE_REMOVE
    return GLib.SOURCE_CONTINUE


GLib.io_add_watch(sys.stdin.fileno(), GLib.PRIORITY_DEFAULT, GLib.IO_IN | GLib.IO_HUP, receive)
loop.run()
