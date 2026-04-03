# BoolDock

A minimal container runtime written in Rust. Build it to learn how Docker works under the hood.

BoolDock implements the core Linux primitives that make containers possible: **namespaces**, **cgroups**, **pivot_root**, and **UID remapping**. On macOS it runs in a degraded mode using `fork` + `chroot` — useful for development, but without real isolation.

## Quick Start

```bash
# Build
cargo build

# Download a rootfs (Alpine Linux is small and works well)
mkdir -p rootfs && cd rootfs
curl -O https://dl-cdn.alpinelinux.org/alpine/v3.19/releases/x86_64/alpine-minirootfs-3.19.1-x86_64.tar.gz
tar xf alpine-minirootfs-3.19.1-x86_64.tar.gz
cd ..

# Run a container (Linux — full isolation)
sudo ./target/debug/booldock run ./rootfs /bin/sh

# Run a container (macOS — degraded mode, chroot only)
sudo ./target/debug/booldock run ./rootfs /bin/sh

# List containers
./target/debug/booldock ps

# Stop a running container
./target/debug/booldock stop <container-id>

# Remove a stopped container
./target/debug/booldock rm <container-id>
```

## CLI Reference

```
booldock run <rootfs> <command...> [OPTIONS]
    --memory <SIZE>      Memory limit (e.g., 100m, 1g, 512k)
    --cpus <FRACTION>    CPU limit as fraction (e.g., 0.5 = half a core)
    --hostname <NAME>    Container hostname (default: "booldock")

booldock ps              List all containers

booldock stop <id>       Stop a running container (SIGKILL)

booldock rm <id>         Remove a stopped container
```

## How It Works

Running a container boils down to four Linux kernel features. Here's what BoolDock does step by step when you call `booldock run`:

### 1. Namespaces — Process Isolation

**File:** `crates/booldock/src/namespace.rs`

Namespaces make the container process think it has its own private system. BoolDock creates 6 namespaces:

| Namespace | Flag | What it isolates |
|-----------|------|-----------------|
| PID | `CLONE_NEWPID` | Process IDs — container sees itself as PID 1 |
| Mount | `CLONE_NEWNS` | Filesystem mounts — container has its own mount table |
| UTS | `CLONE_NEWUTS` | Hostname — container can set its own hostname |
| IPC | `CLONE_NEWIPC` | Inter-process communication (shared memory, semaphores) |
| Network | `CLONE_NEWNET` | Network stack (interfaces, routing, firewall rules) |
| User | `CLONE_NEWUSER` | UID/GID — unprivileged user becomes root inside container |

The key syscall is `clone()` — like `fork()` but it creates new namespaces for the child:

```rust
// This single call creates a child process in 6 new namespaces
let pid = clone(child_fn, &mut stack, flags, Some(SIGCHLD));
```

After cloning, the parent writes UID/GID mappings so the host user maps to root (UID 0) inside the container:

```rust
// /proc/<pid>/uid_map: "0 1000 1" means container UID 0 = host UID 1000
std::fs::write(format!("/proc/{pid}/uid_map"), format!("0 {uid} 1\n"));
```

### 2. Filesystem — pivot_root

**File:** `crates/booldock/src/filesystem.rs`

The container needs its own root filesystem. BoolDock uses `pivot_root` (not just `chroot`) because it completely swaps the filesystem root, preventing any access to the host filesystem:

```
Step 1: Bind-mount rootfs onto itself (required by pivot_root)
Step 2: Mount /proc, /dev (tmpfs), /sys inside the new root
Step 3: pivot_root(".", "old_root") — swaps the filesystem root
Step 4: Unmount and remove old_root — host FS is now gone
Step 5: chdir("/") — we're now inside the container
```

**Why not just `chroot`?** `chroot` only changes the root directory for path resolution. A process can escape with `fchdir` to an open file descriptor outside the chroot. `pivot_root` actually changes the mount namespace's root, making escape much harder.

### 3. Cgroups — Resource Limits

**File:** `crates/booldock/src/cgroup.rs`

Cgroups (control groups) limit how much CPU and memory a container can use. BoolDock uses **cgroup v2** (unified hierarchy):

```
/sys/fs/cgroup/booldock/<container-id>/
├── memory.max      ← write bytes limit (e.g., "104857600" for 100MB)
├── cpu.max         ← write "quota period" (e.g., "50000 100000" for 50% CPU)
└── cgroup.procs    ← write PID to place process in this cgroup
```

When you run `--memory 100m`, BoolDock writes `104857600` to `memory.max`. The kernel enforces this — if the container exceeds the limit, the OOM killer terminates it.

### 4. Process Execution

**File:** `crates/booldock/src/process.rs`

The child process (now isolated in its namespaces) does three things:

1. **Set hostname** — `sethostname("booldock")` in the UTS namespace
2. **Set up filesystem** — `pivot_root` as described above
3. **exec the command** — `execvp("/bin/sh", ["/bin/sh"])` replaces the child with the user's command

`execvp` never returns on success — the child process becomes `/bin/sh` (or whatever command you specified).

### 5. Orchestration — Putting It All Together

**File:** `crates/booldock/src/container.rs`

The `create_and_run` function orchestrates the full lifecycle:

