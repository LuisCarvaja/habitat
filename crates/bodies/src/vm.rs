//! The VM body: the agent runs in its own microVM, started with QEMU.
//!
//! The VM boots a small Linux image (a kernel and an initramfs holding
//! busybox and `habitat-guest`), has **no network card**, and sees only a
//! mirror of the agent's workspace. The host talks to `habitat-guest` over the
//! second serial port, connected to a local TCP socket; the first serial port
//! is the kernel console, written to a log file.
//!
//! Before each command the host workspace is copied in; after it, the guest
//! workspace is copied back, so file tools on the host and commands in the VM
//! see the same files. The VM is thrown away on `stop`.
//!
//! The accelerator is the platform's hypervisor: WHPX on Windows, KVM on
//! Linux, HVF on macOS. TCG (software emulation) works anywhere, slowly, and
//! is only used when asked for or when nothing else is available on Linux.

use crate::protocol::{self, Op, READY, Request, Response};
use crate::{Body, BodyError, BodyKind, Capabilities, Exec, ExecOutput, Isolation};
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The hypervisor QEMU uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accel {
    /// Windows Hypervisor Platform.
    Whpx,
    /// Linux KVM.
    Kvm,
    /// macOS Hypervisor.framework.
    Hvf,
    /// Software emulation: works anywhere, many times slower.
    Tcg,
}

impl Accel {
    /// The value for `-accel`.
    pub fn name(self) -> &'static str {
        match self {
            Accel::Whpx => "whpx",
            Accel::Kvm => "kvm",
            Accel::Hvf => "hvf",
            Accel::Tcg => "tcg",
        }
    }

    /// The platform's hypervisor; on Linux without usable KVM, TCG.
    pub fn for_this_machine() -> Self {
        if cfg!(windows) {
            Accel::Whpx
        } else if cfg!(target_os = "macos") {
            Accel::Hvf
        } else if std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kvm")
            .is_ok()
        {
            Accel::Kvm
        } else {
            Accel::Tcg
        }
    }
}

/// How to start the VM.
#[derive(Debug, Clone)]
pub struct VmConfig {
    /// `qemu-system-x86_64`.
    pub qemu: PathBuf,
    /// Linux kernel.
    pub kernel: PathBuf,
    /// Initramfs with busybox and `habitat-guest`.
    pub initrd: PathBuf,
    /// Hypervisor.
    pub accel: Accel,
    /// Memory in MiB.
    pub memory_mib: u32,
    /// Virtual CPUs.
    pub cpus: u32,
    /// How long booting may take.
    pub boot_timeout: Duration,
    /// Where the kernel console and QEMU's own messages are written.
    pub log_dir: PathBuf,
    /// The broker's proxy port. With it, programs in the VM reach the
    /// network through a tunnel to that proxy; without it, not at all.
    pub network: Option<u16>,
}

impl VmConfig {
    /// The image in `images` (`vmlinuz`, `initramfs.cpio.gz`) and QEMU from
    /// `PATH` or its usual install folder.
    pub fn find(images: &Path, log_dir: &Path) -> Result<Self, BodyError> {
        let kernel = images.join("vmlinuz");
        let initrd = images.join("initramfs.cpio.gz");
        for file in [&kernel, &initrd] {
            if !file.exists() {
                return Err(BodyError::Unavailable(format!(
                    "VM image missing: {} (build it with images/build.sh)",
                    file.display()
                )));
            }
        }
        let qemu = find_qemu().ok_or_else(|| {
            BodyError::Unavailable(if cfg!(windows) {
                "QEMU not found: winget install SoftwareFreedomConservancy.QEMU".into()
            } else {
                "QEMU not found: install it from your package manager".into()
            })
        })?;
        Ok(Self {
            qemu,
            kernel,
            initrd,
            accel: Accel::for_this_machine(),
            memory_mib: DEFAULT_MEMORY_MIB,
            cpus: 2,
            boot_timeout: Duration::from_secs(120),
            log_dir: log_dir.to_owned(),
            network: None,
        })
    }
}

