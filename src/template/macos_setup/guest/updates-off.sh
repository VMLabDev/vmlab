#!/bin/sh
# Turn the automatic updates of macOS off: no search, no download and no
# installation by itself. The settings stay on the disk, and System Settings
# shows them. The code is 0 when the guest reads all of them back as off.
set -eu
file=/Library/Preferences/com.apple.SoftwareUpdate
for key in AutomaticCheckEnabled AutomaticDownload AutomaticallyInstallMacOSUpdates \
    ConfigDataInstall CriticalUpdateInstall; do
    defaults write "$file" "$key" -bool false
    [ "$(defaults read "$file" "$key")" = 0 ]
done
