#!/bin/bash
# Build verification script for ASUS Armoury Crate Linux

set -e

echo "======================================"
echo "ASUS Armoury Crate Linux Build Test"
echo "======================================"
echo ""

# Check Rust installation
if ! command -v cargo &> /dev/null; then
    echo "❌ Error: cargo not found. Please install Rust."
    exit 1
fi

echo "✓ Rust installation found"
rustc --version
cargo --version
echo ""

echo "Running cargo check for common and daemon crates..."
cargo check -p asus-armoury-common -p asus-armoury-daemon
echo "✓ Core check passed!"
echo ""

echo "Running cargo clippy for common and daemon crates..."
cargo clippy -p asus-armoury-common -p asus-armoury-daemon -- -D warnings
echo "✓ Core linting passed!"
echo ""

echo "Running cargo test for common and daemon crates..."
cargo test -p asus-armoury-common -p asus-armoury-daemon
echo "✓ Core tests passed!"
echo ""

echo "Checking for GTK4 / libadwaita development libraries..."
if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists 'gtk4 >= 4.10' 'libadwaita-1 >= 1.4'; then
    echo "✓ GTK4 and libadwaita development libraries found"
    echo ""

    echo "Running cargo check for GUI crate..."
    cargo check -p asus-armoury-gui
    echo "✓ GUI check passed!"
    echo ""

    echo "Running cargo clippy for GUI crate..."
    cargo clippy -p asus-armoury-gui -- -D warnings
    echo "✓ GUI linting passed!"
    echo ""

    echo "Running full workspace tests..."
    cargo test --workspace
    echo "✓ Workspace tests passed!"
else
    echo "⚠️  Skipping GUI build/check and full workspace test: gtk4 >= 4.10 and libadwaita-1 >= 1.4 development libraries (pkg-config) are not installed."
fi

echo ""
echo "Running cargo fmt check..."
if cargo fmt -- --check 2>&1; then
    echo "✓ Formatting check passed!"
else
    echo "⚠️  Code formatting issues found."
    echo "Run 'cargo fmt' to fix formatting."
fi

echo ""
echo "======================================"
echo "Build verification complete!"
echo "======================================"
echo ""
echo "Next steps:"
echo "  1. Install GTK4 >= 4.10 and libadwaita-1 >= 1.4 development libraries (if building GUI)"
echo "  2. Run 'cargo build --release' to build full application"
echo "  3. Run 'sudo ./scripts/install.sh' to install"
echo ""
