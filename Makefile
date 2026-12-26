.PHONY: install install-local install-rapl-udev doctor skill help

RAPL_RULE := /etc/udev/rules.d/99-rapl-read.rules
RAPL_GROUP ?= $(shell id -gn "$${SUDO_USER:-$$USER}")
RAPL_ENERGY := /sys/class/powercap/intel-rapl:0/energy_uj
RAPL_RULE_LINE = ACTION=="add|change", SUBSYSTEM=="powercap", KERNEL=="intel-rapl:*", RUN+="/bin/sh -c '\''chgrp $(RAPL_GROUP) /sys%p/energy_uj && chmod 0440 /sys%p/energy_uj'\''"

install:
	git pull --ff-only
	$(MAKE) install-local $(if $(filter 1,$(FORCE_RAPL_UDEV)),FORCE_RAPL_UDEV=1)

install-local:
	bash scripts/install.sh $(if $(BIND),--bind "$(BIND)") $(if $(filter 1,$(NO_LINGER)),--no-linger)
	@if [ "$(FORCE_RAPL_UDEV)" = "1" ]; then \
		$(MAKE) install-rapl-udev; \
	elif [ -e "$(RAPL_ENERGY)" ] && [ ! -r "$(RAPL_ENERGY)" ]; then \
		if [ -t 0 ] && command -v sudo >/dev/null 2>&1; then \
			echo "RAPL energy_uj is not readable; installing $(RAPL_RULE) (requires sudo once)..."; \
			$(MAKE) install-rapl-udev || echo "Hint: run 'make install-rapl-udev' to enable CPU power (PkgWatt/CorWatt) telemetry."; \
		else \
			echo "Hint: run 'make install-rapl-udev' to enable CPU power (PkgWatt/CorWatt) telemetry."; \
		fi; \
	fi

install-rapl-udev:
	@printf '%s\n' '$(RAPL_RULE_LINE)' | sudo sh -c 'cat > "$(RAPL_RULE)" && udevadm control --reload-rules && udevadm trigger --subsystem-match=powercap --action=change && udevadm settle'

doctor:
	"$${HOME}/.local/bin/visualis" doctor

skill:
	@cat skills/visualis/SKILL.md

help:
	@echo "Targets:"
	@echo "  make install              Pull updates, install/restart source, auto-install RAPL rule if missing"
	@echo "  make install-local        Same as install, without git pull"
	@echo "  make install-rapl-udev    Install or reinstall $(RAPL_RULE) (uses sudo)"
	@echo "  make doctor               Run visualis doctor"
	@echo "  make skill                Print the bundled producer skill"
	@echo ""
	@echo "Options (for install / install-local):"
	@echo "  BIND=IP:PORT              First-install listener address"
	@echo "  NO_LINGER=1               Skip loginctl enable-linger"
	@echo "  FORCE_RAPL_UDEV=1         Force reinstall of the RAPL udev rule"
