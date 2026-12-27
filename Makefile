.PHONY: install install-local install-rapl-udev install-resctrl-mount doctor skill help

RAPL_GROUP ?= $(shell id -gn "$${SUDO_USER:-$$USER}")
RAPL_ENERGY := /sys/class/powercap/intel-rapl:0/energy_uj
RESCTRL_DIR := /sys/fs/resctrl
RESCTRL_UNIT := /etc/systemd/system/sys-fs-resctrl.mount

install:
	git pull --ff-only
	$(MAKE) install-local $(if $(filter 1,$(FORCE_RAPL_UDEV)),FORCE_RAPL_UDEV=1) $(if $(filter 1,$(FORCE_RESCTRL)),FORCE_RESCTRL=1)

install-local:
	bash scripts/install.sh $(if $(BIND),--bind "$(BIND)") $(if $(filter 1,$(NO_LINGER)),--no-linger)
	@flags=""; \
	if [ "$(FORCE_RAPL_UDEV)" = "1" ] || ( [ -e "$(RAPL_ENERGY)" ] && [ ! -r "$(RAPL_ENERGY)" ] ); then flags="$$flags --rapl"; fi; \
	if [ "$(FORCE_RESCTRL)" = "1" ] || ( [ -d "$(RESCTRL_DIR)" ] && ( [ ! -f "$(RESCTRL_UNIT)" ] || [ ! -d "$(RESCTRL_DIR)/mon_data" ] ) ); then flags="$$flags --resctrl"; fi; \
	if [ -n "$$flags" ]; then \
		if [ -t 0 ] && command -v sudo >/dev/null 2>&1; then \
			echo "Applying host telemetry setup (single sudo prompt):$$flags"; \
			sudo bash scripts/setup-host-telemetry.sh $$flags --group "$(RAPL_GROUP)" \
				|| echo "Hint: run 'make install-rapl-udev' and/or 'make install-resctrl-mount'."; \
		else \
			case "$$flags" in *--rapl*) echo "Hint: run 'make install-rapl-udev' to enable CPU power (PkgWatt/CorWatt) telemetry.";; esac; \
			case "$$flags" in *--resctrl*) echo "Hint: run 'make install-resctrl-mount' to mount resctrl persistently for L3 cache telemetry.";; esac; \
		fi; \
	fi

install-rapl-udev:
	sudo bash scripts/setup-host-telemetry.sh --rapl --group "$(RAPL_GROUP)"

install-resctrl-mount:
	sudo bash scripts/setup-host-telemetry.sh --resctrl

doctor:
	"$${HOME}/.local/bin/visualis" doctor

skill:
	@cat skills/visualis/SKILL.md

help:
	@echo "Targets:"
	@echo "  make install                Pull updates, install/restart source, setup RAPL/resctrl once if missing"
	@echo "  make install-local          Same as install, without git pull"
	@echo "  make install-rapl-udev      Install or reinstall /etc/udev/rules.d/99-rapl-read.rules (1 sudo call)"
	@echo "  make install-resctrl-mount  Install persistent $(RESCTRL_UNIT) and mount now (1 sudo call)"
	@echo "  make doctor                 Run visualis doctor"
	@echo "  make skill                  Print the bundled producer skill"
	@echo ""
	@echo "Options (for install / install-local):"
	@echo "  BIND=IP:PORT                First-install listener address"
	@echo "  NO_LINGER=1                 Skip loginctl enable-linger"
	@echo "  FORCE_RAPL_UDEV=1           Force reinstall of the RAPL udev rule"
	@echo "  FORCE_RESCTRL=1             Force reinstall of sys-fs-resctrl.mount"
