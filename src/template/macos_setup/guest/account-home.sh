#!/bin/sh
# The home of $1, with the preferences of
# src/template/bootstrap/macos-firstboot.sh: a first login lands on the
# desktop.
set -eu
createhomedir -c -u "$1"
mkdir -p "/Users/$1/Library/Preferences"
p=/Users/$1/Library/Preferences/com.apple.SetupAssistant
for key in DidSeeCloudSetup DidSeePrivacy DidSeeSiriSetup DidSeeTouchIDSetup DidSeeScreenTime \
    DidSeeAppearanceSetup DidSeeAccessibility DidSeeActivationLock DidSeeTrueTonePrivacy DidSeeApplePaySetup \
    DidSeeAvatarSetup DidSeeLockdownMode DidSeeIntelligence DidSeeTermsOfAddress DidSeeWallpaper \
    DidSeeSoftwareUpdate SkipFirstLoginOptimization; do
    defaults write "$p" "$key" -bool true
done
defaults write "$p" LastSeenCloudProductVersion "$(sw_vers -productVersion)"
defaults write "$p" LastSeenBuddyBuildVersion "$(sw_vers -buildVersion)"
defaults write "$p" LastPrivacyBundleVersion -string 2
chown -R "$1:staff" "/Users/$1"
touch /var/db/.AppleSetupDone
chown root:wheel /var/db/.AppleSetupDone
