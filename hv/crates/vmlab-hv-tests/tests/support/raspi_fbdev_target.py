"""Paint a target on the running X desktop and acknowledge input events."""

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gtk

window = Gtk.Window(type=Gtk.WindowType.POPUP)
window.set_default_size(160, 120)
window.set_position(Gtk.WindowPosition.CENTER_ALWAYS)
window.add_events(Gdk.EventMask.POINTER_MOTION_MASK | Gdk.EventMask.BUTTON_PRESS_MASK)
clicked = False


def draw(_window, context):
    context.set_source_rgb(0, int(clicked), int(not clicked))
    context.paint()


def mapped(widget, _event):
    _, x, y = widget.get_window().get_origin()
    print(f"target {x + 80} {y + 60}", flush=True)


def motion(_widget, event):
    if abs(event.x - 80) <= 3 and abs(event.y - 60) <= 3:
        print("motion", flush=True)


def click(widget, event):
    global clicked
    if event.button == 1 and abs(event.x - 80) <= 3 and abs(event.y - 60) <= 3:
        clicked = True
        widget.queue_draw()


window.connect("draw", draw)
window.connect("map-event", mapped)
window.connect("motion-notify-event", motion)
window.connect("button-press-event", click)
window.show_all()
Gtk.main()
