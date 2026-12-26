#!/bin/sh
# Bring the window for the type of the keyboard to the front for the user $1.
set -eu
launchctl asuser 501 sudo -u "$1" open /System/Library/CoreServices/KeyboardSetupAssistant.app
