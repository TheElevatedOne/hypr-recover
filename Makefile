# hypr-recover: build, test and install.
#   make                 build the release binary
#   make test            unit tests
#   make test-nested     crash a throwaway Hyprland, see tests/nested.sh
#   make install         install to $(DESTDIR)$(PREFIX); run `make` first
PREFIX ?= /usr/local
DESTDIR ?=
UNITDIR ?= $(PREFIX)/lib/systemd/user
CARGO ?= cargo

bin = target/release/hypr-recover
share = $(DESTDIR)$(PREFIX)/share
doc = $(share)/doc/hypr-recover

.PHONY: build test test-nested completions install uninstall clean

build:
	$(CARGO) build --release --locked

test:
	$(CARGO) test --locked

test-nested: build
	tests/nested.sh

# Regenerate the completion scripts after changing the command line.
completions: build
	$(bin) completions bash > completions/hypr-recover.bash
	$(bin) completions zsh > completions/_hypr-recover
	$(bin) completions fish > completions/hypr-recover.fish

install:
	install -Dm755 $(bin) $(DESTDIR)$(PREFIX)/bin/hypr-recover
	install -d $(DESTDIR)$(UNITDIR)
	sed 's|@BINDIR@|$(PREFIX)/bin|' data/hypr-recover.service.in > $(DESTDIR)$(UNITDIR)/hypr-recover.service
	chmod 644 $(DESTDIR)$(UNITDIR)/hypr-recover.service
	install -Dm644 completions/hypr-recover.bash $(share)/bash-completion/completions/hypr-recover
	install -Dm644 completions/_hypr-recover $(share)/zsh/site-functions/_hypr-recover
	install -Dm644 completions/hypr-recover.fish $(share)/fish/vendor_completions.d/hypr-recover.fish
	install -Dm644 data/config.example.toml $(doc)/config.example.toml
	install -Dm644 data/autostart.lua $(doc)/autostart.lua

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/hypr-recover
	rm -f $(DESTDIR)$(UNITDIR)/hypr-recover.service
	rm -f $(share)/bash-completion/completions/hypr-recover
	rm -f $(share)/zsh/site-functions/_hypr-recover
	rm -f $(share)/fish/vendor_completions.d/hypr-recover.fish
	rm -rf $(doc)

clean:
	$(CARGO) clean
