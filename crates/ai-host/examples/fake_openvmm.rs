//! A stand-in for `openvmm.exe` in ai-host's tests of the Windows backend.
//! It takes the command line the backend builds and boots no VM. It serves
//! the guest agent of `ai-guest` on the vsock socket the command line
//! names, running each command on this computer in a folder that stands for
//! the workspace, and keeps OpenVMM's other rules: `CONNECT` only to the
//! agent's port, an exit when its standard input closes or the guest powers
//! off. A kernel whose file name ends in `refuse-me` makes it exit at once,
//! as OpenVMM does when it can't make the VM, and one whose name ends in
//! `no-hypervisor` gives OpenVMM's words when Windows Hypervisor Platform
//! is off.

fn main() {
    #[cfg(windows)]
    windows::main();
    #[cfg(not(windows))]
    {
        eprintln!("fake_openvmm stands in for OpenVMM, on Windows only");
        std::process::exit(2);
    }
}

#[cfg(windows)]
mod windows {
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use ai_guest::serve::{serve, Agent, Guest};
    use ai_host::agent::AgentRequest;
    use socket2::{Domain, SockAddr, Socket, Type};

    /// Runs commands here, in the folder that stands for `/workspace`.
    struct HereGuest {
        workspace: PathBuf,
    }

    impl HereGuest {
        fn map(&self, path: &str) -> PathBuf {
            match path.strip_prefix(ai_host::WORKSPACE) {
                Some(rest) => self.workspace.join(rest.trim_start_matches('/')),
                None => PathBuf::from(path),
            }
        }
    }

    impl Guest for HereGuest {
        fn spawn(&self, req: &AgentRequest) -> io::Result<Child> {
            let mut env = req.env.clone();
            // Windows programs need these to start; the guest's PATH means
            // nothing here.
            for key in ["SystemRoot", "PATH", "TEMP", "TMP"] {
                if let Some(v) = std::env::var_os(key) {
                    env.insert(key.to_string(), v.to_string_lossy().into_owned());
                }
            }
            let mut cmd = Command::new(&req.argv[0]);
            cmd.args(&req.argv[1..]).env_clear().envs(&env).current_dir(self.map(&req.cwd));
            if req.detach {
                cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            } else {
                cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            }
            cmd.spawn()
        }
        fn kill_group(&self, pid: u32) {
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output();
        }
        fn checkpoint(&self, out: &mut dyn Write) -> Result<(), String> {
            ai_host::workspace::write_tar_to(&self.workspace, out).map(|_| ()).map_err(|e| e.to_string())
        }
        fn restore(&self, tar: &mut dyn Read) -> Result<(), String> {
            ai_host::workspace::restore_reader(tar, &self.workspace, false).map_err(|e| e.to_string())
        }
        fn poweroff(&self, _grace: Duration) -> String {
            // The answer has gone; the VM ends.
            thread::sleep(Duration::from_millis(50));
            std::process::exit(0)
        }
        // OpenVMM's VMs don't sleep; the stand-in answers as an agent does.
        fn sleep(&self) -> Result<(), String> {
            Ok(())
        }
        fn woke(&self, _unix_ms: u64, _seed: &[u8]) -> Result<String, String> {
            Ok(String::new())
        }
        fn adopt(&self, _: &ai_host::agent::Adoption) -> Result<String, ai_guest::serve::Refusal> {
            Err("a stand-in VM boots for its session, never as a template".into())
        }
    }

    fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let kernel = value(&args, "-k").expect("-k");
        if kernel.ends_with("no-hypervisor") {
            eprintln!("fatal error: no hypervisor available");
            std::process::exit(1);
        }
        if kernel.ends_with("refuse-me") {
            eprintln!("failed to create the VM: WHvCreatePartition: the hypervisor is not present");
            std::process::exit(1);
        }
        let base = value(&args, "--virtio-vsock-path").expect("--virtio-vsock-path").to_string();
        let boot = value(&args, "-c").unwrap_or_default();
        let agent_port: u32 = boot
            .split_whitespace()
            .find_map(|w| w.strip_prefix("ai6529.agent_port="))
            .and_then(|p| p.parse().ok())
            .expect("ai6529.agent_port");
        let disks: Vec<&str> = args
            .iter()
            .zip(args.iter().skip(1))
            .filter(|(f, _)| *f == "--virtio-blk")
            .map(|(_, v)| v.as_str())
            .collect();
        let ws = disks.iter().find(|d| !d.contains(",ro,")).expect("a writable disk");
        let ws = ws.strip_prefix("file:").unwrap().split(",pcie_port").next().unwrap();
        let workspace = Path::new(ws).with_extension("folder");
        std::fs::create_dir_all(&workspace).unwrap();
        if let Some(console) = value(&args, "--com1").and_then(|c| c.strip_prefix("file=")) {
            let _ = std::fs::write(console, format!("fake_openvmm: booted with {boot}\n"));
        }
        let _ = std::fs::remove_file(&base);
        let listener = Socket::new(Domain::UNIX, Type::STREAM, None).unwrap();
        listener.bind(&SockAddr::unix(&base).unwrap()).unwrap();
        listener.listen(16).unwrap();
        // The backend closes standard input to stop the VM.
        thread::spawn(|| {
            let _ = io::copy(&mut io::stdin(), &mut io::sink());
            std::process::exit(0);
        });
        let agent = Agent::new(Arc::new(HereGuest { workspace }));
        loop {
            let Ok((conn, _)) = listener.accept() else { continue };
            let agent = agent.clone();
            thread::spawn(move || {
                let mut conn: TcpStream = conn.into();
                let mut line = String::new();
                let mut reader = BufReader::new(conn.try_clone().unwrap());
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                if line.trim() != format!("CONNECT {agent_port}") {
                    let _ = conn.write_all(b"FAILURE\n");
                    return;
                }
                conn.write_all(format!("OK {agent_port}\n").as_bytes()).unwrap();
                let _ = serve(conn, agent);
            });
        }
    }
}
