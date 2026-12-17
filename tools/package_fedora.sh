#!/usr/bin/env bash
# Builds fyle in release mode and packages the binary as a Fedora RPM in
# dist/fedora. An interim setup; see packaging/fedora/fyle.spec.

set -euo pipefail

repo_root=$(git rev-parse --show-toplevel)
cd "$repo_root"

spec=packaging/fedora/fyle.spec
version=$(sed -nE 's/^version = "([^"]+)"$/\1/p' Cargo.toml | head -n 1)
spec_version=$(sed -nE 's/^Version:[[:space:]]+([^[:space:]]+)$/\1/p' "$spec")
if [[ -z "$version" || "$version" != "$spec_version" ]]; then
    echo "error: Cargo version '$version' and RPM version '$spec_version' disagree" >&2
    exit 1
fi

# CHANGELOG.md is the only changelog; the RPM %changelog is written from it.
packager="Jan Pipek <janpipek@users.noreply.github.com>"
if ! grep -qE "^## ${version//./\\.} - [0-9]{4}-[0-9]{2}-[0-9]{2}$" CHANGELOG.md; then
    echo "error: CHANGELOG.md has no '## $version - YYYY-MM-DD' entry" >&2
    exit 1
fi

missing=()
for package in rpm-build desktop-file-utils; do
    rpm -q "$package" >/dev/null 2>&1 || missing+=("$package")
done
if ((${#missing[@]})); then
    echo "error: missing packaging tools; install them with:" >&2
    echo "  sudo dnf install ${missing[*]}" >&2
    exit 1
fi

if ! git diff --quiet HEAD; then
    echo "warning: the working tree differs from HEAD; the package includes those changes" >&2
fi

cargo build --release --locked

work_dir=$(mktemp -d "${TMPDIR:-/tmp}/fyle-rpm.XXXXXX")
trap 'rm -rf "$work_dir"' EXIT
top_dir="$work_dir/rpmbuild"
mkdir -p "$top_dir"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS,TMP}
cp -p target/release/fyle packaging/linux/io.github.janpipek.fyle.desktop \
    LICENSE README.md "$top_dir/SOURCES/"

# Turns "## 1.2.3 - 2026-01-31" headings into "* Sat Jan 31 2026 <packager> - 1.2.3-1"
# and keeps the "- " lines below them, with a blank line between releases.
rpm_changelog() {
    local line heading_version heading_date separator=""
    while IFS= read -r line; do
        if [[ "$line" =~ ^##\ ([^ ]+)\ -\ ([0-9-]+)$ ]]; then
            heading_version=${BASH_REMATCH[1]}
            heading_date=$(LC_ALL=C date -d "${BASH_REMATCH[2]}" '+%a %b %d %Y')
            printf '%s' "$separator"
            echo "* $heading_date $packager - $heading_version-1"
            separator=$'\n'
        elif [[ "$line" == "- "* ]]; then
            echo "$line"
        fi
    done < <(sed -n '/^## /,$p' CHANGELOG.md)
}
work_spec="$top_dir/SPECS/fyle.spec"
{
    sed '/^%changelog$/q' "$spec"
    rpm_changelog
} >"$work_spec"

rpmbuild -bb "$work_spec" \
    --define "_topdir $top_dir" \
    --define "_tmppath $top_dir/TMP"

output_dir="$repo_root/dist/fedora"
mkdir -p "$output_dir"
rm -f "$output_dir"/*.rpm
mapfile -t built < <(find "$top_dir/RPMS" -type f -name '*.rpm' | sort)
if ((${#built[@]} == 0)); then
    echo "error: rpmbuild produced no packages" >&2
    exit 1
fi
install -m 0644 "${built[@]}" "$output_dir/"

if command -v rpmlint >/dev/null; then
    rpmlint "$output_dir"/*.rpm || true
fi

echo "Fedora package written to $output_dir:"
printf '  %s\n' "${built[@]##*/}"
