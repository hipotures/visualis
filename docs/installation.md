# Compute host installation

Start with the [producer skill](../skills/visualis/SKILL.md) and
[protocol](../protocol/README.md). Build the [Rust workspace](../crates/README.md),
run [visualis-source](../crates/visualis-source/README.md) beside the experiment and connect
it to [visualis-server](../crates/visualis-server/README.md). Only the central application
uses the [HomeStack image](../.homestack/README.md).

On Linux compute hosts, install or update the source daemon with:

```bash
make install
```

This updates the checkout, installs and starts the source daemon, installs
the protocol validator and `visualis` CLI, and installs the producer
skill for agents. The central server stays in HomeStack. The first-install
listener defaults to `0.0.0.0:8790` (all IPv4 interfaces). Use
`make install BIND=192.168.1.10:8790` with the host's actual private IP to
skip the first-install listener prompt.

```bash
visualis doctor
visualis --skill
visualis spool
visualis sandbox --secs 30 --interval-ms 1000
visualis validate definition.json measurement.json
```

Run `make install-rapl-udev` once on Linux hosts to grant read access to
`powercap` RAPL `energy_uj` for CPU `PkgWatt`/`CorWatt` telemetry without
running `visualis-source` as root.

See the [source installation instructions](../crates/visualis-source/README.md#install-on-a-compute-host).
