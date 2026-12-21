# Visualis

Visualis collects experiment measurements and displays live and archived results.
A producer writes immutable JSON files to a local spool. The source daemon serves
them to the central server, which persists history in SQLite before acknowledging receipt.

[Explore the dashboard gallery](https://hipotures.github.io/visualis/web/gallery/) with three synthetic experiments.

- [Install the source and CLI](docs/installation.md)
- [Instrument an experiment with the Visualis skill](skills/visualis/SKILL.md)
- [Protocol, schemas and examples](protocol/README.md)
- [Build and test the Rust workspace](crates/README.md)
- [Configure the central server](crates/visualis-server/README.md)
- [Run the gallery locally](web/gallery/README.md)
- [HomeStack image preflight](deploy/homestack/README.md)

The live interface and static gallery share the [renderer](web/renderer/README.md)
and local assets in web/. No frontend build is required.

See [LICENSE](LICENSE). Third-party licenses are in web/vendor/.
