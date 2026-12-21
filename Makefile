.PHONY: install install-local doctor skill

install:
	git pull --ff-only
	$(MAKE) install-local

install-local:
	bash scripts/install.sh $(if $(BIND),--bind "$(BIND)") $(if $(filter 1,$(NO_LINGER)),--no-linger)

doctor:
	"$${HOME}/.local/bin/visualis" doctor

skill:
	@cat skills/visualis/SKILL.md
