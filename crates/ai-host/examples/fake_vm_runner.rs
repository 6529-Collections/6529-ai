//! A stand-in for the VM runner, `6529-ai-vm`, in ai-host's tests of the
//! Mac backend: `fake_vm_runner run <vm.json>` boots no VM. It serves the
//! guest agent of `ai-guest` on the config's vsock socket, running each
//! command on this computer in a folder that stands for the workspace, and
//! keeps the runner's other rules: `CONNECT` only to the agent's port,
//! `{"event":"started"}` on its standard output, and an exit when its
//! standard input closes or the guest powers off. A kernel whose file name
//! ends in `refuse-me` makes it refuse the config, as the runner refuses
//! one past its limits.

fn main() {
    #[cfg(unix)]
    unix::main();
    #[cfg(not(unix))]
    {
        eprintln!("fake_vm_runner stands in for the Mac's VM runner, on Unix only");
        std::process::exit(2);
    }
}

#[cfg(unix)]
mod unix {
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use ai_guest::serve::{serve, Agent, Guest, Stream};
    use ai_host::agent::AgentRequest;
    use ai_host::vz::VmConfig;

    struct Conn(UnixStream);

    impl Read for Conn {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for Conn {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    impl Stream for Conn {
        fn try_clone(&self) -> io::Result<Self> {
            self.0.try_clone().map(Conn)
        }
    }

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
            let mut cmd = Command::new(&req.argv[0]);
            cmd.args(&req.argv[1..]).env_clear().envs(&req.env).current_dir(self.map(&req.cwd)).process_group(0);
            if req.detach {
                cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            } else {
                cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            }
            cmd.spawn()
        }
        fn kill_group(&self, pid: u32) {
            let _ = Command::new("kill").args(["-9", &format!("-{pid}")]).status();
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
        // This stand-in has no processes of its own to freeze, and no
        // clock or random pool apart from the host's.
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

    fn event(line: &str) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        let [_, run, path] = &args[..] else {
            eprintln!("usage: fake_vm_runner run <vm.json>");
            std::process::exit(2);
        };
        assert_eq!(run, "run");
        let config: VmConfig = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        if config.kernel.ends_with("refuse-me") {
            event(r#"{"event":"error","error":"cpus: 64 is over this Mac's 8"}"#);
            std::process::exit(1);
        }
        let workspace = Path::new(&config.workspace_image).with_extension("folder");
        std::fs::create_dir_all(&workspace).unwrap();
        let _ = std::fs::remove_file(&config.vsock_socket);
        let listener = UnixListener::bind(&config.vsock_socket).unwrap();
        // The parent closes standard input to stop the VM.
        thread::spawn(|| {
            let _ = io::copy(&mut io::stdin(), &mut io::sink());
            std::process::exit(0);
        });
        event(r#"{"event":"started"}"#);
        let agent = Agent::new(Arc::new(HereGuest { workspace }));
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let agent = agent.clone();
            let agent_port = config.agent_port;
            thread::spawn(move || {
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
                let _ = serve(Conn(conn), agent);
            });
        }
    }
}
