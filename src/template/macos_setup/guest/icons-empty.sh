#!/bin/sh
# Empty the store of finished icons, so that no blank picture of an icon that
# was drawn too late stays on the disk (cards #3645 and #3729). With the word
# "again" the programs that use it start again, and the Dock asks for each
# icon anew. macOS keeps some folders from root and makes others again at
# once, so what counts is the end: no picture from before in the store that
# all users share.
# check-shell-paths: no-errexit macOS refuses some folders, and the next try and the look at what is left must still run.
store=/Library/Caches/com.apple.iconservices.store
mark=$(mktemp /private/var/tmp/icons.XXXXXX) || exit 1
[ -n "$mark" ] && [ -f "$mark" ] || exit 1
sleep 1
old() { find "$store" -type f ! -newer "$mark" 2>/dev/null | grep -q .; }
for try in 1 2 3; do
    rm -rf "$store" 2>/dev/null
    find /private/var/folders -maxdepth 5 \
        \( -name 'com.apple.iconservices*' -o -name 'com.apple.dock.iconcache' \) \
        -prune -exec rm -rf {} + 2>/dev/null
    old || break
    sleep 2
done
end=0
old && end=3
rm -f "$mark"
if [ "$1" = again ]; then
    killall iconservicesagent iconservicesd 2>/dev/null
    killall Dock 2>/dev/null
fi
exit $end
