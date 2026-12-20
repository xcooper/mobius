SHELL:=bash
DOCKER:=docker
IMAGE:=mobius-test:latest
.PHONY=clean docker-build docker-run

clean:
	$(DOCKER) rmi --force $(IMAGE)
	rm -rf ./target

docker-build:
	mkdir -p ./target/
	cp ~/.config/mobius/config.toml ./target/
	$(DOCKER) build --tag $(IMAGE) .

docker-run: docker-build
	$(DOCKER) run --rm -it $(IMAGE)
