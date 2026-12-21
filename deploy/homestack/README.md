# HomeStack release and local preflight

Build from the repository root with rootless Podman and cgroup v2.
Use the same Containerfile for both targets so Cargo's locked musl build is
shared. Only the server target is published. The fixture runs a disposable
source in the server's private network namespace for the duration of the test.

```sh
podman build --platform linux/amd64 --target fixture -t localhost/visualis:fixture -f deploy/homestack/Containerfile .
podman build --platform linux/amd64 -t localhost/visualis:preflight -f deploy/homestack/Containerfile .
deploy/homestack/verify-image.sh localhost/visualis:preflight localhost/visualis:fixture
```

The check uses a fresh volume, a generated source transport key, loopback-only random port and
synthetic data. A short-lived helper has NET_ADMIN only inside the disposable
server network namespace to interrupt its HTTP self-probe. The service itself
needs no added capabilities. The script checks health, status, ingestion,
source outage, load, shutdown and volume reuse. CI uses OCI=docker.

After checks on clean, pushed main, preview with `scripts/tag-image.sh --dry-run`.
Run `scripts/tag-image.sh` to push the next annotated vX.Y.Z
tag. The first release starts at 1.0.0. Manual HomeStack image workflow runs
publish dev-<commit> only. Ordinary branch pushes never publish an image.
Runtime checks and image verification precede publication, and CI refuses to
overwrite tags. On first publication check package visibility in GHCR.
If anonymous pull fails because the package is private, make it public and
verify the existing tag using a clean Docker configuration. Never move a tag.

See [the runtime and resource record](../../.homestack/README.md).

For an explicitly requested remote release, create or update `release-version.txt` on
main to a new numeric version. The image workflow runs the runtime checks and
isolated OCI preflight before publishing an immutable image, verifies anonymous
pull, and records the matching annotated Git tag. Ordinary commits do not release images.
