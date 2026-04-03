# BoolDock Internals

A deep dive into the Linux kernel features that make containers work, and exactly how BoolDock uses them. Read this to understand what happens at the syscall level when you type `booldock run`.

## Table of Contents

1. [What is a Container, Really?](#1-what-is-a-container-really)
2. [Namespaces — The Illusion of Isolation](#2-namespaces--the-illusion-of-isolation)
3. [clone() — Creating the Child Process](#3-clone--creating-the-child-process)
4. [The Sync Pipe — Parent/Child Coordination](#4-the-sync-pipe--parentchild-coordination)
5. [User Namespaces and UID Mapping](#5-user-namespaces-and-uid-mapping)
6. [Filesystem Isolation — mount, pivot_root, chroot](#6-filesystem-isolation--mount-pivot_root-chroot)
7. [Cgroups — Resource Limits](#7-cgroups--resource-limits)
8. [execvp — Becoming the Container Command](#8-execvp--becoming-the-container-command)
9. [Putting It All Together — The Full Sequence](#9-putting-it-all-together--the-full-sequence)
10. [What Docker Does Differently](#10-what-docker-does-differently)

---

## 1. What is a Container, Really?

A container is **not** a virtual machine. There is no hypervisor, no guest kernel, no hardware emulation. A container is just a regular Linux process that has been given a restricted *view* of the system:

- It sees its own PID 1 (but the host sees it as PID 42531)
- It sees its own filesystem root (but the host sees it as a subdirectory)
- It can only use 100MB of memory (but the host has 16GB)
- It has its own hostname, network stack, IPC

All of this is achieved with three kernel features:

| Feature | What it does | Kernel mechanism |
|---------|-------------|-----------------|
| **Namespaces** | Isolate what the process can *see* | `clone()` with flags |
| **Cgroups** | Limit what the process can *use* | Write to `/sys/fs/cgroup/` |
| **pivot_root** | Isolate what the process can *access* | Swap the filesystem root |

BoolDock uses all three. Let's walk through each one.

---

## 2. Namespaces — The Illusion of Isolation

A **namespace** wraps a global system resource (like the process table or the network stack) and gives a process its own private copy. Linux supports 8 namespace types; BoolDock uses 6:

### PID Namespace (`CLONE_NEWPID`)

The child process becomes PID 1 inside its namespace. It can't see any host processes.

```
Host view:               Container view:
PID 1 (init)             PID 1 (/bin/sh)  ◄── this is actually PID 42531 on the host
PID 42531 (/bin/sh)      PID 2 (sleep 10) ◄── this is actually PID 42532 on the host
PID 42532 (sleep 10)
```

Why PID 1 matters: in a PID namespace, PID 1 has special responsibilities. When it exits, all processes in the namespace are killed. This gives us clean container shutdown for free.

### Mount Namespace (`CLONE_NEWNS`)

The child gets its own mount table. Mounts made inside the container (like mounting `/proc`) don't appear on the host. This is what makes `pivot_root` possible — we can swap the root filesystem without affecting anyone else.

### UTS Namespace (`CLONE_NEWUTS`)

UTS stands for "UNIX Time-Sharing" (historical name). The child gets its own hostname. When the container calls `sethostname("booldock")`, the host's hostname doesn't change.

### IPC Namespace (`CLONE_NEWIPC`)

The child gets its own System V IPC objects (shared memory segments, message queues, semaphores). Processes inside the container can't access shared memory from the host.

### Network Namespace (`CLONE_NEWNET`)

The child gets its own network stack: interfaces, routing tables, firewall rules, ports. Initially it has only a loopback interface. (BoolDock doesn't currently set up veth pairs for network connectivity — the container has no network access.)

### User Namespace (`CLONE_NEWUSER`)

The child gets its own UID/GID mapping. An unprivileged user (UID 1000) on the host can be mapped to UID 0 (root) inside the container. This is what allows rootless containers. See section 5 for details.

### How BoolDock creates namespaces

In `namespace.rs`, the `container_clone_flags()` function OR's all 6 flags together:

```rust
pub fn container_clone_flags() -> CloneFlags {
    CloneFlags::CLONE_NEWPID
        | CloneFlags::CLONE_NEWNS
        | CloneFlags::CLONE_NEWUTS
        | CloneFlags::CLONE_NEWIPC
        | CloneFlags::CLONE_NEWNET
        | CloneFlags::CLONE_NEWUSER
}
```

These flags are passed to `clone()` in the next step.

---

## 3. clone() — Creating the Child Process

The `clone()` syscall is like `fork()`, but it can create new namespaces for the child. This is the single most important syscall in container creation.

```rust
pub fn clone_child(child_fn: impl FnMut() -> isize) -> Result<Pid> {
    const STACK_SIZE: usize = 2 * 1024 * 1024;  // 2 MB
    let mut stack = vec![0u8; STACK_SIZE];

    let flags = container_clone_flags();  // all 6 namespace flags

    let pid = unsafe {
        nix::sched::clone(
            Box::new(child_fn),   // function the child will run
            &mut stack,           // child's stack memory
            flags,                // namespace flags
            Some(SIGCHLD as i32), // signal parent when child exits
        )
    }?;

    Ok(pid)
}
```

### Why clone() needs a stack

Unlike `fork()`, which copies the parent's stack, `clone()` requires you to provide a **new stack** for the child. This is because the child might be in a different thread group (depending on flags). BoolDock allocates 2 MB — enough for the container setup code that runs before `execvp()` replaces the process image.

### What happens after clone()

The moment `clone()` returns:
- **In the parent**: `clone()` returns the child's PID (as seen from the host PID namespace). The parent continues executing the next line.
- **In the child**: `clone()` returns 0, and `child_fn` starts executing. The child is now in all 6 new namespaces.

Both processes run concurrently. The parent needs to do some setup (write UID maps, add to cgroup) before the child can proceed. This is where the sync pipe comes in.

### macOS: fork() fallback

macOS doesn't have `clone()` or Linux namespaces. BoolDock falls back to `fork()`:

```rust
match unsafe { nix::unistd::fork() }? {
    ForkResult::Parent { child } => Ok(child),   // return child PID
    ForkResult::Child => {
        let code = child_fn();                     // run the closure
        std::process::exit(code as i32);           // exit child
    }
}
```

This creates a child process but with **no isolation** — the child shares the host's PID table, network, hostname, everything. It's a plain old process.

---

## 4. The Sync Pipe — Parent/Child Coordination

After `clone()`, the parent and child run concurrently. But there's a problem: **the child can't do anything privileged until the parent writes its UID map**. If the child tries to `mount()` or `sethostname()` before the UID map is set, it gets EPERM.

BoolDock solves this with a **pipe**:

```
                   pipe()
            ┌───────────────────┐
            │  read_fd  write_fd│
            └───────────────────┘

   PARENT                          CHILD
   ──────                          ─────
1. clone() ──────────────────────► born, in new namespaces
2.                                 close(write_fd)
3.                                 read(read_fd) ──► BLOCKS
4. setup_user_namespace()          │ (sleeping, waiting)
5. cgroup.add_pid()                │
6. write(write_fd, [0x00]) ──────► wakes up!
7.                                 close(read_fd)
8. waitpid() ──► BLOCKS            sethostname()
9. │                                setup_container_fs()
10.│                                execvp("/bin/sh")
11.│                                ... shell running ...
12.child exits ◄────────────────── exit
```

### Why a pipe?

A pipe is the simplest inter-process synchronization mechanism in Unix:
- `read()` on an empty pipe blocks until data is written (or the write end is closed)
- It works across namespaces (file descriptors survive `clone()`)
- No race conditions — the kernel guarantees ordering

### The code

In `container.rs`:

```rust
// Create the pipe before clone()
let (read_fd, write_fd) = nix::unistd::pipe()?;

let child_pid = namespace::clone_child(move || {
    // CHILD: close write end (we only read)
    nix::unistd::close(write_raw).ok();

    // Block until parent signals
    let mut buf = [0u8; 1];
    nix::unistd::read(read_raw, &mut buf); // ← BLOCKS HERE

    // Parent has finished setup, proceed
    nix::unistd::close(read_raw).ok();
    process::child_entry(&hostname, &rootfs, &command);
    0
})?;

// PARENT: close read end (we only write)
drop(read_fd);

// Do parent-side setup
namespace::setup_user_namespace(child_pid)?;
cgroup.add_pid(child_pid.as_raw() as u32)?;

// Signal the child to proceed
nix::unistd::write(&write_fd, &[0u8])?; // ← UNBLOCKS CHILD
drop(write_fd);
```

The single byte written (`0x00`) has no meaning — it's just a signal. The child doesn't even check the value.

---

## 5. User Namespaces and UID Mapping

### The problem

On Linux, most container operations (mounting filesystems, setting hostnames) require **root** (UID 0). But we don't want to run the container as the actual host root — that would be a security disaster.

### The solution: User namespaces

A user namespace creates a mapping between UIDs:

```
Host (outside namespace)          Container (inside namespace)
UID 1000 (your user)    ──────►   UID 0 (root)
GID 1000 (your group)   ──────►   GID 0 (root)
```

Inside the container, the process **thinks** it's root (UID 0) and the kernel **lets it** perform privileged operations — but only within the other new namespaces. It can mount things in its mount namespace, set its hostname in its UTS namespace, etc. It can't affect anything on the host.

### How BoolDock writes the mapping

After `clone()`, the parent writes three files in `/proc/<child_pid>/`:

```rust
pub fn setup_user_namespace(child_pid: Pid) -> Result<()> {
    let pid = child_pid.as_raw();
    let uid = nix::unistd::getuid().as_raw();  // e.g., 1000
    let gid = nix::unistd::getgid().as_raw();  // e.g., 1000

    // Step 1: Deny setgroups (kernel requirement before writing gid_map)
    std::fs::write(format!("/proc/{pid}/setgroups"), "deny")?;

    // Step 2: Map host UID 1000 → container UID 0
    std::fs::write(format!("/proc/{pid}/uid_map"), format!("0 {uid} 1\n"))?;
    //                                                      ^  ^    ^
    //                                                      |  |    +-- count (1 UID)
    //                                                      |  +------- host UID
    //                                                      +---------- container UID

    // Step 3: Map host GID 1000 → container GID 0
    std::fs::write(format!("/proc/{pid}/gid_map"), format!("0 {gid} 1\n"))?;

    Ok(())
}
```

### The uid_map format

Each line in `uid_map` is: `<container_uid> <host_uid> <count>`

BoolDock writes `0 1000 1`, which means:
- Container UID 0 (root) = Host UID 1000 (your user)
- Only 1 UID is mapped

### Why the parent writes it

A process **cannot** write its own `uid_map` after entering a user namespace (the kernel blocks it for security). It must be written by a process **outside** the namespace — that's the parent. This is why the sync pipe exists: the child must wait for the parent to finish this step.

### The setgroups trick

Before writing `gid_map`, the kernel requires you to write `"deny"` to `/proc/<pid>/setgroups`. This prevents the child from calling `setgroups()` to drop supplementary groups (which could be exploited to gain privileges). It's a security measure added in Linux 3.19.

---

## 6. Filesystem Isolation — mount, pivot_root, chroot

### Goal

After filesystem setup, the container should see:

```
/                  ← the rootfs directory (e.g., alpine-rootfs/)
├── bin/
├── etc/
├── proc/          ← mounted /proc (process info)
├── dev/           ← mounted tmpfs (device nodes)
├── sys/           ← mounted sysfs (kernel info, read-only)
├── home/
└── ...
```

The host's real `/` should be completely inaccessible.

### Step 1: Bind-mount rootfs on itself

```rust
mount(Some(rootfs), rootfs, None, MS_BIND | MS_REC, None)?;
```

This might seem like a no-op, but it's required by `pivot_root`. The syscall needs both the new root and the old root to be mount points. A bind-mount turns a directory into a mount point.

### Step 2: Mount virtual filesystems

```rust
// /proc — the process information pseudo-filesystem
mount(Some("proc"), &rootfs.join("proc"), Some("proc"),
      MS_NOSUID | MS_NODEV | MS_NOEXEC, None)?;

// /dev — device nodes (tmpfs so it starts empty)
mount(Some("tmpfs"), &rootfs.join("dev"), Some("tmpfs"),
      MS_NOSUID | MS_STRICTATIME, Some("mode=755,size=65536k"))?;

// /sys — kernel parameters (read-only for safety)
mount(Some("sysfs"), &rootfs.join("sys"), Some("sysfs"),
      MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, None)?;
```

These mounts happen inside the mount namespace, so the host isn't affected.

**Mount flags explained:**

| Flag | Purpose |
|------|---------|
| `MS_BIND` | Bind-mount (make a directory appear in another location) |
| `MS_REC` | Recursive (include sub-mounts) |
| `MS_NOSUID` | Ignore setuid/setgid bits (security) |
| `MS_NODEV` | Don't allow device files (security) |
| `MS_NOEXEC` | Don't allow execution of binaries (for /proc, /sys) |
| `MS_RDONLY` | Read-only mount |
| `MS_STRICTATIME` | Always update access time |

### Step 3: pivot_root

This is the most subtle part. `pivot_root(new_root, put_old)` atomically:
1. Makes `new_root` the new `/`
2. Moves the old `/` to `put_old`

```rust
fn do_pivot_root(new_root: &Path) -> Result<()> {
    let old_root = new_root.join("old_root");
    std::fs::create_dir_all(&old_root)?;

    // Must be inside new_root when calling pivot_root
    nix::unistd::chdir(new_root)?;

    // Swap: "." becomes new /, old / goes to "old_root"
    nix::unistd::pivot_root(".", "old_root")?;

    // Now we're inside the new root. Clean up old root.
    nix::mount::umount2("/old_root", MNT_DETACH)?;
    std::fs::remove_dir("/old_root")?;

    // chdir to / in the new root
    nix::unistd::chdir("/")?;
    Ok(())
}
```

After this, the process cannot access any file from the host filesystem. The old root was unmounted and its mount point deleted.

### Filesystem state diagram

```
BEFORE pivot_root:
/                          ← host root
├── home/user/rootfs/      ← new root (bind-mounted)
│   ├── bin/
│   ├── proc/              ← mounted proc
│   ├── dev/               ← mounted tmpfs
│   ├── sys/               ← mounted sysfs
│   └── old_root/          ← empty, will receive old root
└── ... (rest of host)

AFTER pivot_root:
/                          ← was /home/user/rootfs/
├── bin/
├── proc/
├── dev/
├── sys/
└── old_root/              ← was / (the host root)
    ├── home/
    ├── usr/
    └── ...

AFTER umount + rmdir:
/                          ← clean new root
├── bin/
├── proc/
├── dev/
└── sys/
(old_root is gone — host filesystem is inaccessible)
```

### Why not just chroot?

`chroot()` only changes the **root directory** for pathname resolution. It doesn't change mount points. A process can escape a chroot by:

1. Opening a file descriptor to a directory outside the chroot before entering
2. Using `fchdir()` on that fd to navigate out
3. Or by being root and creating a new chroot

`pivot_root` is stronger because it actually **moves** the old root to a known location, which you then unmount. After unmounting, there's nothing to escape to.

BoolDock uses `chroot` on macOS only because `pivot_root` is Linux-specific. This is one of the accepted limitations of degraded mode.

---

## 7. Cgroups — Resource Limits

### What are cgroups?

Cgroups (control groups) are a kernel mechanism to limit, account for, and isolate resource usage (CPU, memory, I/O) of a group of processes.

BoolDock uses **cgroup v2** (the unified hierarchy), which is a filesystem-based API. You create directories and write to files:

```
/sys/fs/cgroup/                    ← cgroup v2 root
└── booldock/                      ← BoolDock's subtree
    └── a1b2c3d4e5f6/             ← one cgroup per container
        ├── memory.max             ← write bytes limit
        ├── cpu.max                ← write "quota period"
        └── cgroup.procs           ← write PID to add process
```

### Memory limits

```rust
pub fn set_memory_limit(&self, bytes: Option<u64>) -> Result<()> {
    if let Some(limit) = bytes {
        std::fs::write(self.path.join("memory.max"), limit.to_string())?;
    }
    Ok(())
}
```

Writing `104857600` (100 MB) to `memory.max` tells the kernel: if this process group exceeds 100 MB of memory, invoke the OOM killer.

When a container exceeds its memory limit:
1. The kernel's OOM killer selects a process in the cgroup
2. It sends SIGKILL to that process
3. The container dies
4. BoolDock's `waitpid()` returns, and the container transitions to Stopped

### CPU limits

```rust
pub fn set_cpu_limit(&self, fraction: Option<f64>) -> Result<()> {
    if let Some(frac) = fraction {
        let period: u64 = 100_000;                    // 100ms in microseconds
        let quota = (frac * period as f64) as u64;    // e.g., 0.5 → 50000
        let value = format!("{quota} {period}");       // "50000 100000"
        std::fs::write(self.path.join("cpu.max"), &value)?;
    }
    Ok(())
}
```

`cpu.max` uses a **quota/period** model:
- **period**: the time window (100,000 microseconds = 100ms)
- **quota**: how much CPU time the cgroup can use per period

Examples:

| `--cpus` | quota | period | Meaning |
|----------|-------|--------|---------|
| `0.5` | 50,000 | 100,000 | 50ms out of every 100ms → half a core |
| `1.0` | 100,000 | 100,000 | 100ms out of every 100ms → one full core |
| `2.0` | 200,000 | 100,000 | 200ms out of every 100ms → two full cores |
| `0.1` | 10,000 | 100,000 | 10ms out of every 100ms → 10% of a core |

When the quota is exhausted, the kernel **throttles** the cgroup — all its processes are paused until the next period. The processes aren't killed, just slowed down.

### Adding a process to the cgroup

```rust
pub fn add_pid(&self, pid: u32) -> Result<()> {
    std::fs::write(self.path.join("cgroup.procs"), pid.to_string())?;
    Ok(())
}
```

Writing a PID to `cgroup.procs` moves that process (and all its future children) into the cgroup. The limits take effect immediately.

### Cleanup

When a container stops, BoolDock removes the cgroup directory:

```rust
pub fn destroy(&self) -> Result<()> {
    if self.path.exists() {
        std::fs::remove_dir(&self.path).ok();  // rmdir (must be empty)
    }
    if let Some(parent) = self.path.parent() {
        std::fs::remove_dir(parent).ok();       // remove booldock/ if empty
    }
    Ok(())
}
```

Cgroup directories can only be removed with `rmdir` (not `rm -rf`), and only when no processes are running in them. Since the container has already exited by this point, the directory is empty.

---

## 8. execvp — Becoming the Container Command

The final step in the child process is `execvp()`:

```rust
let cmd = CString::new(command[0].as_str())?;   // e.g., "/bin/sh"
let args: Vec<CString> = command.iter()
    .map(|a| CString::new(a.as_str()).unwrap())
    .collect();

execvp(&cmd, &args_ref)?;

unreachable!()  // execvp never returns on success
```

### What execvp does

`execvp()` **replaces** the current process image with a new one. It doesn't create a new process — it transforms the existing one:

- The process PID stays the same
- All namespaces stay the same
- The cgroup membership stays the same
- The filesystem root (set by pivot_root) stays the same
- But the code, stack, heap, and memory are all replaced with the new program

After `execvp("/bin/sh", ["/bin/sh"])` succeeds, the BoolDock child code is gone. The process is now running the shell. This is why `unreachable!()` follows — if `execvp` returns, something went wrong.

### The "v" and "p" in execvp

- **v** (vector): Arguments are passed as an array, not as variadic args
- **p** (PATH): The command is searched in `$PATH` if it doesn't contain a `/`

BoolDock always uses absolute paths (e.g., `/bin/sh`), so the PATH search doesn't usually apply.

---

## 9. Putting It All Together — The Full Sequence

Here's every syscall in order, showing which process (parent or child) makes it:

```
 #  Who      Syscall                     Purpose
──  ───────  ──────────────────────────  ────────────────────────────────
 1  parent   mkdir (state dir)           Create /tmp/booldock/containers/<id>/
 2  parent   write (state.json)          Persist state = "creating"
 3  parent   mkdir (cgroup dir)          Create /sys/fs/cgroup/booldock/<id>/
 4  parent   write (memory.max)          Set memory limit
 5  parent   write (cpu.max)             Set CPU limit (if specified)
 6  parent   pipe()                      Create sync pipe (read_fd, write_fd)
 7  parent   clone(flags)                Create child in 6 new namespaces
                                         ─── two processes running now ───
 8  child    close(write_fd)             Don't need write end
 9  child    read(read_fd) → BLOCKS      Wait for parent
10  parent   close(read_fd)              Don't need read end
11  parent   write (setgroups)           /proc/<pid>/setgroups ← "deny"
12  parent   write (uid_map)             /proc/<pid>/uid_map ← "0 1000 1"
13  parent   write (gid_map)             /proc/<pid>/gid_map ← "0 1000 1"
14  parent   write (cgroup.procs)        Add child PID to cgroup
15  parent   write(write_fd, [0])        Signal child to proceed
16  parent   close(write_fd)             Done signaling
17  parent   write (state.json)          Persist state = "running", pid = <pid>
18  parent   waitpid() → BLOCKS          Wait for child to exit
                                         ─── child resumes ───
19  child    close(read_fd)              Done reading
20  child    sethostname("booldock")     Set hostname in UTS namespace
21  child    mount(rootfs, rootfs, BIND) Bind-mount rootfs on itself
22  child    mkdir (rootfs/proc)         Create /proc mount point
23  child    mount("proc", /proc, proc)  Mount /proc
24  child    mkdir (rootfs/dev)          Create /dev mount point
25  child    mount("tmpfs", /dev, tmpfs) Mount /dev as tmpfs
26  child    mkdir (rootfs/sys)          Create /sys mount point
27  child    mount("sysfs", /sys, sysfs) Mount /sys (read-only)
28  child    mkdir (rootfs/old_root)     Create pivot_root target
29  child    chdir(rootfs)               Enter new root
30  child    pivot_root(".", "old_root") Swap filesystem roots
31  child    umount("/old_root", DETACH) Unmount old host root
32  child    rmdir("/old_root")          Remove mount point
33  child    chdir("/")                  Enter new root
34  child    execvp("/bin/sh")           REPLACE process with shell
                                         ─── shell running ───
          ... user interacts with shell ...
          ... user types "exit" ...
                                         ─── shell exits ───
35  parent   waitpid() returns           Collect exit status
36  parent   write (state.json)          Persist state = "stopped", pid = null
37  parent   rmdir (cgroup dir)          Clean up cgroup
```

That's 37 syscalls from start to finish. A real Docker does hundreds more (networking, seccomp, capabilities, apparmor, etc.), but these 37 are the core.

---

## 10. What Docker Does Differently

BoolDock is a learning tool. Here's what a production container runtime (Docker/containerd/runc) adds:

### Networking

BoolDock creates a network namespace but doesn't configure it. The container has no network. Docker:
- Creates a **veth pair** (virtual ethernet cable)
- Puts one end in the container's network namespace
- Puts the other end on the host bridge (`docker0`)
- Sets up NAT rules with iptables
- Assigns an IP address via DHCP or static config

### Capabilities

Even as root inside a user namespace, Linux capabilities control what you can do. Docker drops most capabilities and only keeps the minimum needed. BoolDock doesn't manage capabilities at all.

### Seccomp

Docker applies a seccomp (secure computing) filter that blocks dangerous syscalls like `reboot()`, `kexec_load()`, `mount()` (in some modes). BoolDock doesn't apply any seccomp filters.

### Image format

Docker uses layered images (OCI Image Spec) with a content-addressable store and overlayfs. BoolDock just takes a directory path — no image registry, no layers, no pulling.

### Container runtime interface

Docker uses containerd as a daemon, which uses runc as the low-level runtime. runc implements the OCI Runtime Spec. BoolDock is a monolithic binary — simpler to understand but not pluggable.

### Process supervision

Docker can restart containers, collect logs, handle signals gracefully. BoolDock's parent just calls `waitpid()` and exits.

### Despite all this, the core is the same

Strip away all the layers of Docker, and at the very bottom you find the same three things:
1. `clone()` with namespace flags
2. `pivot_root()` into a rootfs
3. cgroup writes for resource limits

That's what BoolDock teaches.

---

## Further Reading

### Man pages (the authoritative source)

- [`clone(2)`](https://man7.org/linux/man-pages/man2/clone.2.html) — create child with new namespaces
- [`namespaces(7)`](https://man7.org/linux/man-pages/man7/namespaces.7.html) — overview of all 8 namespace types
- [`user_namespaces(7)`](https://man7.org/linux/man-pages/man7/user_namespaces.7.html) — UID/GID mapping and capabilities
- [`pivot_root(2)`](https://man7.org/linux/man-pages/man2/pivot_root.2.html) — swap the filesystem root
- [`mount(2)`](https://man7.org/linux/man-pages/man2/mount.2.html) — mount filesystems
- [`cgroups(7)`](https://man7.org/linux/man-pages/man7/cgroups.7.html) — control groups for resource management
- [`execve(2)`](https://man7.org/linux/man-pages/man2/execve.2.html) — replace process image
- [`chroot(2)`](https://man7.org/linux/man-pages/man2/chroot.2.html) — change root directory (weaker than pivot_root)

### Articles

- [Linux containers in 500 lines of code](https://blog.lizzie.io/linux-containers-in-500-loc.html) — the inspiration for projects like BoolDock
- [Containers from scratch (talk by Liz Rice)](https://www.youtube.com/watch?v=8fi7uSYlOdc) — building a container runtime in Go, live on stage
- [Demystifying Containers](https://medium.com/@saschagrunert/demystifying-containers-part-i-kernel-space-2c53d6979504) — three-part series on kernel features

### Specifications

- [OCI Runtime Spec](https://github.com/opencontainers/runtime-spec) — what runc (Docker's low-level runtime) implements
- [OCI Image Spec](https://github.com/opencontainers/image-spec) — how container images are structured