/// Finds `qemu-system-x86_64` in `PATH` or `C:\Program Files\qemu`.
pub fn find_qemu() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "qemu-system-x86_64.exe"
    } else {
        "qemu-system-x86_64"
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if cfg!(windows) {
        dirs.push(PathBuf::from(r"C:\Program Files\qemu"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.exists())
}

struct Running {
    child: Child,
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    mux: Option<crate::netmux::HostMux>,
}

/// Runs the agent in its own VM.
pub struct VmBody {
    config: VmConfig,
    workspace: PathBuf,
    running: Mutex<Option<Running>>,
    next_id: AtomicU64,
}

impl VmBody {
    /// A VM body mirroring `workspace`.
    pub fn new(config: VmConfig, workspace: impl Into<PathBuf>) -> Self {
        Self {
            config,
            workspace: workspace.into(),
            running: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    /// The QEMU arguments for a control socket on `port`, and a network
    /// tunnel socket on `net` when the VM has network.
    pub fn qemu_args(&self, port: u16, net: Option<u16>) -> Vec<String> {
        let c = &self.config;
        let console = c.log_dir.join("vm-console.log");
        vec![
            "-nodefaults".into(),
            "-no-user-config".into(),
            "-display".into(),
            "none".into(),
            "-no-reboot".into(),
            "-accel".into(),
            c.accel.name().into(),
            "-m".into(),
            c.memory_mib.to_string(),
            "-smp".into(),
            c.cpus.to_string(),
            "-kernel".into(),
            c.kernel.display().to_string(),
            "-initrd".into(),
            c.initrd.display().to_string(),
            "-append".into(),
            "console=ttyS0 quiet panic=-1".into(),
            // No network card: the agent reaches nothing unless the broker
            // gives it a way out.
            "-nic".into(),
            "none".into(),
            "-chardev".into(),
            format!("file,id=console,path={}", console.display()),
            "-serial".into(),
            "chardev:console".into(),
            "-chardev".into(),
            format!("socket,id=control,host=127.0.0.1,port={port}"),
            "-serial".into(),
            "chardev:control".into(),
        ]
        .into_iter()
        .chain(net.into_iter().flat_map(|net| {
            [
                "-chardev".to_owned(),
                format!("socket,id=net,host=127.0.0.1,port={net}"),
                "-serial".to_owned(),
                "chardev:net".to_owned(),
            ]
        }))
        .collect()
    }

    fn boot(&self) -> Result<Running, BodyError> {
        std::fs::create_dir_all(&self.config.log_dir)?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let net_listener = match self.config.network {
            Some(_) => {
                let l = TcpListener::bind("127.0.0.1:0")?;
                l.set_nonblocking(true)?;
                Some(l)
            }
            None => None,
        };
        let net_port = match &net_listener {
            Some(l) => Some(l.local_addr()?.port()),
            None => None,
        };
        let qemu_log = self.config.log_dir.join("vm-qemu.log");
        let log_file = std::fs::File::create(&qemu_log)?;
        let mut child = Command::new(&self.config.qemu)
            .args(self.qemu_args(port, net_port))
            .stdin(Stdio::null())
            .stdout(log_file.try_clone()?)
            .stderr(log_file)
            .spawn()
            .map_err(|e| BodyError::Spawn {
                program: self.config.qemu.display().to_string(),
                reason: e.to_string(),
            })?;

        let deadline = Instant::now() + self.config.boot_timeout;
        let failed = |child: &mut Child, why: &str| {
            let _ = child.kill();
            let _ = child.wait();
            let log = std::fs::read_to_string(&qemu_log).unwrap_or_default();
            BodyError::Unavailable(format!(
                "the VM did not start: {why}. QEMU said: {}",
                log.trim().lines().last().unwrap_or("nothing")
            ))
        };
        let mut net_stream: Option<TcpStream> = None;
        let stream = loop {
            if let (Some(l), None) = (&net_listener, &net_stream) {
                match l.accept() {
                    Ok((s, _)) => net_stream = Some(s),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e.into()),
                }
            }
            match listener.accept() {
                Ok((stream, _)) if net_listener.is_none() || net_stream.is_some() => break stream,
                Ok((stream, _)) => {
                    // Wait for the network socket too.
                    let l = net_listener.as_ref().ok_or(BodyError::NotRunning)?;
                    l.set_nonblocking(false)?;
                    net_stream = Some(l.accept()?.0);
                    break stream;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
            if child.try_wait()?.is_some() {
                return Err(failed(&mut child, "QEMU exited"));
            }
            if Instant::now() > deadline {
                return Err(failed(&mut child, "QEMU did not connect"));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        let writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(failed(&mut child, "the guest did not answer in time"));
            }
            reader.get_ref().set_read_timeout(Some(left))?;
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => return Err(failed(&mut child, "the guest closed the connection")),
                Ok(_) if line.trim() == READY => break,
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut running = Running {
            child,
            reader,
            writer,
            mux: None,
        };
        if let (Some(broker), Some(net)) = (self.config.network, net_stream) {
            net.set_nonblocking(false)?;
            self.call(
                &mut running,
                Op::Network {
                    port: "/dev/ttyS2".into(),
                    listen: crate::netmux::GUEST_PROXY.into(),
                },
                Duration::from_secs(30),
            )?;
            running.mux = Some(crate::netmux::HostMux::start(net, broker)?);
        }
        Ok(running)
    }

    fn call(
        &self,
        running: &mut Running,
        op: Op,
        timeout: Duration,
    ) -> Result<Response, BodyError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        protocol::send(&mut running.writer, &Request { id, op })?;
        running.reader.get_ref().set_read_timeout(Some(timeout))?;
        loop {
            let response: Response = protocol::receive(&mut running.reader)?
                .ok_or_else(|| BodyError::Unavailable("the VM closed the connection".into()))?;
            if response.id != id {
                continue;
            }
            if !response.ok {
                return Err(BodyError::Guest(
                    response.error.unwrap_or_else(|| "the guest failed".into()),
                ));
            }
            return Ok(response);
        }
    }
}

/// Where the browser inside the VM listens for CDP.
pub const BROWSER_PORT: u16 = 9222;

/// Memory for a VM, in MiB, when the agent sets none. The image is unpacked
/// into memory at boot (about 250 MiB, next to its 90 MiB compressed copy),
/// so less than this does not boot.
pub const DEFAULT_MEMORY_MIB: u32 = 768;
/// Memory for a VM that runs a browser: pages with a lot of JavaScript need it.
pub const BROWSER_MEMORY_MIB: u32 = 1024;
/// The least memory a VM may have: the image must fit.
pub const MIN_MEMORY_MIB: u32 = 768;
/// A sanity limit, so a typo does not ask for a terabyte.
pub const MAX_MEMORY_MIB: u32 = 65536;

impl VmBody {
    /// Starts the browser inside the VM (Lightpanda, in the full image) as a
    /// CDP server on [`BROWSER_PORT`]. With network, its requests go through
    /// the broker like everything else.
    pub fn start_browser(&self) -> Result<(), BodyError> {
        let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let running = guard.as_mut().ok_or(BodyError::NotRunning)?;
        let proxy = running
            .mux
            .is_some()
            .then(|| format!("http://{}", crate::netmux::GUEST_PROXY));
        self.call(
            running,
            Op::Browser {
                port: BROWSER_PORT,
                proxy,
            },
            Duration::from_secs(60),
        )?;
        Ok(())
    }

    /// A local socket connected to `addr` on the VM's loopback, such as the
    /// browser's CDP server.
    pub fn connect_inside(&self, addr: &str) -> Result<TcpStream, BodyError> {
        let guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let running = guard.as_ref().ok_or(BodyError::NotRunning)?;
        let mux = running.mux.as_ref().ok_or_else(|| {
            BodyError::Unavailable("the VM has no tunnel: start it with network".into())
        })?;
        Ok(mux.connect(addr)?)
    }

    /// The environment for a command: with network, the proxy variables
    /// most tools read.
    fn env(&self, extra: &[(String, String)]) -> Vec<(String, String)> {
        let mut env = Vec::new();
        if self.config.network.is_some() {
            let proxy = format!("http://{}", crate::netmux::GUEST_PROXY);
            for key in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
                env.push((key.to_owned(), proxy.clone()));
            }
        }
        env.extend(extra.iter().cloned());
        env
    }
}

const SYNC_TIMEOUT: Duration = Duration::from_secs(120);

impl Body for VmBody {
    fn kind(&self) -> BodyKind {
        BodyKind::Vm
    }

    fn isolation(&self) -> Isolation {
        Isolation::MicroVm
    }

    fn label(&self) -> String {
        format!("vm:qemu-{}", self.config.accel.name())
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            shell: true,
            browser: false,
            gpu: false,
            cpus: self.config.cpus,
            memory_mib: self.config.memory_mib,
        }
    }

    fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn start(&mut self) -> Result<(), BodyError> {
        std::fs::create_dir_all(&self.workspace)?;
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if running.is_none() {
            *running = Some(self.boot()?);
        }
        Ok(())
    }

    fn exec(&self, exec: &Exec) -> Result<ExecOutput, BodyError> {
        let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let running = guard.as_mut().ok_or(BodyError::NotRunning)?;
        if let Some(dir) = &exec.dir
            && !dir
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(BodyError::OutsideWorkspace(dir.display().to_string()));
        }
        let tar = protocol::pack(&self.workspace)?;
        self.call(
            running,
            Op::Put {
                tar: protocol::encode(&tar),
            },
            SYNC_TIMEOUT,
        )?;
        let response = self.call(
            running,
            Op::Exec {
                program: exec.program.clone(),
                args: exec.args.clone(),
                dir: exec
                    .dir
                    .as_ref()
                    .map(|d| d.display().to_string().replace('\\', "/")),
                env: self.env(&exec.env),
                stdin: exec.stdin.as_deref().map(protocol::encode),
                timeout_ms: exec.timeout.as_millis() as u64,
            },
            exec.timeout + Duration::from_secs(30),
        )?;
        let back = self.call(running, Op::Get, SYNC_TIMEOUT)?;
        let tar =
            protocol::decode(back.tar.as_deref().unwrap_or("")).map_err(BodyError::Unavailable)?;
        protocol::mirror(&tar, &self.workspace)?;
        let bytes = |b: Option<String>| -> Result<Vec<u8>, BodyError> {
            protocol::decode(b.as_deref().unwrap_or("")).map_err(BodyError::Unavailable)
        };
        Ok(ExecOutput {
            code: response.code,
            stdout: bytes(response.stdout)?,
            stderr: bytes(response.stderr)?,
            timed_out: response.timed_out,
            truncated: response.truncated,
        })
    }

    fn shell(&self, line: &str) -> Exec {
        // The VM runs Linux, whatever the host is.
        Exec::sh(line)
    }

    fn shell_name(&self) -> &'static str {
        "sh -c"
    }

    fn stop(&mut self) -> Result<(), BodyError> {
        let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut running) = guard.take() {
            let _ = self.call(&mut running, Op::Shutdown, Duration::from_secs(5));
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if running.child.try_wait()?.is_some() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = running.child.kill();
            let _ = running.child.wait();
        }
        Ok(())
    }
}

