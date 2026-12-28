# Visualis

Use English for all repository content. Use protocol/README.md as the
wire contract; use skills/visualis/SKILL.md for producers. Reuse
the existing The Mechanics distribution and shared ECharts renderer.
No Python, Node build pipeline, per-experiment dashboard backend, JSONL append,
or private deployment values in the repository.

For the Rust runtime follow the component README files, the existing
frontier-dash/cwc-dash patterns, and the HomeStack service authoring skill.
Implement and verify before activating a manifest or releasing an OCI image;
never invent measured resources. Ordinary commits do not publish an OCI image.
GitHub Pages publishes only the static allowlist. Do not copy live archives
or credentials into it automatically.

Review changes, run focused schema/renderer/runtime checks as applicable,
record unverified claims and commit and push completed work through the normal
repository workflow. No force pushes or history rewrites.

After image-changing work (server, its dependencies, embedded UI or runtime
image files), run the isolated HomeStack image preflight and verify the
checks. Release from clean, pushed main with scripts/tag-image.sh after
previewing --dry-run, or explicitly update deploy/homestack/release-version.txt
for a remote release gated by the same runtime checks and OCI preflight. Never overwrite an existing version. Changes only to
manifests, documentation, tests, tooling or CI do not require a release.

The central server is for a trusted private network with authenticated Pangolin
exposure. Do not introduce a second application login, admin token, or API key.
Keep the source transport authentication separate from the central user interface.

Use web/assets/shell.js and web/assets/shell.css for the shared application shell on
the public demo and the live server. Keep branding, theme
controls and navigation markup in that shared code; do not fork their styles.

## Skill versioning

Whenever you edit the body of `skills/visualis/SKILL.md`, update the YAML
frontmatter `version` field to `"YYYY-MM-DD.N (<body-sha8>)"` (increment `N`
for multiple changes on the same UTC date; reset to `1` on a new date).
`<body-sha8>` is the first 8 lowercase hex characters of SHA-256 over the
markdown body strictly after the closing `---` line of the frontmatter (changing
`version:` itself does not affect this hash):
`awk 'BEGIN{fm=0} fm<2 && $0=="---"{fm++; next} fm>=2{print}' skills/visualis/SKILL.md | sha256sum | cut -c1-8`.
`tests/installer/check-source-installer.sh` checks that the declared hash
matches the actual body hash. Enable the auto-bump hook once per clone with
`git config core.hooksPath .githooks` (`.githooks/pre-commit` updates `version`
and re-stages `skills/*/SKILL.md` automatically when the body hash changes).
