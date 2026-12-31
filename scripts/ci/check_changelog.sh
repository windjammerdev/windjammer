#!/usr/bin/env bash
# CHANGELOG entry for the workspace version. The same commands as the changelog-check job of .github/workflows/test.yml
# (no argument) and the "Validate CHANGELOG is publish-ready" step of its publish-dryrun job (--publish-ready), kept as one
# script so a lane (scripts/ci/jobs/) runs them too.
cd "$(dirname "$0")/../.."
WORKSPACE_VERSION=$(grep '^version = "' Cargo.toml | head -1 | sed 's/version = "\(.*\)"/\1/')

if [ "${1:-}" = "--publish-ready" ]; then
  if ! grep -q "## \[$WORKSPACE_VERSION\]" CHANGELOG.md; then
    echo "❌ No CHANGELOG.md entry for version $WORKSPACE_VERSION"
    echo "This WILL block publishing to crates.io."
    exit 1
  fi

  if grep -q "## \[$WORKSPACE_VERSION\].*In Progress" CHANGELOG.md; then
    echo "⚠️  CHANGELOG entry for $WORKSPACE_VERSION is 'In Progress' — update with release date before tagging"
  else
    echo "✅ CHANGELOG.md entry for $WORKSPACE_VERSION is publish-ready"
  fi
  exit 0
fi

if [ -z "$WORKSPACE_VERSION" ]; then
  echo "❌ Could not find version in Cargo.toml"
  exit 1
fi

echo "📦 Workspace version: $WORKSPACE_VERSION"

if [ ! -f CHANGELOG.md ]; then
  echo "❌ CHANGELOG.md not found"
  exit 1
fi

if ! grep -q "## \[$WORKSPACE_VERSION\]" CHANGELOG.md; then
  echo "❌ No CHANGELOG.md entry for version $WORKSPACE_VERSION"
  echo ""
  echo "Add an entry like this to the top of CHANGELOG.md:"
  echo ""
  echo "  ## [$WORKSPACE_VERSION] - $(date +%Y-%m-%d)"
  echo "  ### Changed"
  echo "  - Description of changes"
  echo ""
  exit 1
fi

if grep -q "## \[$WORKSPACE_VERSION\] - In Progress" CHANGELOG.md; then
  echo "⚠️  CHANGELOG.md entry for $WORKSPACE_VERSION is marked 'In Progress'"
  echo "Update it with the release date before publishing:"
  echo "  ## [$WORKSPACE_VERSION] - $(date +%Y-%m-%d)"
  echo ""
  echo "This is allowed for PRs but will block publish."
fi

echo "✅ CHANGELOG.md has entry for version $WORKSPACE_VERSION"

# Fragments in changelog.d/ are folded into CHANGELOG.md at release (scripts/wj/changelog_collect.wj); a malformed one
# would break that step, so it is validated here. Fails closed when fragments exist and no wj can run the check:
# this checkout's release binary first, else `wj` (or $WJ).
if ls changelog.d/*.md 2>/dev/null | grep -qv 'README.md'; then
  if [ -x ./target/release/wj ]; then
    WJ_BIN=./target/release/wj
  elif command -v "${WJ:-wj}" >/dev/null 2>&1; then
    WJ_BIN="${WJ:-wj}"
  else
    echo "❌ changelog.d/ has fragments but neither ./target/release/wj nor '${WJ:-wj}' exists to validate them (set WJ=/path/to/wj)"
    exit 1
  fi
  "$WJ_BIN" run scripts/wj/changelog_collect.wj --check || exit 1
fi
