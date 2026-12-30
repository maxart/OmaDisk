.PHONY: all test install uninstall

all:
	cargo build --locked --release --target-dir target

test:
	cargo fmt --all --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo test --locked --all-targets

install:
	./install.sh

uninstall:
	./install.sh --uninstall