impl Drop for VmBody {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(dir: &Path) -> VmConfig {
        VmConfig {
            qemu: "qemu-system-x86_64".into(),
            kernel: dir.join("vmlinuz"),
            initrd: dir.join("initramfs.cpio.gz"),
            accel: Accel::Whpx,
            memory_mib: 1024,
            cpus: 2,
            boot_timeout: Duration::from_secs(5),
            log_dir: dir.to_owned(),
            network: None,
        }
    }

    #[test]
    fn the_vm_has_no_network_and_two_serial_ports() {
        let dir = tempfile::tempdir().unwrap();
        let body = VmBody::new(config(dir.path()), dir.path().join("ws"));
        let args = body.qemu_args(4242, None).join(" ");
        assert!(args.contains("-nic none"));
        assert!(args.contains("-accel whpx"));
        assert!(args.contains("port=4242"));
        assert_eq!(args.matches("-serial").count(), 2);
        assert_eq!(body.isolation(), Isolation::MicroVm);
        assert_eq!(
            body.shell("echo hi").program,
            "sh",
            "the VM runs Linux, even on a Windows host"
        );
        assert!(matches!(
            body.exec(&Exec::shell("true")),
            Err(BodyError::NotRunning)
        ));
    }

    #[test]
    fn a_missing_image_says_how_to_build_it() {
        let dir = tempfile::tempdir().unwrap();
        let err = VmConfig::find(dir.path(), dir.path()).unwrap_err();
        assert!(err.to_string().contains("images/build.sh"), "{err}");
    }

