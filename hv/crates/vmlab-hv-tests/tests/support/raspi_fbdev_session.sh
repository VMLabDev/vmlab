set -eu

# This runs inside the disposable S1 overlay. The stock image selects a
# Wayland session. Launch its packaged X11 session on the firmware framebuffer
# directly, since logind does not classify an fbdev-only seat as graphical.
cat > /etc/X11/ro7-fbdev.conf <<'EOF'
Section "Device"
    Identifier "Firmware framebuffer"
    Driver "fbdev"
    Option "fbdev" "/dev/fb0"
EndSection
Section "Screen"
    Identifier "Firmware screen"
    Device "Firmware framebuffer"
EndSection
Section "ServerFlags"
    Option "AutoAddGPU" "off"
EndSection
EOF

systemctl mask --runtime --now lightdm.service
cookie=$(mcookie)
runuser -u pi -- xauth -f /home/pi/.Xauthority add :0 . "$cookie"
# xinit starts Xorg as root for the VT and fbdev, then runs the session as pi.
systemd-run --quiet --unit=ro7-desktop --setenv=XAUTHORITY=/home/pi/.Xauthority \
    /usr/bin/xinit /usr/sbin/runuser -u pi /usr/bin/dbus-run-session /usr/bin/startx-rpd \
    -- /usr/lib/xorg/Xorg :0 vt7 -nolisten tcp -auth /home/pi/.Xauthority \
    -config /etc/X11/ro7-fbdev.conf
until pgrep -u pi -x lxpanel-pi >/dev/null; do
    if ! systemctl is-active --quiet ro7-desktop; then
        journalctl -u ro7-desktop -b --no-pager >&2
        exit 1
    fi
    sleep 1
done
cat /sys/class/graphics/fb0/name
grep 'FBDEV(0): using /dev/fb0' /var/log/Xorg.0.log
