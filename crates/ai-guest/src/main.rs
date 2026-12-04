fn main() {
    #[cfg(target_os = "linux")]
    ai_guest::linux::main();
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("ai6529-init runs inside a session's Linux VM only");
        std::process::exit(2);
    }
}
