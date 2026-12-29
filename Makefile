APP_BUNDLE := build/Glint.app
MACOSX_DEPLOYMENT_TARGET ?= 13.0
CODESIGN_IDENTITY ?= -

.PHONY: test lint build core app run clean

test: core
	cargo test --workspace
	cd macos && swift test

lint:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings

core:
	MACOSX_DEPLOYMENT_TARGET=$(MACOSX_DEPLOYMENT_TARGET) cargo build --release -p glint-ffi

build: core
	cd macos && swift build -c release

app: build
	@set -euo pipefail; \
	BIN_DIR="$$(cd macos && swift build -c release --show-bin-path)"; \
	rm -rf "$(APP_BUNDLE)"; \
	mkdir -p "$(APP_BUNDLE)/Contents/MacOS" "$(APP_BUNDLE)/Contents/Resources"; \
	cp "$$BIN_DIR/Glint" "$(APP_BUNDLE)/Contents/MacOS/Glint"; \
	cp macos/Info.plist.in "$(APP_BUNDLE)/Contents/Info.plist"; \
	codesign --force --deep --sign "$(CODESIGN_IDENTITY)" "$(APP_BUNDLE)"

run: app
	-pkill -x Glint 2>/dev/null
	open "$(APP_BUNDLE)"

clean:
	cargo clean
	cd macos && swift package clean
	rm -rf build
