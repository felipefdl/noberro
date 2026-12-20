#!/bin/sh
# Xcode Cloud runs this after it clones the repository. The Xcode project and the Info.plist files are generated
# from project.yml and never committed, so the build has nothing to open until this has run.
set -eu

cd "$CI_PRIMARY_REPOSITORY_PATH/apple"

HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 brew install xcodegen

# Signing is per machine (see Config.xcconfig); here the machine is Xcode Cloud's, signing for its team.
printf 'DEVELOPMENT_TEAM = %s\n' "$CI_TEAM_ID" > Local.xcconfig

xcodegen generate --quiet
