#!/usr/bin/env bash
set -euo pipefail

# Reproducible workspace release build + Android APK build helper for Bifrost (Linux / macOS).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
ANDROID_DIR="${REPO_ROOT}/android"

SKIP_RUST=0
SKIP_TESTS=0
SKIP_ANDROID=0
ANDROID_BUILD_TYPE="Release"

for arg in "$@"; do
    case "${arg}" in
        --skip-rust)
            SKIP_RUST=1
            ;;
        --skip-tests)
            SKIP_TESTS=1
            ;;
        --skip-android)
            SKIP_ANDROID=1
            ;;
        --debug-apk)
            ANDROID_BUILD_TYPE="Debug"
            ;;
        -h|--help)
            cat <<'EOF'
Usage: ./scripts/build-all.sh [options]

Builds the Rust workspace in release mode, runs workspace tests, and assembles the Android APK.

Options:
  --skip-rust      Skip building and testing the Rust workspace.
  --skip-tests     Skip running `cargo test --workspace`.
  --skip-android   Skip building the Android APK.
  --debug-apk      Build `:app:assembleDebug` instead of `:app:assembleRelease`.
  -h, --help       Show this help message.
EOF
            exit 0
            ;;
        *)
            echo "Unknown option: ${arg}" >&2
            exit 1
            ;;
    esac
done

ARTIFACTS=()

if [[ "${SKIP_RUST}" -eq 0 ]]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Error: 'cargo' not found in PATH. Install Rust via https://rustup.rs first." >&2
        exit 1
    fi

    echo "==> Building Rust workspace (release)..."
    (cd "${REPO_ROOT}" && cargo build --release --workspace)
    if [[ -f "${REPO_ROOT}/target/release/bifrost-desktop" ]]; then
        ARTIFACTS+=("Desktop binary: ${REPO_ROOT}/target/release/bifrost-desktop")
    fi

    if [[ "${SKIP_TESTS}" -eq 0 ]]; then
        echo "==> Running Rust workspace tests..."
        (cd "${REPO_ROOT}" && cargo test --workspace)
    fi
fi

if [[ "${SKIP_ANDROID}" -eq 0 ]]; then
    if [[ ! -x "${ANDROID_DIR}/gradlew" ]]; then
        if [[ -f "${ANDROID_DIR}/gradlew" ]]; then
            chmod +x "${ANDROID_DIR}/gradlew"
        else
            echo "Error: Gradle wrapper not found at ${ANDROID_DIR}/gradlew" >&2
            exit 1
        fi
    fi

    if [[ "${ANDROID_BUILD_TYPE}" == "Debug" ]]; then
        GRADLE_TASK=":app:assembleDebug"
        VARIANT_DIR="debug"
    else
        GRADLE_TASK=":app:assembleRelease"
        VARIANT_DIR="release"
    fi

    echo "==> Building Android APK (${GRADLE_TASK})..."
    (cd "${ANDROID_DIR}" && ./gradlew "${GRADLE_TASK}" --no-daemon)

    APK_OUT_DIR="${ANDROID_DIR}/app/build/outputs/apk/${VARIANT_DIR}"
    if [[ -d "${APK_OUT_DIR}" ]]; then
        while IFS= read -r apk_file; do
            ARTIFACTS+=("Android APK:    ${apk_file}")
        done < <(find "${APK_OUT_DIR}" -maxdepth 1 -name '*.apk' | sort)
    fi
fi

echo ""
echo "Bifrost build-all completed successfully!"
if [[ "${#ARTIFACTS[@]}" -gt 0 ]]; then
    echo "Artifacts:"
    for item in "${ARTIFACTS[@]}"; do
        echo "  - ${item}"
    done
fi
