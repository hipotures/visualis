# Visualis on HomeStack

One unprivileged application LXC, one local volume, and authenticated HTTPS
access through Pangolin at visualis.<deployment-domain>. No authentication bypass
paths are declared. Pangolin is the external access-control boundary;
the central server has no application login or API access key. Do not expose
its port directly to the Internet.
The pinned Alpine runtime gives Proxmox a recognized DNS setup plugin.
The static musl server uses rustls and runs as PID 1, container root inside
the unprivileged mapping, on private HTTP port 8080. Send SIGTERM to stop.
Compute hosts run visualis-source separately.

The source polling interval is configured only in the server Settings dialog (default 10 s, range 1–3600 s) and persisted in SQLite. Protect the
trusted network and use TLS across trust boundaries. Source transport credentials, source
settings and history share /home/app/data with SQLite WAL and SHM. Use
SQLite backup facilities. During replacement HomeStack must retain the
same mount path and volume. Never initialize over or copy a live database.

## Local preflight on 2027-01-01

The [isolated image check](../deploy/homestack/verify-image.sh) passed twice
on rootless Podman (linux/amd64, local image `119de7fd1828`). Both runs
retained all 720 samples and the source configuration through an outage,
a stalled heartbeat, restart and container replacement. Each run included
40 archive reads across four clients, with 400 bins per sample.

| Measurement | First run | Second run |
| --- | ---: | ---: |
| Archive read p95 | 133 ms | 106 ms |
| CPU time, one core | 1.57 s | 1.46 s |
| Peak memory, 256 MiB limit with swap disabled | 65,175,552 bytes | 68,374,528 bytes |
| OOM events | 0 | 0 |
| Home volume after checkpoint | 10,300 KiB | 10,300 KiB |

These short runs leave sustained capacity, disk quotas and Proxmox LXC
volume transfer unverified.

## Preflight evidence (0.1.0; before removal of central login)

[Reproduce the check](../deploy/homestack/README.md). Local rootless
Podman linux/amd64, runtime sources ae65dd7. The schema-3 parser,
generated key and environment resolution were checked with HomeStack
55835b3 in an isolated Rust harness.

The workload used one source, 720 independent samples with 400-bin
snapshot distributions, 40 archive reads across four clients, missing
credentials, a source outage and a stalled heartbeat. The server refused
an absent mount. Health and schema-3 status passed during source failure.
Removing the private loopback address made both health endpoints return
503 and telemetry report fail after three missed one-second beats.
SIGTERM exited cleanly. Restart and a fresh root with the same volume
retained the configured source and all samples.

Local image cfc8132f0048, 17 seconds including startup and restart checks.

| Resource | Default | Evidence |
| --- | --- | --- |
| CPU | 1 core | 1.394 CPU seconds, 8 throttled periods (276 ms), p95 122 ms and max 133 ms for the burst |
| RAM | 256 MiB | cgroup peak 65,290,240 bytes, zero OOM events and zero memory PSI stalls. Status RSS 25,088,000 vs VmRSS 25,079,808 bytes sampled separately |
| Swap | 0 | disabled and checked in cgroup |
| Root | 128 MiB | unpacked image 34,580,712 bytes, only /etc in rootfs diff |
| Home | 2 GiB | 13,160 KiB during load and 10,264 KiB checkpointed, 87,327,180 KiB free on the test backing store |

At a 30-second cadence this synthetic distribution adds roughly 40 MiB/day.
Budget a month plus space for WAL and growth. Increase space for more sources
or longer runs. History does not expire. Root and volume quotas were not
enforced by Podman. This short workload does not establish sustained capacity
or verify Proxmox LXC or its holder-based volume transfer.
