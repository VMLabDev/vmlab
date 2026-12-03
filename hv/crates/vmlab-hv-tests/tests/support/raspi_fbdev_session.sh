set -eu

# This runs inside the disposable S1 overlay. The stock image selects a
# Wayland session. Start its packaged Raspberry Pi Desktop on X instead.
cat > /etc/X11/ro7-fbdev.conf <<'EOF'
Section "Device"
    Identifier "Firmware framebuffer"
    Driver "fbdev"
    Option "fbdev" "/dev/fb0"
EndSection
EOF
cat > /etc/lightdm/lightdm.conf <<'EOF'
[Seat:*]
xserver-command=/usr/lib/xorg/Xorg -config /etc/X11/ro7-fbdev.conf
autologin-user=pi
autologin-session=rpd-x
EOF
systemctl restart lightdm
until pgrep -u pi -x lxpanel-pi >/dev/null; do
    systemctl is-active --quiet lightdm
    sleep 1
done
cat /sys/class/graphics/fb0/name
grep 'FBDEV(0): using /dev/fb0' /var/log/Xorg.0.log
