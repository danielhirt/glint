UNAME_S := $(shell uname -s)

.PHONY: test lint build core app run install clean

ifeq ($(UNAME_S),Darwin)

APP_BUNDLE := build/Glint.app
INSTALL_DIR ?= /Applications
MACOSX_DEPLOYMENT_TARGET ?= 13.0
CODESIGN_IDENTITY ?= -

test: core
	cargo test --workspace
	cd macos && swift test

lint:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings

core:
	MACOSX_DEPLOYMENT_TARGET=$(MACOSX_DEPLOYMENT_TARGET) cargo build --release -p glint-ffi

build: core
	cd macos && swift build -c release -Xlinker -dead_strip -Xswiftc -cross-module-optimization

app: build
	@set -euo pipefail; \
	BIN_DIR="$$(cd macos && swift build -c release --show-bin-path)"; \
	rm -rf "$(APP_BUNDLE)"; \
	mkdir -p "$(APP_BUNDLE)/Contents/MacOS" "$(APP_BUNDLE)/Contents/Resources"; \
	cp "$$BIN_DIR/Glint" "$(APP_BUNDLE)/Contents/MacOS/Glint"; \
	strip -x "$(APP_BUNDLE)/Contents/MacOS/Glint"; \
	cp macos/Info.plist.in "$(APP_BUNDLE)/Contents/Info.plist"; \
	codesign --force --deep --sign "$(CODESIGN_IDENTITY)" "$(APP_BUNDLE)"

run: app
	@if pkill -x Glint 2>/dev/null; then \
		for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do \
			pgrep -x Glint >/dev/null 2>&1 || break; \
			sleep 0.1; \
		done; \
	fi
	open -n "$(APP_BUNDLE)"

install: app
	@set -euo pipefail; \
	if pkill -x Glint 2>/dev/null; then \
		for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do \
			pgrep -x Glint >/dev/null 2>&1 || break; \
			sleep 0.1; \
		done; \
	fi; \
	rm -rf "$(INSTALL_DIR)/Glint.app"; \
	cp -R "$(APP_BUNDLE)" "$(INSTALL_DIR)/Glint.app"
	open -n "$(INSTALL_DIR)/Glint.app"

clean:
	cargo clean
	cd macos && swift package clean
	rm -rf build

else

LINUX_BIN := linux/target/release/glint
INSTALL_DIR ?= $(HOME)/.local/bin
DESKTOP_DIR ?= $(HOME)/.local/share/applications

test:
	cargo test --workspace
	cargo test --manifest-path linux/Cargo.toml

lint:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo fmt --manifest-path linux/Cargo.toml -- --check
	cargo clippy --manifest-path linux/Cargo.toml --all-targets -- -D warnings

core:
	cargo build --release -p glint-core

build:
	cargo build --release --manifest-path linux/Cargo.toml

app: build

run: build
	@"$(LINUX_BIN)" quit 2>/dev/null || true
	@for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do \
		pgrep -x glint >/dev/null 2>&1 || break; \
		sleep 0.05; \
	done
	nohup "$(LINUX_BIN)" open >/dev/null 2>&1 &

install: build
	@set -euo pipefail; \
	"$(LINUX_BIN)" quit 2>/dev/null || true; \
	for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do \
		pgrep -x glint >/dev/null 2>&1 || break; \
		sleep 0.05; \
	done; \
	mkdir -p "$(INSTALL_DIR)" "$(DESKTOP_DIR)"; \
	install -m 755 "$(LINUX_BIN)" "$(INSTALL_DIR)/glint"; \
	sed "s|^Exec=glint |Exec=$(INSTALL_DIR)/glint |" linux/glint.desktop.in > "$(DESKTOP_DIR)/glint.desktop"

clean:
	cargo clean
	cargo clean --manifest-path linux/Cargo.toml
	rm -rf build

endif
