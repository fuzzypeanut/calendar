#!/usr/bin/env bash
# Platform compatibility (pinned suite manifest plus a scheduled run against the latest platform).
#   bash tests/compat.sh [pinned|latest] [all|service|browser]
#     pinned   against the platform commit pinned in compat/suite.json (default)
#     latest   against the newest platform: its latest v* release tag, else main
#     service  Rust unit tests, the storage check, the signed manifest against the platform schema, and the
#              service suite against the platform's Authorization and Audit
#     browser  the Calendar module in Chromium with the test-only Shell request fixture (tests/browser.mjs)
# Everything runs in pinned containers; the host needs only Docker (with Compose), bash, git and tar.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
mode=${1:-pinned}
suites=${2:-all}
rust=rust@sha256:c0a38f5662afdb298898da1d70b909af4bda4e0acff2dc52aea6360a9b9c6956
suite() { sed -n "s/.*\"$1\": \"\([^\"]*\)\".*/\1/p" compat/suite.json | head -1; }
repository=$(suite repository)
pinned=$(suite commit)
sdk_pin=$(sed -n 's/^fuzzypeanut-sdk = .*rev = "\([0-9a-f]*\)".*/\1/p' Cargo.toml)
design_pin=$(sed -n 's/^ARG FP_PLATFORM_COMMIT=\([0-9a-f]*\)$/\1/p' Web.Dockerfile)
work=$(mktemp -d "${TMPDIR:-/tmp}/fp-calendar-compat.XXXXXXXX")
tag="fp-calendar-compat-$(basename "$work" | cut -d . -f 2 | tr '[:upper:]' '[:lower:]')"
built=()
cleanup() {
    if ((${#built[@]})); then docker image rm "${built[@]}" >/dev/null 2>&1 || true; fi
    rm -rf -- "$work" 2>/dev/null || docker run --rm --network none -v "$work:/work" --entrypoint sh "$rust" -c 'rm -rf /work/* /work/.[!.]*' || true
    rm -rf -- "$work" 2>/dev/null || true
}
trap cleanup EXIT
step() { printf '\n== %s\n' "$*"; }
case "$suites" in all|service|browser) ;; *) echo "usage: bash tests/compat.sh [pinned|latest] [all|service|browser]" >&2; exit 2 ;; esac

case "$mode" in
    pinned)
        commit=$pinned
        [[ "$sdk_pin" == "$pinned" && "$design_pin" == "$pinned" ]] || {
            echo "FAIL Cargo.toml pins the SDK at $sdk_pin and Web.Dockerfile the design system at $design_pin,"
            echo "     but compat/suite.json pins the platform at $pinned"; exit 1; }
        echo "PASS the SDK and design-system pins match the suite manifest ($pinned)" ;;
    latest)
        latest=$(git ls-remote --tags --refs "$repository" 'v*' | sed 's|.*refs/tags/||' | sort -V | tail -1)
        if [[ -n "$latest" ]]; then
            # An annotated tag's peeled entry (^{}) names its commit; a lightweight tag names it directly.
            commit=$(git ls-remote "$repository" "refs/tags/$latest" "refs/tags/$latest^{}" | sort -k2 | tail -1 | cut -f1)
        else
            latest=main
            commit=$(git ls-remote "$repository" refs/heads/main | cut -f1)
        fi
        echo "Latest platform: $latest at $commit (pinned: $pinned)" ;;
    *) echo "usage: bash tests/compat.sh [pinned|latest] [all|service|browser]" >&2; exit 2 ;;
esac
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || { echo "FAIL could not resolve the platform commit"; exit 1; }

step "Dependency boundary"
# PRD 0052 acceptance 3: no path, submodule or relative-copy dependency on the platform repository.
if grep -nE '(^|[{ ,])path *=' Cargo.toml || grep -nE '"(file|link):' package.json || [[ -e .gitmodules ]] \
    || [[ -e components ]] || [[ -e design-system ]]; then
    echo "FAIL Calendar must not depend on platform source by path, copy or submodule"; exit 1
fi
echo "PASS no path, file or submodule dependencies and no copied platform source"

step "Platform $commit"
git init -q "$work/platform"
git -C "$work/platform" fetch -q --depth 1 "$repository" "$commit"
git -C "$work/platform" -c advice.detachedHead=false checkout -q FETCH_HEAD
echo "PASS fetched the platform at $commit"
export FP_PLATFORM_DIR="$work/platform"

