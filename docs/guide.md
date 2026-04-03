# BoolDock User Guide

A step-by-step guide to building, running, and managing containers with BoolDock.

## Prerequisites

- **Rust toolchain**: Install via [rustup](https://rustup.rs/) (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`)
- **Linux** (for full isolation) or **macOS** (degraded mode — fork + chroot, no namespace isolation)
- **Root / sudo** access (containers need privileged syscalls)
- **A rootfs** to use as the container's filesystem (see below)

## Building

```bash
cd BoolDock
cargo build
```

The binary is at `./target/debug/booldock`.

For a release build:

```bash
cargo build --release
# binary at ./target/release/booldock
```

## Preparing a Root Filesystem

A container needs a directory that looks like a Linux root filesystem (`/bin`, `/lib`, `/etc`, etc.). The easiest option is Alpine Linux's minimal rootfs — it's about 3 MB.

### Option 1: Alpine miniroot (recommended)

```bash
mkdir -p alpine-rootfs && cd alpine-rootfs

# Download (pick your architecture)
# x86_64:
curl -O https://dl-cdn.alpinelinux.org/alpine/v3.19/releases/x86_64/alpine-minirootfs-3.19.1-x86_64.tar.gz

# aarch64 (Apple Silicon):
curl -O https://dl-cdn.alpinelinux.org/alpine/v3.19/releases/aarch64/alpine-minirootfs-3.19.1-aarch64.tar.gz

# Extract (must be inside the rootfs directory)
tar xf alpine-minirootfs-*.tar.gz
cd ..
```

Verify it looks right:

```bash
ls alpine-rootfs/
# bin  dev  etc  home  lib  media  mnt  opt  proc  root  run  sbin  srv  sys  tmp  usr  var
```

### Option 2: Extract from a Docker image

```bash
# Pull and export an image
docker create --name tmp-rootfs alpine:3.19
docker export tmp-rootfs | tar -C ./my-rootfs -xf -
docker rm tmp-rootfs
```

### Option 3: Build your own with debootstrap (Debian/Ubuntu)

```bash
sudo debootstrap --variant=minbase bookworm ./debian-rootfs
```

## Commands

### `booldock run` — Create and run a container

```bash
sudo ./target/debug/booldock run <rootfs> <command> [args...] [OPTIONS]
```

**Positional arguments:**

| Argument | Description |
|----------|-------------|
| `rootfs` | Path to the root filesystem directory |
| `command` | Command to execute inside the container (e.g., `/bin/sh`) |

**Options:**

| Option | Default | Example | Description |
|--------|---------|---------|-------------|
| `--memory` | unlimited | `--memory 100m` | Memory limit. Supports `k` (KiB), `m` (MiB), `g` (GiB), or raw bytes |
| `--cpus` | unlimited | `--cpus 0.5` | CPU limit as a fraction. `1.0` = one full core, `0.5` = half a core |
| `--hostname` | `booldock` | `--hostname mybox` | Hostname inside the container |

**Examples:**

```bash
# Start an interactive shell
sudo ./target/debug/booldock run ./alpine-rootfs /bin/sh

# Run a command and exit
sudo ./target/debug/booldock run ./alpine-rootfs /bin/echo "hello from container"

# With resource limits
sudo ./target/debug/booldock run ./alpine-rootfs /bin/sh --memory 64m --cpus 0.5

# With a custom hostname
sudo ./target/debug/booldock run ./alpine-rootfs /bin/sh --hostname mycontainer
```

On success, prints the 12-character container ID:

```
a1b2c3d4e5f6
```

The command blocks until the container process exits.

### `booldock ps` — List containers

```bash
./target/debug/booldock ps
```

Output:

```
CONTAINER ID   STATUS     PID      HOSTNAME             COMMAND
a1b2c3d4e5f6   running    42531    booldock             /bin/sh
b2c3d4e5f6a1   stopped    -        myhost               /bin/echo hello
```

No `sudo` needed — it reads state files from `/tmp/booldock/containers/`.

### `booldock stop` — Stop a running container

```bash
sudo ./target/debug/booldock stop <container-id>
```

Sends `SIGKILL` to the container process. Prints the ID on success:

```bash
sudo ./target/debug/booldock stop a1b2c3d4e5f6
# a1b2c3d4e5f6
```

### `booldock rm` — Remove a stopped container

```bash
./target/debug/booldock rm <container-id>
```

Deletes the container's state directory from `/tmp/booldock/containers/<id>/`. The container must be stopped first.

```bash
./target/debug/booldock rm a1b2c3d4e5f6
# a1b2c3d4e5f6
```

## Typical Workflow

```bash
# 1. Build
cargo build

# 2. Run a container (blocks until you exit)
sudo ./target/debug/booldock run ./alpine-rootfs /bin/sh
# You're now inside the container:
#   / # hostname
#   booldock
#   / # ls /
#   bin dev etc home lib ...
#   / # exit

# 3. Check containers
./target/debug/booldock ps

# 4. Clean up
./target/debug/booldock rm <id>
```

## Verbose Logging

BoolDock uses the `RUST_LOG` environment variable for log levels. Default is `info`.

```bash
# See everything (debug-level syscall details)
sudo RUST_LOG=debug ./target/debug/booldock run ./alpine-rootfs /bin/sh

# Only warnings and errors
sudo RUST_LOG=warn ./target/debug/booldock run ./alpine-rootfs /bin/sh

# Filter to a specific module
sudo RUST_LOG=booldock::namespace=debug ./target/debug/booldock run ./alpine-rootfs /bin/sh
```

Example debug output:

```
  INFO booldock: creating container    id="a1b2c3d4e5f6"
 DEBUG booldock::namespace: user namespace mappings written    child_pid=42531 host_uid=1000 host_gid=1000
 DEBUG booldock::cgroup: cgroup memory.max set    limit=67108864
 DEBUG booldock::cgroup: added PID to cgroup    pid=42531
  INFO booldock: container running    id="a1b2c3d4e5f6" pid=42531
 DEBUG booldock::process: hostname set    hostname="booldock"
 DEBUG booldock::filesystem: pivot_root complete, old root removed
 DEBUG booldock::process: execvp    command=["/bin/sh"]
```

## macOS (Degraded Mode)

On macOS, BoolDock compiles and runs but without real isolation:

- **fork** instead of clone (no namespaces)
- **chroot** instead of pivot_root (no virtual filesystems)
- **No cgroups** (resource limits are printed as warnings, not enforced)
- **No UID remapping** (runs as whatever user invoked `sudo`)
- **No sethostname** (skipped to avoid changing the real hostname)

You'll see warnings like:

```
 WARN booldock: running in degraded mode (macOS): no namespace isolation, no cgroups, no UID remapping
 WARN booldock::namespace: using fork() without namespace isolation (not on Linux)
```

This is useful for developing and testing the CLI logic on your Mac. For real container isolation, use Linux.

## Running Tests

```bash
cargo test
```

There are 4 tests:
- `id::tests::test_id_length` — container IDs are 12 hex chars
- `id::tests::test_ids_are_unique` — consecutive IDs differ
- `commands::run::tests::test_parse_memory` — "100m", "1g", "512k" parse correctly
- `commands::run::tests::test_parse_cpu` — "0.5", "2" parse; "0", "-1", "abc" fail

## Troubleshooting

### "Permission denied" or "Operation not permitted"

Container operations need root. Use `sudo`:

```bash
sudo ./target/debug/booldock run ./alpine-rootfs /bin/sh
```

### "rootfs not found"

Make sure the path exists and contains an extracted filesystem:

```bash
ls ./alpine-rootfs/bin/sh    # should exist
```

### "clone failed"

On Linux, this usually means the kernel doesn't support unprivileged user namespaces. Check:

```bash
cat /proc/sys/kernel/unprivileged_userns_clone
# Should be 1. If 0, enable it:
sudo sysctl kernel.unprivileged_userns_clone=1
```

### Container is stuck in "creating" state

If the process crashed before transitioning to "running", you'll see it as "creating" in `booldock ps`. Just remove it:

```bash
./target/debug/booldock rm <id>
```

### "No such file or directory" inside the container

The rootfs might be incomplete. Make sure it has the binary you're trying to run:

```bash
ls ./alpine-rootfs/bin/sh    # the shell must exist in the rootfs
```

On macOS (chroot mode), `/proc`, `/dev`, and `/sys` won't be mounted, so tools that depend on them (like `ps`, `mount`, `top`) won't work.