```
Parent                              Child
──────                              ─────
1. Generate container ID
2. Save state (Creating)
3. Create cgroup
4. Create sync pipe
5. clone() with 6 namespaces ──────→ spawned, waiting on pipe
6. Write uid_map / gid_map
7. Add child to cgroup
8. Signal pipe (write 1 byte) ─────→ unblocked!
9. Wait for child...                 9a. Set hostname
                                     9b. pivot_root
                                     9c. execvp("/bin/sh")
                                     ... running ...
10. Child exits ←──────────────────  exit
11. Update state (Stopped)
12. Destroy cgroup
```

The sync pipe is critical: the child must wait until the parent has written UID mappings (step 6), otherwise the child can't perform privileged operations inside its user namespace.

## Project Structure

```
BoolDock/
├── Cargo.toml                          # Workspace root
└── crates/
    ├── booldock/                        # Library crate
    │   └── src/
    │       ├── lib.rs                   # Module exports
    │       ├── container.rs             # Orchestration (create, stop, list, remove)
    │       ├── namespace.rs             # clone() with namespaces, UID mapping
    │       ├── filesystem.rs            # Bind-mount, pivot_root, /proc /dev /sys
    │       ├── cgroup.rs                # cgroup v2 resource limits
    │       ├── process.rs               # Child entry: hostname → fs → execvp
    │       ├── config.rs                # ContainerConfig struct
    │       ├── state.rs                 # ContainerState persistence (JSON)
    │       ├── id.rs                    # 12-char hex ID generation
    │       └── error.rs                 # Error types
    └── booldock-cli/                    # Binary crate
        └── src/
            ├── main.rs                  # clap CLI definition
            └── commands/
                ├── run.rs               # `booldock run` handler + memory/cpu parsing
                ├── ps.rs                # `booldock ps` handler
                ├── stop.rs              # `booldock stop` handler
                └── rm.rs               # `booldock rm` handler
```

## State Management

Container state is persisted as JSON in `/tmp/booldock/containers/<id>/state.json`:

```json
{
  "id": "a1b2c3d4e5f6",
  "status": "running",
  "pid": 12345,
  "command": ["/bin/sh"],
  "rootfs": "/home/user/rootfs",
  "hostname": "booldock",
  "created_at": "1711900800"
}
```

Status transitions: `creating` → `running` → `stopped`

## macOS Degraded Mode

BoolDock compiles and runs on macOS, but without real isolation:

| Feature | Linux | macOS |
|---------|-------|-------|
| Process isolation | `clone()` with 6 namespaces | `fork()` (no isolation) |
| Filesystem | `pivot_root` + mount /proc, /dev, /sys | `chroot` (no virtual filesystems) |
| Resource limits | cgroup v2 | No-op (warnings printed) |
| UID remapping | `/proc/pid/uid_map` | No-op (runs as invoking user) |
| Hostname | `sethostname()` in UTS namespace | Skipped (would change real hostname) |

On macOS you'll see warnings like:

```
WARN booldock: running in degraded mode (macOS): no namespace isolation, no cgroups, no UID remapping
WARN booldock::namespace: using fork() without namespace isolation (not on Linux)
WARN booldock::filesystem: using chroot (no pivot_root, no /proc /dev /sys mounts — not on Linux)
```

This is intentional — macOS doesn't have Linux namespaces or cgroups. The degraded mode is useful for building and testing the CLI logic.

## Key Dependencies

| Crate | Purpose |
|-------|---------|
| [nix](https://docs.rs/nix) | Safe Rust bindings for Unix syscalls (clone, fork, mount, chroot, etc.) |
| [clap](https://docs.rs/clap) | CLI argument parsing with derive macros |
| [serde](https://docs.rs/serde) + serde_json | State serialization to JSON |
| [tracing](https://docs.rs/tracing) | Structured logging (`RUST_LOG=debug` for verbose output) |
| [uuid](https://docs.rs/uuid) | Container ID generation (UUID v4, first 12 hex chars) |
| [thiserror](https://docs.rs/thiserror) | Ergonomic error type definitions |

## Debugging

Enable verbose logging with the `RUST_LOG` environment variable:

```bash
sudo RUST_LOG=debug ./target/debug/booldock run ./rootfs /bin/sh
```

## Documentation

| Document | Description |
|----------|-------------|
| [Architecture](docs/architecture.md) | Crate layout, module dependency graph, data structures, container lifecycle state machine, data flow diagrams |
| [User Guide](docs/guide.md) | Building, preparing a rootfs, all commands with examples, verbose logging, macOS degraded mode, troubleshooting |
| [Internals Deep Dive](docs/internals.md) | How namespaces, clone(), the sync pipe, UID mapping, mount/pivot_root, cgroups, and execvp work at the syscall level — with diagrams and code walkthroughs |

## Further Reading

- [Linux namespaces(7)](https://man7.org/linux/man-pages/man7/namespaces.7.html) — the kernel feature that makes containers possible
- [cgroups(7)](https://man7.org/linux/man-pages/man7/cgroups.7.html) — resource limits and accounting
- [pivot_root(2)](https://man7.org/linux/man-pages/man2/pivot_root.2.html) — why it's better than chroot
- [clone(2)](https://man7.org/linux/man-pages/man2/clone.2.html) — creating processes with new namespaces
- [user_namespaces(7)](https://man7.org/linux/man-pages/man7/user_namespaces.7.html) — UID/GID mapping
