#!/bin/sh
# Whether the window for the type of the keyboard is through: its program has
# ended, and macOS has the type of a keyboard.
set -eu
if ps -axwwo comm | grep -q '/KeyboardSetupAssistant$'; then exit 1; fi
defaults read /Library/Preferences/com.apple.keyboardtype keyboardtype
