.PHONY: build test clippy package app install dmg clean

build:
	./scripts/build.sh

test:
	./scripts/test.sh

clippy:
	cargo clippy --workspace --all-targets

package:
	./scripts/package_app.sh

app: package

install: package

dmg:
	./scripts/package_release.sh

clean:
	cargo clean
	rm -rf build dist
