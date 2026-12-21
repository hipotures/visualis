# Visualis

Visualis collects experiment measurements and displays live and archived results.
A producer writes immutable JSON files to a local spool. The source daemon serves
them to the central server, which persists history in SQLite before acknowledging receipt.

[Open the interactive demo](https://hipotures.github.io/visualis/) to explore 15 public flip-graph searches across three sessions.

- [Install the source and CLI](docs/installation.md)
- [Instrument an experiment with the Visualis skill](skills/visualis/SKILL.md)
- [Protocol, schemas and examples](protocol/README.md)
- [Build and test the Rust workspace](crates/README.md)
- [Configure the central server](crates/visualis-server/README.md)
- [Preview the demo locally and inspect data sources](demo/README.md)
- [HomeStack image preflight](deploy/homestack/README.md)

The demo and live server share the same interface, [renderer](web/renderer/README.md)
and local assets in web/. No frontend build is required.

See [LICENSE](LICENSE). Third-party licenses are in web/vendor/.
