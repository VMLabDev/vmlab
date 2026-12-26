#!/bin/sh
# Whether the program that asks for the type of the USB keyboard runs.
# Without -ww, ps cuts its path off.
set -eu
ps -axwwo comm | grep -q '/KeyboardSetupAssistant$'
