# BoolDock Architecture

This document explains how BoolDock is organized, how modules depend on each other, and how data flows through the system during a container's lifecycle.

## Crate Layout

BoolDock is a Rust **workspace** with two crates:

```
BoolDock/
├── Cargo.toml                 # workspace root — lists members
├── crates/
│   ├── booldock/              # library — all container runtime logic
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs         # public module exports
│   │       ├── container.rs   # orchestration (the "main loop")
│   │       ├── namespace.rs   # clone() with namespaces, UID mapping
│   │       ├── filesystem.rs  # mount, pivot_root, chroot
│   │       ├── cgroup.rs      # cgroup v2 resource limits
│   │       ├── process.rs     # child entry: hostname → fs → execvp
│   │       ├── config.rs      # ContainerConfig struct
│   │       ├── state.rs       # ContainerState persistence (JSON on disk)
│   │       ├── id.rs          # 12-char hex ID generation
│   │       └── error.rs       # BoolDockError enum + Result alias
│   └── booldock-cli/          # binary — CLI frontend
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs        # clap definitions, tracing init, dispatch
│           └── commands/
│               ├── mod.rs
│               ├── run.rs     # parse flags, build config, call library
│               ├── ps.rs      # table-print all container states
│               ├── stop.rs    # delegate to library stop()
│               └── rm.rs      # delegate to library remove()
```

**Why two crates?**

- The **library** (`booldock`) contains every syscall, data structure, and algorithm. It has no dependency on `clap` or any CLI concern. This means you could embed BoolDock in a different frontend (a daemon, a REST API, a GUI) without pulling in CLI dependencies.
- The **binary** (`booldock-cli`) is a thin layer that parses command-line arguments, converts them into `ContainerConfig`, and calls library functions. It adds `clap` for argument parsing and `tracing-subscriber` for log output.

## Module Dependency Graph

```
                     ┌───────────────────────────────────┐
                     │          booldock-cli              │
                     │                                    │
                     │  main.rs ──→ commands/run.rs       │
                     │              commands/ps.rs        │
                     │              commands/stop.rs      │
                     │              commands/rm.rs        │
                     └──────────────┬────────────────────┘
                                    │ calls library API
                                    ▼
┌──────────────────────────────────────────────────────────────────┐
│                         booldock (library)                        │
│                                                                  │
│                      ┌──────────────┐                            │
│                      │ container.rs │  ◄── orchestration hub     │
│                      └──────┬───────┘                            │
│               ┌─────────┬───┼───┬──────────┬────────┐            │
│               ▼         ▼   ▼   ▼          ▼        ▼            │
│          ┌────────┐ ┌─────┐ │ ┌──────────┐ │  ┌──────────┐      │
│          │ id.rs  │ │state│ │ │namespace │ │  │ cgroup.rs│      │
│          └────────┘ │.rs  │ │ │.rs       │ │  └──────────┘      │
│                     └─────┘ │ └────┬─────┘ │                     │
│                             │      │       │                     │
│                             │      ▼       │                     │
│                             │ ┌──────────┐ │                     │
│                             │ │process.rs│ │                     │
│                             │ └────┬─────┘ │                     │
│                             │      │       │                     │
│                             │      ▼       │                     │
│                             │ ┌────────────┐                     │
│                             │ │filesystem  │                     │
│                             │ │.rs         │                     │
│                             │ └────────────┘                     │
│                             │                                    │
│           ┌─────────┐  ┌───────┐                                 │
│           │config.rs│  │error.rs│  ◄── used by everything        │
│           └─────────┘  └───────┘                                 │
└──────────────────────────────────────────────────────────────────┘
```

Key observations:
- `container.rs` is the only module that talks to *all* other modules — it is the orchestrator.
- `namespace.rs` → `process.rs` → `filesystem.rs` form a chain that runs **inside the child process**.
- `config.rs` and `error.rs` are leaf modules used everywhere.
- No module has a circular dependency.

## Data Structures

### ContainerConfig (input)

Defined in `config.rs`. Created by the CLI, consumed by `container::create_and_run()`.

```rust
pub struct ContainerConfig {
    pub rootfs: PathBuf,           // path to root filesystem directory
    pub command: Vec<String>,      // e.g., ["/bin/sh"]
    pub hostname: String,          // default: "booldock"
    pub memory_limit: Option<u64>, // bytes, None = unlimited
    pub cpu_limit: Option<f64>,    // fraction of one core, None = unlimited
}
```

