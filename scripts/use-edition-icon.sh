#!/usr/bin/env sh
# Puts the icon of the release's edition in place of the emblem, before the app is built:
#   x.0.0 (a major version)  icon/editions/original, the first icon
#   x.y.0 (a minor version)  icon/editions/portrait, Himeko's portrait
#   x.y.z (a patch)          the emblem, as committed: nothing changes
# Usage, from the repository's root: sh scripts/use-edition-icon.sh <version>
# The release workflow runs it; it changes macos/AppIcon.png and windows/AppIcon.ico in the
# working tree, which is not to be committed.
set -eu
version="${1:?usage: scripts/use-edition-icon.sh <version>}"
case "$version" in
    *.0.0) edition=original ;;
    *.0) edition=portrait ;;
    *) edition= ;;
esac
if [ -z "$edition" ]; then
    echo "$version: the emblem"
    exit 0
fi
cp "icon/editions/$edition/AppIcon.png" macos/AppIcon.png
cp "icon/editions/$edition/AppIcon.ico" windows/AppIcon.ico
echo "$version: the $edition icon"
