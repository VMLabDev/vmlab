"""Paint a target on the running X desktop and acknowledge input events."""

import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gtk

window = Gtk.Window(type=Gtk.WindowType.POPUP)
window.set_default_size(160, 120)
window.set_position(Gtk.WindowPosition.CENTER_ALWAYS)
window.add_events(Gdk.EventMask.BUTTON_PRESS_MASK)
style = Gtk.CssProvider()
style.load_from_data(
    b"window { background-color: #0000ff; } "
    b"window.clicked { background-color: #00ff00; }"
)
window.get_style_context().add_provider(style, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)


def mapped(widget, _event):
    _, x, y = widget.get_window().get_origin()
    print(f"target {x + 80} {y + 60}", flush=True)


def click(widget, event):
    if event.button == 1 and abs(event.x - 80) <= 3 and abs(event.y - 60) <= 3:
        widget.get_style_context().add_class("clicked")


window.connect("map-event", mapped)
window.connect("button-press-event", click)
window.show_all()
Gtk.main()