### ContainerState (persisted)

Defined in `state.rs`. Serialized to JSON on disk at `/tmp/booldock/containers/<id>/state.json`.

```rust
pub struct ContainerState {
    pub id: String,                // 12-char hex, e.g., "a1b2c3d4e5f6"
    pub status: ContainerStatus,   // Creating | Running | Stopped
    pub pid: Option<u32>,          // OS process ID, None when stopped
    pub command: Vec<String>,      // the command that was run
    pub rootfs: String,            // canonical path to rootfs
    pub hostname: String,          // container hostname
    pub created_at: String,        // seconds since epoch
}
```

### CgroupManager (transient)

Defined in `cgroup.rs`. Created per-container, not persisted. Manages a directory under `/sys/fs/cgroup/booldock/<id>/`.

### BoolDockError (errors)

Defined in `error.rs`. A `thiserror` enum with auto-`From` conversions for `io::Error`, `nix::errno::Errno`, and `serde_json::Error`. Every function in the library returns `Result<T, BoolDockError>`.

## Container Lifecycle — State Machine

```
                    ┌──────────┐
      create_and_run│ Creating │
          starts ──►│          │
                    └────┬─────┘
                         │ child spawned, pid written
                         ▼
                    ┌──────────┐
                    │ Running  │◄── state.pid = Some(pid)
                    │          │
                    └────┬─────┘
                         │ child exits (or stop() called)
                         ▼
                    ┌──────────┐
                    │ Stopped  │◄── state.pid = None
                    │          │
                    └────┬─────┘
                         │ rm() called
                         ▼
                    (state file deleted)
```

State transitions happen in exactly one place:
- **Creating → Running**: `container.rs` line ~90, after child is spawned and pipe is signaled.
- **Running → Stopped**: `container.rs` line ~110, after `waitpid()` returns, or in `stop()`.
- **Stopped → removed**: `container.rs` `remove()` deletes the state directory.

## Data Flow: `booldock run ./rootfs /bin/sh --memory 100m`

Here is the complete journey of a `run` command:

```
1. CLI (main.rs)
   │  Parse args: rootfs="./rootfs", command=["/bin/sh"], memory="100m"
   ▼
2. commands/run.rs
   │  parse_memory("100m") → 104_857_600 bytes
   │  Build ContainerConfig { rootfs, command, hostname, memory_limit, cpu_limit }
   ▼
3. container::create_and_run(config)
   │
   ├─► id::generate_container_id() → "a1b2c3d4e5f6"
   │
   ├─► ContainerState::new(...) → { status: Creating }
   │   state.save() → write /tmp/booldock/containers/a1b2c3d4e5f6/state.json
   │
   ├─► CgroupManager::new("a1b2c3d4e5f6")
   │   cgroup.create()           → mkdir /sys/fs/cgroup/booldock/a1b2c3d4e5f6/
   │   cgroup.set_memory_limit() → write "104857600" to memory.max
   │   cgroup.set_cpu_limit()    → (None, skip)
   │
   ├─► pipe() → (read_fd, write_fd)       ◄── sync mechanism
   │
   ├─► namespace::clone_child(closure)     ◄── forks the child
   │   │
   │   │  [CHILD PROCESS]
   │   │  close(write_fd)
   │   │  read(read_fd, buf) ── blocks here waiting for parent ──
   │   │                                                         │
   │   │  [PARENT PROCESS continues]                             │
   │   ├─► namespace::setup_user_namespace(child_pid)            │
   │   │   write /proc/<pid>/setgroups ← "deny"                 │
   │   │   write /proc/<pid>/uid_map   ← "0 1000 1"             │
   │   │   write /proc/<pid>/gid_map   ← "0 1000 1"             │
   │   │                                                         │
   │   ├─► cgroup.add_pid(child_pid)                             │
   │   │   write pid to cgroup.procs                             │
   │   │                                                         │
   │   ├─► write(write_fd, [0]) ── unblocks child ──────────────►│
   │   │                                                         │
   │   │  [CHILD PROCESS resumes]                                │
   │   │  close(read_fd)                                         │
   │   │                                                         │
   │   │  process::child_entry(hostname, rootfs, command)        │
   │   │  ├── sethostname("booldock")                            │
   │   │  ├── filesystem::setup_container_fs(rootfs)             │
   │   │  │   ├── bind-mount rootfs on itself                    │
   │   │  │   ├── mount /proc, /dev (tmpfs), /sys                │
   │   │  │   └── pivot_root + unmount old root                  │
   │   │  └── execvp("/bin/sh", ["/bin/sh"])                     │
   │   │       ↓                                                 │
   │   │  /bin/sh is now running as PID 1 (inside PID namespace) │
   │   │                                                         │
   │   │  [PARENT PROCESS]                                       │
   │   ├─► state.status = Running, state.pid = Some(pid)         │
   │   │   state.save()                                          │
   │   │                                                         │
   │   ├─► waitpid(child_pid) ── blocks until child exits ──    │
   │   │                                                         │
   │   │  (user types "exit" in the shell)                       │
   │   │  child exits ──────────────────────────────────────────►│
   │   │                                                         │
   │   ├─► state.status = Stopped, state.pid = None              │
   │   │   state.save()                                          │
   │   └─► cgroup.destroy()                                      │
   │
   └─► return Ok("a1b2c3d4e5f6")

4. commands/run.rs
   │  println!("a1b2c3d4e5f6")
   ▼
5. User sees: a1b2c3d4e5f6
```