mkdir "$work/src" "$work/cargo-home" "$work/dist"
tar --exclude=./.git --exclude=./target --exclude=./node_modules --exclude=./dist -cf - . | tar -x -C "$work/src"
if [[ "$commit" != "$sdk_pin" ]]; then
    sed -i "s|^\(fuzzypeanut-sdk = .*rev = \"\)[0-9a-f]*\"|\1$commit\"|" "$work/src/Cargo.toml"
    docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/cargo -v "$work/cargo-home:/cargo" -v "$work/src:/src" -w /src \
        "$rust" cargo update -q -p fuzzypeanut-sdk
fi

if [[ "$suites" == all || "$suites" == service ]]; then
    step "Build Calendar against the platform's SDK and design system at $commit"
    docker build -q -t "$tag-calendar" "$work/src" >/dev/null
    built+=("$tag-calendar")
    docker build -q --target artifact --build-arg "FP_PLATFORM_COMMIT=$commit" -f "$work/src/Web.Dockerfile" \
        -t "$tag-web" "$work/src" >/dev/null
    built+=("$tag-web")
    cid=$(docker create "$tag-web" none)
    docker cp "$cid:/dist/." "$work/dist/"
    docker rm "$cid" >/dev/null
    # Disposable Dockerfile copies bound the platform builds' parallelism without changing their release builds.
    for service in authorization audit; do
        awk '{print} /^FROM .* AS .*$/ {print "ENV CARGO_BUILD_JOBS=4"}' "$work/platform/components/$service/Dockerfile" \
            >"$work/$service.Dockerfile"
        docker build -q -f "$work/$service.Dockerfile" -t "$tag-$service" "$work/platform/components/$service" >/dev/null
        built+=("$tag-$service")
    done
    echo "PASS built the Calendar service and module and the platform's Authorization and Audit at $commit"

    step "Rust unit tests"
    docker build -q --target test "$work/src" >/dev/null
    echo "PASS Calendar unit tests with the SDK at $commit"

    step "Storage: migrations, scoped range overlap and exclusive all-day ends in PostgreSQL"
    bash tests/run-storage.sh

    step "Signed manifest against the platform's schema and the Contacts lookup contract"
    FP_TEST_DIST="$work/dist" bash tests/manifest.sh

    step "Service suite against Authorization, Audit and the PostgreSQL deployment at $commit"
    CALENDAR_IMAGE="$tag-calendar" CALENDAR_AUTHORIZATION_IMAGE="$tag-authorization" CALENDAR_AUDIT_IMAGE="$tag-audit" \
        CALENDAR_INCREMENT_TWO=1 CALENDAR_GROUP_TEST=1 CALENDAR_INCREMENT_THREE=1 CALENDAR_MAIL_TEST=1 \
        CALENDAR_INTERCHANGE_TEST=1 CALENDAR_SUBSCRIPTION_TEST=1 CALENDAR_DAV_TEST=1 \
        bash tests/run-service.sh
fi

if [[ "$suites" == all || "$suites" == browser ]]; then
    step "Browser suite with the design system at $commit"
    # The browser target type-checks and builds the module, then runs tests/browser.mjs in Chromium against it.
    if ! BUILDKIT_PROGRESS=plain docker build --target browser --build-arg "FP_PLATFORM_COMMIT=$commit" \
        -f "$work/src/Web.Dockerfile" -t "$tag-browser" "$work/src" >"$work/browser.log" 2>&1; then
        tail -80 "$work/browser.log"; echo "FAIL Calendar browser suite"; exit 1
    fi
    built+=("$tag-browser")
    grep -E 'svelte-check found|Calendar Chromium fixture passed' "$work/browser.log" | sed 's/^#[0-9]* [0-9.]* //' || true
    echo "PASS Calendar browser suite"
fi

step "Regression tests (tests/compat)"
count=0
for test in tests/compat/*.sh; do
    [[ -e "$test" ]] || continue
    FP_PLATFORM_COMMIT="$commit" FP_COMPAT_MODE="$mode" bash "$test"
    echo "PASS $test"
    count=$((count + 1))
done
echo "PASS $count compatibility regression tests"

echo
echo "NOT RUN installation of a released Calendar by a released platform (Registry admission with its required"
echo "        Contacts dependency, controller reconcile): neither has published a release yet (PRD 0040, PRD 0052 R-5 and R-6)."
printf '\nCompatibility checks (%s) passed against platform %s (%s).\n' "$suites" "$commit" "$mode"