    /// Boots a real VM. Needs QEMU and an image in `HABITAT_TEST_VM_IMAGES`.
    #[test]
    #[ignore = "boots a VM; run with HABITAT_TEST_VM_IMAGES=<dir> cargo test -- --ignored"]
    fn a_real_vm_runs_commands_on_a_mirrored_workspace() {
        let images = PathBuf::from(std::env::var("HABITAT_TEST_VM_IMAGES").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("from-host.txt"), "hello vm").unwrap();
        let mut config = VmConfig::find(&images, dir.path()).unwrap();
        config.boot_timeout = Duration::from_secs(300);
        // The smallest VM Habitat allows must still boot the image and run Python.
        config.memory_mib = MIN_MEMORY_MIB;
        let mut body = VmBody::new(config, &workspace);
        body.start().unwrap();
        let out = body
            .exec(
                &body.shell(
                    "cat from-host.txt; uname -s; echo made > from-vm.txt; rm from-host.txt",
                ),
            )
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("hello vm") && text.contains("Linux"),
            "{text}"
        );
        assert_eq!(
            std::fs::read_to_string(workspace.join("from-vm.txt")).unwrap(),
            "made\n"
        );
        assert!(
            !workspace.join("from-host.txt").exists(),
            "deletes come back too"
        );
        let tools = body
            .exec(
                &body.shell("python3 -c 'print(6*7)' && git --version && curl --version | head -1"),
            )
            .unwrap();
        let tools = String::from_utf8_lossy(&tools.stdout);
        assert!(
            tools.contains("42") && tools.contains("git version") && tools.contains("curl"),
            "{tools}"
        );
        let net = body.exec(&body.shell("ls /sys/class/net")).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&net.stdout).trim(),
            "lo",
            "no network card"
        );
        body.stop().unwrap();
    }

    /// Boots a VM with network through a broker. Needs QEMU and an image.
    #[test]
    #[ignore = "boots a VM; run with HABITAT_TEST_VM_IMAGES=<dir> cargo test -- --ignored"]
    fn a_real_vm_reaches_only_what_the_broker_allows() {
        use std::io::{Read, Write};
        let images = PathBuf::from(std::env::var("HABITAT_TEST_VM_IMAGES").unwrap());
        // A web server on the host, and a broker that allows only it.
        let site = TcpListener::bind("127.0.0.1:0").unwrap();
        let site_port = site.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in site.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 11\r\nconnection: close\r\n\r\nhello agent");
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("egress.jsonl");
        let mut proxy_config =
            habitat_broker::ProxyConfig::new(habitat_broker::EgressPolicy::allow(["127.0.0.1"]));
        proxy_config.log = Some(log.clone());
        let proxy = habitat_broker::Proxy::start(proxy_config).unwrap();
        let mut config = VmConfig::find(&images, dir.path()).unwrap();
        config.boot_timeout = Duration::from_secs(300);
        config.network = Some(proxy.port());
        let mut body = VmBody::new(config, dir.path().join("ws"));
        body.start().unwrap();
        let ok = body
            .exec(&body.shell(&format!("curl -s http://127.0.0.1:{site_port}/")))
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&ok.stdout), "hello agent", "{ok:?}");
        let blocked = body
            .exec(&body.shell("curl -sf http://example.com/ 2>&1; echo exit=$?"))
            .unwrap();
        let text = String::from_utf8_lossy(&blocked.stdout);
        assert!(!text.contains("exit=0"), "{text}");
        body.stop().unwrap();
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(
            logged.contains("\"host\":\"example.com\"") && logged.contains("\"allowed\":false"),
            "{logged}"
        );
    }

    /// Drives Lightpanda inside a real VM. Needs an image built with
    /// LIGHTPANDA set, in HABITAT_TEST_VM_IMAGES, and HABITAT_TEST_BROWSER=1.
    #[test]
    #[ignore = "boots a VM with a browser; see the doc comment"]
    fn a_real_vm_runs_a_browser_through_the_broker() {
        use std::io::{Read, Write};
        if std::env::var("HABITAT_TEST_BROWSER").is_err() {
            eprintln!("skipped: HABITAT_TEST_BROWSER is not set");
            return;
        }
        let images = PathBuf::from(std::env::var("HABITAT_TEST_VM_IMAGES").unwrap());
        let site = TcpListener::bind("127.0.0.1:0").unwrap();
        let site_port = site.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in site.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let page = "<html><head><title>Static</title></head><body><p id=x>before</p>\
                    <script>document.title='Rendered by JS';document.getElementById('x').textContent='after';</script></body></html>";
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                    page.len()
                );
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let proxy = habitat_broker::Proxy::start(habitat_broker::ProxyConfig::new(
            habitat_broker::EgressPolicy::allow(["127.0.0.1"]),
        ))
        .unwrap();
        let mut config = VmConfig::find(&images, dir.path()).unwrap();
        config.boot_timeout = Duration::from_secs(300);
        config.memory_mib = BROWSER_MEMORY_MIB;
        config.network = Some(proxy.port());
        let mut body = VmBody::new(config, dir.path().join("ws"));
        body.start().unwrap();
        body.start_browser().unwrap();
        let stream = body
            .connect_inside(&format!("127.0.0.1:{BROWSER_PORT}"))
            .unwrap();
        let mut cdp =
            crate::cdp::Cdp::connect(&format!("ws://127.0.0.1:{BROWSER_PORT}/"), stream).unwrap();
        cdp.open_page().unwrap();
        cdp.navigate(
            &format!("http://127.0.0.1:{site_port}/"),
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(cdp.eval("document.title").unwrap(), "Rendered by JS");
        assert_eq!(
            cdp.eval("document.getElementById('x').textContent")
                .unwrap(),
            "after"
        );
        body.stop().unwrap();
    }
}