## The Parent/Child Split

The most important architectural concept is the **split at clone/fork**. After `namespace::clone_child()`:

| Concern | Runs in Parent | Runs in Child |
|---------|---------------|---------------|
| UID mapping | `setup_user_namespace()` | - |
| Cgroup placement | `cgroup.add_pid()` | - |
| Sync pipe signal | `write(pipe, [0])` | `read(pipe)` blocks |
| Hostname | - | `sethostname()` |
| Filesystem | - | `setup_container_fs()` |
| Exec command | - | `execvp()` |
| Wait for exit | `waitpid()` | - |
| State updates | `state.save()` | - |

The parent does all **external** setup (UID mapping must be written from outside the namespace, cgroup placement must happen before the child starts consuming resources). The child does all **internal** setup (hostname, mounts, exec).

## Platform Abstraction

BoolDock uses `#[cfg(target_os = "linux")]` / `#[cfg(not(target_os = "linux"))]` to provide platform-specific implementations. The abstraction boundary is at the **function level**, not at the module level:

```
namespace.rs
├── clone_child()         → Linux: clone() with flags  │  macOS: fork()
└── setup_user_namespace()→ Linux: write /proc maps     │  macOS: no-op

filesystem.rs
└── setup_container_fs()  → Linux: mount + pivot_root   │  macOS: chroot

cgroup.rs (all methods)   → Linux: write to /sys/fs     │  macOS: no-op

process.rs
└── child_entry()         → Linux: sethostname + rest   │  macOS: warn + rest
```

`container.rs` does **not** need any `#[cfg]` gates (aside from a single warning log). This is the key design decision: each subsystem handles its own platform differences, so the orchestrator stays clean.

## Dependency Crates

| Crate | Version | Role |
|-------|---------|------|
| `nix` | 0.29 | Safe wrappers for POSIX/Linux syscalls: `clone`, `fork`, `mount`, `pivot_root`, `chroot`, `sethostname`, `execvp`, `waitpid`, `kill`, `pipe`, `read`, `write` |
| `clap` | 4 | CLI argument parsing with derive macros |
| `serde` + `serde_json` | 1 | Serialize `ContainerState` to/from JSON |
| `uuid` | 1 | Generate random container IDs (UUID v4, first 12 hex chars) |
| `thiserror` | 2 | Derive `Error` trait on `BoolDockError` enum |
| `tracing` | 0.1 | Structured logging (`debug!`, `info!`, `warn!`) |
| `tracing-subscriber` | 0.3 | Format and filter log output, controlled by `RUST_LOG` env var |

## File-on-Disk Layout

At runtime, BoolDock writes to two locations:

```
/tmp/booldock/containers/          ◄── state persistence
├── a1b2c3d4e5f6/
│   └── state.json                 ◄── {"id":"a1b2c3d4e5f6","status":"running",...}
├── b2c3d4e5f6a1/
│   └── state.json
└── ...

/sys/fs/cgroup/booldock/           ◄── cgroup v2 (Linux only)
├── a1b2c3d4e5f6/
│   ├── memory.max                 ◄── "104857600"
│   ├── cpu.max                    ◄── "50000 100000"
│   └── cgroup.procs              ◄── "12345"
└── ...
```

State files survive process restarts — `booldock ps` reads them to show all containers. Cgroup directories are ephemeral and cleaned up when a container stops.
