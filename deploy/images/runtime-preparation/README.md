# Runtime preparation packaging

`cargo xtask dev` automates the following
packaging steps and enable the separate local-development profile. They cache
tooling by source content and check node image availability before reuse.
Runtime workers are always enabled in the singleton development environment.

This profile currently targets native Linux arm64 Kubernetes with pod user namespaces. Local development uses the canonical Desktop runtime namespace and does not establish NetworkPolicy enforcement. The chart defaults remain `runtimePreparation.enabled: false` and `profile.qualified: false`. Qualified profiles require their measured topology; engine qualification alone is insufficient. The explicit local-development exception described in the runtime preparation architecture permits development testing without a claim of topology qualification.

The Rust controller builds static MUSL binaries with the pinned Alpine Dockerfile, verifies downloads, imports images into the verified Desktop node and retains compiler caches. No release is modified.

The worker Dockerfile consumes three static MUSL executables from its build context: `runtime-worker` (Cargo's `ayni-orchestrator-runtime-preparation` binary), `runtime-supervisor` (`ayni-runtime-supervisor`), and `runtime-verifier` (`ayni-orchestrator-runtime-verifier`). The probe image contains only the worker installer/compatibility launcher and verifier. Dynamic executables cannot run in the scratch probe image or arbitrary candidate images.

Download the public umoci 0.6.0 `umoci.linux.arm64` release into the context; the Dockerfile verifies SHA256 `5cfd17f2e7a4bcf9ed67ea1b955ca893d200349b9ce6a3d3707dba415f458a1f`. Podman 5.8.9 and Skopeo 1.22.3 are copied from immutable public image manifests. The Ayni CLI is an explicit artifact input with a required checksum; the Dockerfile and Rust controller both verify it.

The default development runtime uses Ayni 0.18.0. `tools/xtask/ayni-tool.json`
pins the CLI release, source, archives, arm64 executable and executor manifest.
The detached library has its own exact Git revision and package version in
that file. Its code may support several stable 0.18.x releases. It cannot
substitute one runtime's CLI, certificate, worker or executor for another's.

To provision a second patch, verify the release archive and the extracted
executable separately. Build a worker with that executable and the reviewed
worker source. Add the immutable worker and executor references and CLI hash
to the [deployment profiles](../../../docs/technical/architecture/runtime-preparation.md#selecting-an-exact-runtime).
Keep each repository on its exact lock. Reinspect changed commits before
approval. A profile change leaves frozen operations and allowances intact.

Build both Dockerfiles with an empty Docker configuration, explicit Docker Desktop socket, and installed Docker CLI plugin path. The runtime Rust packaging controller validates the exact node labels, imports the images, and registers and emits immutable node manifest references before the profile is configured. Never set qualified merely because a local image exists. The master authority Secret belongs in the application namespace; the immutable administrator signer Secret belongs in the dedicated runtime namespace. Its name, UID and public key must match the public signer configuration. No seed is supplied in Helm values.

The tested builder settings require `hostUsers: false`, UID/GID 1000, nested user namespace mapping, VFS storage, `BUILDAH_LAYERS=false`, unmasked proc, unconfined seccomp, SETUID/SETGID helpers and permission for those helpers to elevate inside the Kubernetes user namespace. These settings exceed restricted Pod Security. No privileged container, SYS_ADMIN, host socket, host namespaces or host volume is used. Other stages retain RuntimeDefault seccomp, no elevation, and dropped capabilities; compatibility launchers alone run a trusted static UID/GID 0 parent inside the pod user namespace, with only SETUID/SETGID and no-new-privileges. They require those exact effective capabilities and drop workload children to UID/GID 10002 with no capabilities or supplementary groups. The parent is not host root; a non-root parent whose capabilities exist only in its bounding set is rejected.

The chart requests default-deny network policies. They require a functioning policy controller: the tested Desktop cluster has kindnet and kube-proxy, and its denied candidate pod still connected to the public positive-control address. That original cluster remains unqualified. An operator may explicitly opt into the separately named local-development profile for development testing; it does not establish NetworkPolicy enforcement. The separate Kubernetes 1.36.4/Cilium 1.20.4 cluster passed actual allowed-connectivity and denied-connectivity controls. Public stage egress is an explicit values switch allowing TCP 80/443 to public IPv4 destinations, excluding private/link-local ranges. It is not a hostname allowlist. Verification workloads have no network policy grant, API capability or mounted registry credentials; node image pull credentials are separate immutable temporary Secrets. Quality children additionally reject network syscalls through the trusted launcher.

PVC requests are scheduling/provisioning requests, not demonstrated hard filesystem quotas on Docker Desktop's local-path provisioner. The stage code bounds OCI/file I/O. Pod ephemeral storage and emptyDir limits are asynchronous kubelet eviction limits. Qualification observed a 1 MiB emptyDir overrun evicted by kubelet and confirmed that pod deletion killed the entire nested build process group and removed its emptyDir. Native Rust builds exceeded the tested 8 GiB allowance; do not advertise arbitrary Rust repositories within that profile. Preserve at least 8 GiB host free space when accepting on Desktop.

The corrected Node fixture has completed an actual worker build, independent freeze, public Ayni certification, final OCI assembly, digest-preserving local registry round trip, content verification and managed compatibility using the reviewed Podman identity fix. Wrong-signing-key, source/content tampering and unsafe parent contexts were rejected; nested cancellation removed processes and scratch storage. The original Desktop run failed the network-policy negative. The separate native arm64 Cilium cluster subsequently passed the complete fresh component pipeline, including the network positive and negative controls. On the Cilium cluster, a separate real-worker read-only GHCR test returned `registry_access_denied` with deliberately invalid synthetic credentials. An actual cold CRI pull of the public pinned Ayni executor from GHCR also passed without preloading or changing trust settings. These component results do not establish real GitHub acquisition, private GHCR publication or production control-plane admission. Supervisor restart and cleanup have a separate measured gate below; live provider happy paths remain operator/UI acceptance. The reusable qualification driver records each invocation's coverage and exclusions in its JSON result.

The released Ayni 0.17.1 artifacts passed a fresh complete Node component run on the separate Cilium cluster: build, independent freeze, wrong-key rejection, certification, finalization, immutable local registry round trip, content and managed compatibility, unsafe-parent/source/content rejection, cancellation cleanup and network positive/negative controls. The run records the Docker helper image ID separately from the immutable Kubernetes worker/probe manifests. The driver accepts an explicit local helper image, freezes it to its image ID before use and disallows replacement pulls. Node manifest references need not exist as Docker image names. Cold host Rust checks and managed qualification need separate disk headroom; the host guard cancels qualification when that headroom is exhausted. These results retain the live GitHub acquisition, private GHCR publication and complete deployment admission exclusions above.

## Supervisor lifecycle qualification

Historical separate-cluster supervisor qualification is retained in Git history. Current development uses the canonical runtime namespace; native Rust supervisor tests protect authority and replay contracts. A local debug run does not qualify NetworkPolicy enforcement.

The lifecycle test holds cleanup reports, replaces the supervisor Pod, checks that the cleanup Pod keeps its exact UID, and verifies deletion of operation-owned Pods, PVCs and Secrets while unrelated resources remain. It accepts the final stopped acknowledgement only after the driver observes that exact cleanup Pod absent. Its in-memory HTTP authority is a fixture: PostgreSQL fencing, real control-plane admission, the Helm deployment, registry access and NetworkPolicy enforcement require their separate gates. A lifecycle pass cannot enable or qualify the complete deployment profile.

The actual supervisor lifecycle fixture also passed with freshly built Ayni 0.17.1 integration binaries on the separate Cilium cluster, including restart with the same cleanup Pod UID and stopped acknowledgement after confirmed deletion. This qualifies the tested controller lifecycle behavior; it does not replace the separate component, PostgreSQL or live provider gates.
